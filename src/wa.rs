//! Conector de WhatsApp: se vincula como un dispositivo más (igual que
//! WhatsApp Web) y vuelca mensajes, historial y audios al almacén local.
//!
//! Solo escucha. No envía mensajes, no marca nada como leído y no anuncia
//! que estás "en línea".

use crate::audio;
use crate::paths::Paths;
use crate::store::{DownloadJob, NewMedia, NewMessage, Store};
use crate::timefmt;
use anyhow::{Context, Result};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use whatsapp_rust::PresencePolicy;
use whatsapp_rust::download::DownloadLimits;
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore::download::{Downloadable, MediaType};

const MAX_DOWNLOAD_ATTEMPTS: i64 = 4;

/// Lo que el conector le cuenta a quien lo aloja (terminal o app).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WaEvent {
    /// Código para mostrar como QR y escanear desde el teléfono.
    Qr { code: String },
    Paired,
    Connected,
    Disconnected,
    LoggedOut,
    /// Hay datos nuevos en el almacén.
    Changed,
    History { chats: usize, messages: usize },
}

pub type Notify = Arc<dyn Fn(WaEvent) + Send + Sync>;

struct Ctx {
    store: Arc<Mutex<Store>>,
    paths: Paths,
    audio_days: i64,
    notify: Notify,
    connected: AtomicBool,
    stop: AtomicBool,
}

fn jid_str(j: &Jid) -> String {
    j.to_non_ad().to_string()
}

fn is_group(jid: &str) -> bool {
    jid.ends_with("@g.us")
}

fn ignored(jid: &str) -> bool {
    jid.starts_with("status@") || jid.ends_with("@broadcast") || jid.ends_with("@newsletter")
}

/// Si uno es `@lid` y el otro un número, apréndelos como la misma persona.
fn learn_pair(store: &mut Store, a: &str, b: &str) {
    let (lid, pn) = match (a.ends_with("@lid"), b.ends_with("@lid")) {
        (true, false) => (a, b),
        (false, true) => (b, a),
        _ => return,
    };
    if pn.ends_with("@s.whatsapp.net") {
        if let Err(e) = store.learn_alias(lid, pn) {
            log::warn!("no pude unir identidades: {e:#}");
        }
    }
}

struct Extracted {
    kind: &'static str,
    text: Option<String>,
    quoted: Option<String>,
    audio: Option<Box<wa::message::AudioMessage>>,
    /// Las fotos no se bajan solas: solo si la IA pide ver una y está permitido.
    image: Option<NewMedia>,
}

fn join_text(parts: &[Option<&str>]) -> Option<String> {
    let v: Vec<&str> = parts.iter().flatten().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    (!v.is_empty()).then(|| v.join(" — "))
}

/// Reduce un mensaje de WhatsApp a lo que guardamos: tipo, texto y audio.
fn extract(msg: &wa::Message) -> Option<Extracted> {
    let base = msg.get_base_message();
    let plain = |kind, text| Some(Extracted { kind, text, quoted: None, audio: None, image: None });

    if let Some(text) = base.text_content() {
        let quoted = base
            .extended_text_message
            .as_option()
            .and_then(|e| e.context_info.as_option())
            .and_then(|c| c.stanza_id.as_ref().map(|s| s.to_string()));
        return Some(Extracted { kind: "text", text: Some(text.to_string()), quoted, audio: None, image: None });
    }
    if let Some(a) = base.audio_message.as_option() {
        return Some(Extracted { kind: "audio", text: None, quoted: None, audio: Some(Box::new(a.clone())), image: None });
    }
    if let Some(i) = base.image_message.as_option() {
        let image = NewMedia {
            mime: i.mimetype.as_ref().map(|s| s.to_string()),
            duration_s: None,
            path: None,
            state: "skipped",
            direct_path: i.direct_path.as_ref().map(|s| s.to_string()),
            media_key: i.media_key.as_ref().map(|b| b.to_vec()),
            file_enc_sha256: i.file_enc_sha256.as_ref().map(|b| b.to_vec()),
            file_sha256: i.file_sha256.as_ref().map(|b| b.to_vec()),
            file_length: i.file_length.map(|n| n as i64),
        };
        return Some(Extracted {
            kind: "image",
            text: i.caption.as_ref().map(|s| s.to_string()),
            quoted: None,
            audio: None,
            image: Some(image),
        });
    }
    if let Some(v) = base.video_message.as_option().or(base.ptv_message.as_option()) {
        return plain("video", v.caption.as_ref().map(|s| s.to_string()));
    }
    if let Some(d) = base.document_message.as_option() {
        return plain("document", join_text(&[d.file_name.as_deref(), d.caption.as_deref()]));
    }
    if base.sticker_message.is_set() {
        return plain("sticker", None);
    }
    if let Some(l) = base.location_message.as_option() {
        let coords = match (l.degrees_latitude, l.degrees_longitude) {
            (Some(lat), Some(lon)) => Some(format!("{lat:.5}, {lon:.5}")),
            _ => None,
        };
        return plain("location", join_text(&[l.name.as_deref(), l.address.as_deref(), coords.as_deref()]));
    }
    if let Some(c) = base.contact_message.as_option() {
        return plain("contact", c.display_name.as_ref().map(|s| s.to_string()));
    }
    if let Some(p) = base.poll_creation_message.as_option() {
        return plain("poll", p.name.as_ref().map(|s| s.to_string()));
    }
    // Reacciones, ediciones, borrados y avisos de protocolo no se guardan.
    None
}

fn audio_media(a: &wa::message::AudioMessage, state: &'static str) -> NewMedia {
    NewMedia {
        mime: a.mimetype.as_ref().map(|s| s.to_string()),
        duration_s: a.seconds.map(|s| s as i64),
        path: None,
        state,
        direct_path: a.direct_path.as_ref().map(|s| s.to_string()),
        media_key: a.media_key.as_ref().map(|b| b.to_vec()),
        file_enc_sha256: a.file_enc_sha256.as_ref().map(|b| b.to_vec()),
        file_sha256: a.file_sha256.as_ref().map(|b| b.to_vec()),
        file_length: a.file_length.map(|n| n as i64),
    }
}

fn audio_ext(mime: Option<&str>) -> &'static str {
    match mime.unwrap_or("") {
        m if m.contains("ogg") || m.contains("opus") => "ogg",
        m if m.contains("mp4") || m.contains("aac") || m.contains("m4a") => "m4a",
        m if m.contains("mpeg") || m.contains("mp3") => "mp3",
        m if m.contains("wav") => "wav",
        m if m.contains("amr") => "amr",
        m if m.contains("jpeg") || m.contains("jpg") => "jpg",
        m if m.contains("png") => "png",
        m if m.contains("webp") => "webp",
        _ => "bin",
    }
}

fn safe_name(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

fn save_audio(ctx: &Ctx, chat: &str, msg_id: &str, mime: Option<&str>, bytes: &[u8], pk: i64) -> Result<()> {
    let dir = ctx.paths.media_dir().join(safe_name(chat));
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(format!("{}.{}", safe_name(msg_id), audio_ext(mime)));
    std::fs::write(&file, bytes).with_context(|| format!("guardando {}", file.display()))?;
    ctx.store.lock().unwrap().media_downloaded(pk, &file.to_string_lossy())?;
    Ok(())
}

// ── Mensajes en vivo ──────────────────────────────────────────────────────

async fn ingest_live(ctx: &Arc<Ctx>, client: &Arc<Client>, m: &InboundMessage) {
    let info = &m.info;
    let src = &info.source;
    let raw_chat = jid_str(&src.chat);
    if info.is_status_stanza || ignored(&raw_chat) {
        return;
    }
    let Some(x) = extract(&m.message) else { return };
    let group = is_group(&raw_chat);
    let raw_sender = jid_str(&src.sender);

    let (pk, chat, msg_id) = {
        let mut store = ctx.store.lock().unwrap();
        if let Some(alt) = &src.sender_alt {
            learn_pair(&mut store, &raw_sender, &jid_str(alt));
        }
        if !group {
            let other = if src.is_from_me { &src.recipient_alt } else { &src.sender_alt };
            if let Some(alt) = other {
                learn_pair(&mut store, &raw_chat, &jid_str(alt));
            }
        }
        let chat = store.canon(&raw_chat);
        let sender = store.canon(&raw_sender);
        let push = info.push_name.to_string();
        if !src.is_from_me && !push.trim().is_empty() {
            let _ = store.upsert_contact(&sender, None, Some(&push));
        }
        let msg_id = info.id.to_string();
        let new = NewMessage {
            id: msg_id.clone(),
            chat_jid: chat.clone(),
            is_group: group,
            sender_jid: Some(sender),
            sender_name: (!src.is_from_me && !push.trim().is_empty()).then_some(push),
            from_me: src.is_from_me,
            ts: info.timestamp.as_secs(),
            kind: x.kind.to_string(),
            text: x.text.clone(),
            quoted_id: x.quoted.clone(),
            live: true,
            source: "whatsapp",
            media: x.audio.as_deref().map(|a| audio_media(a, "pending")).or_else(|| x.image.clone()),
        };
        match store.insert_message(&new) {
            Ok(pk) => (pk, chat, msg_id),
            Err(e) => {
                log::warn!("no pude guardar un mensaje: {e:#}");
                return;
            }
        }
    };

    // Las notas de voz se bajan al momento; si falla, la cola lo reintenta.
    if let (Some(pk), Some(a)) = (pk, x.audio.as_deref()) {
        match client.download(a, DownloadLimits::default()).await {
            Ok(bytes) => {
                if let Err(e) = save_audio(ctx, &chat, &msg_id, a.mimetype.as_deref(), &bytes, pk) {
                    log::warn!("audio #{pk}: {e:#}");
                }
            }
            Err(e) => log::warn!("audio #{pk}: descarga pendiente ({e})"),
        }
    }

    if group {
        ensure_group_name(ctx, client, &src.chat, &chat).await;
    }
}

async fn ensure_group_name(ctx: &Arc<Ctx>, client: &Arc<Client>, jid: &Jid, chat: &str) {
    let named = ctx
        .store
        .lock()
        .unwrap()
        .find_chats(chat, true)
        .ok()
        .and_then(|v| v.into_iter().next())
        .is_some_and(|c| !c.name.ends_with("@g.us"));
    if named {
        return;
    }
    if let Ok(meta) = client.groups().fetch_metadata(jid).await {
        if let Some(subject) = meta.subject.as_deref() {
            let _ = ctx.store.lock().unwrap().upsert_chat(chat, Some(subject), true, None, "whatsapp");
        }
    }
}

// ── Historial ─────────────────────────────────────────────────────────────

fn ingest_history(ctx: &Ctx, h: &wa::HistorySync) -> (usize, usize) {
    let mut store = ctx.store.lock().unwrap();
    for m in &h.phone_number_to_lid_mappings {
        if let (Some(pn), Some(lid)) = (m.pn_jid.as_deref(), m.lid_jid.as_deref()) {
            learn_pair(&mut store, lid, pn);
        }
    }
    for p in &h.pushnames {
        if let (Some(id), Some(name)) = (p.id.as_deref(), p.pushname.as_deref()) {
            let jid = store.canon(id);
            let _ = store.upsert_contact(&jid, None, Some(name));
        }
    }
    let me = store.meta_get("wa_jid").unwrap_or_default();
    let audio_from = timefmt::now() - ctx.audio_days * 86_400;
    let (mut chats, mut new) = (0, 0);
    for conv in &h.conversations {
        let raw = conv.id.to_string();
        if raw.is_empty() || ignored(&raw) {
            continue;
        }
        if let Some(pn) = conv.pn_jid.as_deref() {
            learn_pair(&mut store, &raw, pn);
        }
        if let Some(lid) = conv.lid_jid.as_deref() {
            learn_pair(&mut store, &raw, lid);
        }
        let chat = store.canon(&raw);
        let group = is_group(&chat);
        let name = conv.name.as_deref().or(conv.display_name.as_deref()).filter(|n| !n.trim().is_empty());
        let _ = store.upsert_chat(&chat, name, group, conv.unread_count.map(|n| n as i64), "whatsapp");
        chats += 1;

        let mut batch: Vec<NewMessage> = Vec::with_capacity(conv.messages.len());
        for hm in &conv.messages {
            let Some(wmi) = hm.message.as_option() else { continue };
            let Some(msg) = wmi.message.as_option() else { continue };
            let Some(x) = extract(msg) else { continue };
            let key = &wmi.key;
            let Some(id) = key.id.as_deref() else { continue };
            let from_me = key.from_me.unwrap_or(false);
            let ts = wmi.message_timestamp.unwrap_or(0) as i64;
            let sender = if from_me {
                (!me.is_empty()).then(|| me.clone())
            } else if group {
                wmi.participant.as_deref().or(key.participant.as_deref()).map(|p| store.canon(p))
            } else {
                Some(chat.clone())
            };
            let media = x.audio.as_deref().map(|a| {
                let recent = ts >= audio_from && a.direct_path.is_some() && a.media_key.is_some();
                audio_media(a, if recent { "pending" } else { "skipped" })
            });
            let media = media.or_else(|| x.image.clone());
            batch.push(NewMessage {
                id: id.to_string(),
                chat_jid: chat.clone(),
                is_group: group,
                sender_jid: sender,
                sender_name: wmi.push_name.as_ref().map(|s| s.to_string()).filter(|_| !from_me),
                from_me,
                ts,
                kind: x.kind.to_string(),
                text: x.text,
                quoted_id: x.quoted,
                live: false,
                source: "whatsapp",
                media,
            });
        }
        match store.insert_many(&batch) {
            Ok(n) => new += n,
            Err(e) => log::warn!("historial de {chat}: {e:#}"),
        }
    }
    (chats, new)
}

// ── Eventos ───────────────────────────────────────────────────────────────

/// Hay señal real de WhatsApp. La librería solo avisa de "conectado" cuando
/// termina su arranque completo, que puede tardar o quedarse a medias; recibir
/// mensajes o historial ya demuestra que la sesión funciona.
/// Devuelve `true` la primera vez.
fn mark_online(ctx: &Ctx) -> bool {
    let first = !ctx.connected.swap(true, Ordering::Relaxed);
    if first {
        {
            let store = ctx.store.lock().unwrap();
            if store.meta_get("wa_jid").is_none_or(|v| v.is_empty()) {
                let _ = store.meta_set("wa_jid", "vinculado");
            }
            let _ = store.meta_set("daemon_heartbeat", &timefmt::now().to_string());
        }
        log::info!("conectado a WhatsApp");
        (ctx.notify)(WaEvent::Connected);
    }
    first
}

/// Nombres de los grupos en los que participas.
async fn sync_group_names(ctx: &Arc<Ctx>, client: &Arc<Client>) {
    if let Ok(groups) = client.groups().list_participating().await {
        {
            let store = ctx.store.lock().unwrap();
            for g in groups {
                if let Some(subject) = g.subject.as_deref() {
                    let jid = store.canon(&jid_str(&g.id));
                    let _ = store.upsert_chat(&jid, Some(subject), true, None, "whatsapp");
                }
            }
        }
        (ctx.notify)(WaEvent::Changed);
    }
}

async fn handle(ctx: Arc<Ctx>, event: Arc<Event>, client: Arc<Client>) {
    match &*event {
        Event::PairingQrCode(qr) => (ctx.notify)(WaEvent::Qr { code: qr.code.clone() }),
        Event::PairSuccess(p) => {
            let (pn, lid) = (jid_str(&p.id), jid_str(&p.lid));
            {
                let mut store = ctx.store.lock().unwrap();
                let _ = store.meta_set("wa_jid", &pn);
                learn_pair(&mut store, &lid, &pn);
            }
            log::info!("vinculado a WhatsApp");
            (ctx.notify)(WaEvent::Paired);
        }
        Event::Connected(_) => {
            mark_online(&ctx);
            sync_group_names(&ctx, &client).await;
        }
        Event::Disconnected(_) => {
            ctx.connected.store(false, Ordering::Relaxed);
            (ctx.notify)(WaEvent::Disconnected);
        }
        Event::LoggedOut(_) => {
            ctx.connected.store(false, Ordering::Relaxed);
            let _ = ctx.store.lock().unwrap().meta_set("wa_jid", "");
            log::warn!("WhatsApp cerró la sesión de este dispositivo; hay que volver a vincular");
            (ctx.notify)(WaEvent::LoggedOut);
        }
        Event::Messages(batch) => {
            let first = mark_online(&ctx);
            for m in batch.messages.iter() {
                ingest_live(&ctx, &client, m).await;
            }
            (ctx.notify)(WaEvent::Changed);
            if first {
                sync_group_names(&ctx, &client).await;
            }
        }
        Event::HistorySync(_) => {
            mark_online(&ctx);
            let (c, e) = (ctx.clone(), event.clone());
            let done = tokio::task::spawn_blocking(move || match &*e {
                Event::HistorySync(lazy) => lazy.get().map(|h| ingest_history(&c, h)),
                _ => None,
            })
            .await;
            if let Ok(Some((chats, messages))) = done {
                log::info!("historial: {chats} chats, {messages} mensajes nuevos");
                (ctx.notify)(WaEvent::History { chats, messages });
                (ctx.notify)(WaEvent::Changed);
            }
        }
        Event::ContactUpdate(c) => {
            let mut store = ctx.store.lock().unwrap();
            let raw = jid_str(&c.jid);
            if let Some(lid) = c.action.lid_jid.as_deref() {
                learn_pair(&mut store, &raw, lid);
            }
            if let Some(pn) = c.action.pn_jid.as_deref() {
                learn_pair(&mut store, &raw, pn);
            }
            let name = c.action.full_name.as_deref().or(c.action.first_name.as_deref());
            if let Some(name) = name.filter(|n| !n.trim().is_empty()) {
                let jid = store.canon(&raw);
                let _ = store.upsert_contact(&jid, Some(name), None);
            }
        }
        Event::MarkChatAsReadUpdate(u) => {
            if u.action.read == Some(true) {
                let store = ctx.store.lock().unwrap();
                let jid = store.canon(&jid_str(&u.jid));
                let _ = store.set_unread(&jid, 0);
                drop(store);
                (ctx.notify)(WaEvent::Changed);
            }
        }
        _ => {}
    }
}

// ── Colas de fondo ────────────────────────────────────────────────────────

struct JobRef<'a>(&'a DownloadJob);

impl Downloadable for JobRef<'_> {
    fn direct_path(&self) -> Option<&str> {
        self.0.direct_path.as_deref()
    }
    fn media_key(&self) -> Option<&[u8]> {
        self.0.media_key.as_deref()
    }
    fn file_enc_sha256(&self) -> Option<&[u8]> {
        self.0.file_enc_sha256.as_deref()
    }
    fn file_sha256(&self) -> Option<&[u8]> {
        self.0.file_sha256.as_deref()
    }
    fn file_length(&self) -> Option<u64> {
        self.0.file_length.map(|n| n as u64)
    }
    fn app_info(&self) -> MediaType {
        if self.0.kind == "image" { MediaType::Image } else { MediaType::Audio }
    }
}

/// Baja de uno en uno los audios pendientes, empezando por los más recientes.
async fn download_worker(ctx: Arc<Ctx>, client: Arc<Client>) {
    loop {
        if ctx.stop.load(Ordering::Relaxed) {
            return;
        }
        let job = if ctx.connected.load(Ordering::Relaxed) {
            ctx.store.lock().unwrap().next_download(MAX_DOWNLOAD_ATTEMPTS).ok().flatten()
        } else {
            None
        };
        let Some(job) = job else {
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        };
        match client.download(&JobRef(&job), DownloadLimits::default()).await {
            Ok(bytes) => {
                if let Err(e) = save_audio(&ctx, &job.chat_jid, &job.msg_id, job.mime.as_deref(), &bytes, job.pk) {
                    let _ = ctx.store.lock().unwrap().media_failed(job.pk, &format!("{e:#}"), MAX_DOWNLOAD_ATTEMPTS);
                } else {
                    (ctx.notify)(WaEvent::Changed);
                }
            }
            Err(e) => {
                let _ = ctx.store.lock().unwrap().media_failed(job.pk, &e.to_string(), MAX_DOWNLOAD_ATTEMPTS);
            }
        }
        // Ritmo tranquilo: no hay prisa y no queremos parecer un robot.
        tokio::time::sleep(Duration::from_millis(1200)).await;
    }
}

/// Envía los mensajes que el usuario aprobó, de uno en uno y sin prisa.
async fn outbox_worker(ctx: Arc<Ctx>, client: Arc<Client>) {
    loop {
        if ctx.stop.load(Ordering::Relaxed) {
            return;
        }
        let job = if ctx.connected.load(Ordering::Relaxed) {
            ctx.store.lock().unwrap().outbox_take_approved().ok().flatten()
        } else {
            None
        };
        let Some((id, chat, text)) = job else {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        };
        let result = match chat.parse::<Jid>() {
            Ok(jid) => client
                .send_message(jid, wa::Message::text(text.clone()))
                .await
                .map(|sent| sent.message_id.to_string())
                .map_err(|e| e.to_string()),
            Err(_) => Err("destinatario no válido".to_string()),
        };
        {
            let mut store = ctx.store.lock().unwrap();
            match &result {
                Ok(message_id) => {
                    let _ = store.outbox_finish(id, Ok(message_id));
                    let me = store.meta_get("wa_jid").filter(|v| v.contains('@'));
                    // WhatsApp no nos devuelve lo que enviamos: lo anotamos aquí.
                    let _ = store.insert_message(&NewMessage {
                        id: message_id.clone(),
                        chat_jid: chat.clone(),
                        is_group: is_group(&chat),
                        sender_jid: me,
                        from_me: true,
                        ts: timefmt::now(),
                        kind: "text".into(),
                        text: Some(text.clone()),
                        live: true,
                        source: "whatsapp",
                        ..Default::default()
                    });
                    log::info!("mensaje aprobado enviado (borrador {id})");
                }
                Err(e) => {
                    let _ = store.outbox_finish(id, Err(e));
                    log::warn!("no se pudo enviar el borrador {id}: {e}");
                }
            }
        }
        (ctx.notify)(WaEvent::Changed);
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
}

/// Transcribe lo descargado. Espera con paciencia a que exista el modelo.
pub fn transcription_worker(store: Arc<Mutex<Store>>, paths: Paths, notify: Notify, stop: Arc<AtomicBool>) {
    let mut engine: Option<audio::Transcriber> = None;
    let mut warned = false;
    while !stop.load(Ordering::Relaxed) {
        if engine.is_none() {
            let model = audio::model_name(&store.lock().unwrap());
            if audio::whisper_compiled() && paths.model_file(&model).exists() {
                match audio::Transcriber::load(&paths, &model) {
                    Ok(t) => engine = Some(t),
                    Err(e) => log::warn!("no pude cargar Whisper: {e:#}"),
                }
            } else if !warned {
                log::info!("transcripción inactiva (falta el modelo o Whisper); los audios se guardan igual");
                warned = true;
            }
        }
        let done = engine.as_ref().map_or(0, |t| audio::drain_queue(&store, t, 5));
        if done > 0 {
            notify(WaEvent::Changed);
        } else {
            std::thread::sleep(Duration::from_secs(if engine.is_some() { 3 } else { 20 }));
        }
    }
}

/// Conecta y sincroniza hasta que `shutdown` termine.
pub async fn run(
    paths: Paths,
    store: Arc<Mutex<Store>>,
    audio_days: i64,
    // Quien aloja puede llevar su propia cola de transcripción.
    transcribe: bool,
    notify: Notify,
    shutdown: impl Future<Output = ()>,
    // Al avisar por aquí, este equipo se desvincula de la cuenta de WhatsApp.
    unlink: Arc<tokio::sync::Notify>,
) -> Result<()> {
    let session = paths.session_db();
    let backend = SqliteStore::open(&session.to_string_lossy())
        .await
        .map_err(|e| anyhow::anyhow!("abriendo la sesión de WhatsApp: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&session, std::fs::Permissions::from_mode(0o600));
    }

    let ctx = Arc::new(Ctx {
        store: store.clone(),
        paths: paths.clone(),
        audio_days,
        notify: notify.clone(),
        connected: AtomicBool::new(false),
        stop: AtomicBool::new(false),
    });

    let handler_ctx = ctx.clone();
    let bot = Bot::builder()
        .with_backend(backend)
        // Manual: nunca anunciamos "en línea", así el teléfono sigue notificando.
        .with_presence_policy(PresencePolicy::Manual)
        .on_event(move |event, client| handle(handler_ctx.clone(), event, client))
        .build()
        .await
        .map_err(|e| anyhow::anyhow!("iniciando el cliente de WhatsApp: {e}"))?;

    let client = bot.client();
    let _ = store.lock().unwrap().outbox_recover();
    let logout_client = client.clone();
    let sender = tokio::spawn(outbox_worker(ctx.clone(), client.clone()));
    let downloads = tokio::spawn(download_worker(ctx.clone(), client));
    let stop = Arc::new(AtomicBool::new(false));
    let transcriber = transcribe.then(|| {
        let (s, p, n, st) = (store.clone(), paths.clone(), notify.clone(), stop.clone());
        std::thread::spawn(move || transcription_worker(s, p, n, st))
    });
    let heartbeat = {
        let ctx = ctx.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                if ctx.connected.load(Ordering::Relaxed) {
                    let _ = ctx.store.lock().unwrap().meta_set("daemon_heartbeat", &timefmt::now().to_string());
                }
            }
        })
    };

    let mut handle = bot.spawn();
    let mut unlinked = false;
    tokio::pin!(shutdown);
    tokio::select! {
        _ = &mut handle => {}
        _ = &mut shutdown => {
            log::info!("cerrando la conexión con WhatsApp…");
            let _ = handle.shutdown().await;
        }
        _ = unlink.notified() => {
            log::info!("desvinculando este equipo de WhatsApp…");
            // Pide a WhatsApp que quite este dispositivo de la cuenta.
            let report = logout_client.logout().await;
            if !matches!(report.deregistration, whatsapp_rust::DeregistrationOutcome::Confirmed) {
                log::warn!("WhatsApp no confirmó la desvinculación; revisa Dispositivos vinculados en el teléfono");
            }
            let _ = handle.shutdown().await;
            unlinked = true;
        }
    }
    drop(logout_client);

    ctx.stop.store(true, Ordering::Relaxed);
    stop.store(true, Ordering::Relaxed);
    downloads.abort();
    sender.abort();
    heartbeat.abort();
    let _ = store.lock().unwrap().meta_set("daemon_heartbeat", "0");
    drop(transcriber);
    if unlinked {
        forget_session(&paths, &store.lock().unwrap());
        notify(WaEvent::LoggedOut);
    }
    Ok(())
}

/// Borra la sesión local de WhatsApp: la próxima vez habrá que escanear de nuevo.
pub fn forget_session(paths: &Paths, store: &Store) {
    let session = paths.session_db();
    for suffix in ["", "-wal", "-shm"] {
        let mut file = session.clone().into_os_string();
        file.push(suffix);
        let _ = std::fs::remove_file(file);
    }
    let _ = store.meta_set("wa_jid", "");
    let _ = store.meta_set("daemon_heartbeat", "0");
}

/// Dibuja el código de vinculación como QR en la terminal.
pub fn qr_terminal(code: &str) -> String {
    match qrcode::QrCode::new(code.as_bytes()) {
        Ok(qr) => qr
            .render::<qrcode::render::unicode::Dense1x2>()
            .dark_color(qrcode::render::unicode::Dense1x2::Light)
            .light_color(qrcode::render::unicode::Dense1x2::Dark)
            .build(),
        Err(_) => code.to_string(),
    }
}

/// El mismo QR como SVG, para la app de escritorio.
pub fn qr_svg(code: &str) -> String {
    match qrcode::QrCode::new(code.as_bytes()) {
        Ok(qr) => qr
            .render::<qrcode::render::svg::Color>()
            .min_dimensions(260, 260)
            .quiet_zone(true)
            .dark_color(qrcode::render::svg::Color("#111111"))
            .light_color(qrcode::render::svg::Color("#ffffff"))
            .build(),
        Err(_) => String::new(),
    }
}
