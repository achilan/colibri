//! Colibrí, app de escritorio. El mismo ejecutable sirve de servidor MCP
//! cuando se lanza con el argumento `mcp`: es lo que usa tu cliente de IA.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![recursion_limit = "512"]

use colibri::paths::Paths;
use colibri::store::{Chat, Draft, Msg, Stats, Store};
use colibri::wa::{self, WaEvent};
use colibri::connect::{self, AiApp};
use colibri::{audio, import, mcp};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, Manager, State};
use tauri_plugin_updater::UpdaterExt;

struct App {
    paths: Paths,
    /// Conexión de la interfaz: ve también los chats ocultos a la IA.
    store: Arc<Mutex<Store>>,
    engine_running: AtomicBool,
    connection: Mutex<&'static str>,
    qr_svg: Mutex<Option<String>>,
    downloading_model: AtomicBool,
    model_error: Mutex<Option<String>>,
    /// Versión nueva disponible, si la hay.
    update: Mutex<Option<UpdateInfo>>,
    updating: AtomicBool,
    update_error: Mutex<Option<String>>,
    /// Pide al motor que desvincule este equipo de la cuenta de WhatsApp.
    unlink: Arc<tokio::sync::Notify>,
    /// Pide al motor que cierre la conexión con WhatsApp en orden.
    shutdown: Arc<tokio::sync::Notify>,
    /// El motor avisa por aquí cuando ha terminado de cerrar.
    engine_done: (std::sync::mpsc::Sender<()>, Mutex<std::sync::mpsc::Receiver<()>>),
}

#[derive(Serialize)]
struct Overview {
    version: &'static str,
    author: &'static str,
    /// needs_link | waiting_scan | connecting | connected | offline
    connection: &'static str,
    linked: bool,
    qr_svg: Option<String>,
    stats: Stats,
    whisper_compiled: bool,
    ffmpeg: bool,
    model: String,
    model_present: bool,
    downloading_model: bool,
    model_error: Option<String>,
    mcp_config: String,
    data_dir: String,
    allow_send: bool,
    allow_images: bool,
    /// direct | quick | window
    send_mode: &'static str,
    pending_drafts: i64,
    /// Nombres de las apps de IA que ya están conectadas.
    connected_apps: Vec<&'static str>,
    update: Option<UpdateInfo>,
    updating: bool,
    update_error: Option<String>,
}

#[derive(Serialize, Clone)]
struct UpdateInfo {
    version: String,
    notes: Option<String>,
}

#[derive(Serialize)]
struct ChatRow {
    #[serde(flatten)]
    chat: Chat,
    preview: Option<Msg>,
}

#[derive(Serialize)]
struct Access {
    ts: i64,
    client: String,
    tool: String,
    chat: Option<String>,
    n: i64,
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn linked(store: &Store) -> bool {
    store.meta_get("wa_jid").is_some_and(|v| !v.is_empty())
}

#[tauri::command(async)]
fn overview(app: State<'_, App>) -> Result<Overview, String> {
    let store = app.store.lock().unwrap();
    let model = audio::model_name(&store);
    let exe = std::env::current_exe().map_err(err)?;
    let mcp_config = serde_json::to_string_pretty(&serde_json::json!({
        "mcpServers": { "colibri": { "command": exe, "args": ["mcp"] } }
    }))
    .map_err(err)?;
    Ok(Overview {
        version: env!("CARGO_PKG_VERSION"),
        author: env!("CARGO_PKG_AUTHORS"),
        connection: *app.connection.lock().unwrap(),
        linked: linked(&store),
        qr_svg: app.qr_svg.lock().unwrap().clone(),
        stats: store.stats().map_err(err)?,
        whisper_compiled: audio::whisper_compiled(),
        ffmpeg: audio::ffmpeg_available(),
        model_present: app.paths.model_file(&model).exists(),
        model,
        downloading_model: app.downloading_model.load(Ordering::Relaxed),
        model_error: app.model_error.lock().unwrap().clone(),
        mcp_config,
        data_dir: app.paths.root.display().to_string(),
        allow_send: store.flag("allow_send"),
        allow_images: store.flag("allow_images"),
        send_mode: store.send_mode(),
        pending_drafts: store.outbox_pending(),
        connected_apps: connect::apps().into_iter().filter(|a| a.connected).map(|a| a.name).collect(),
        update: app.update.lock().unwrap().clone(),
        updating: app.updating.load(Ordering::Relaxed),
        update_error: app.update_error.lock().unwrap().clone(),
    })
}

#[tauri::command(async)]
fn list_chats(app: State<'_, App>, query: Option<String>) -> Result<Vec<ChatRow>, String> {
    let store = app.store.lock().unwrap();
    let chats = store.list_chats(query.as_deref(), false, true, 300).map_err(err)?;
    Ok(chats
        .into_iter()
        .map(|chat| ChatRow { preview: store.last_msg(&chat.jid), chat })
        .collect())
}

#[tauri::command(async)]
fn read_messages(app: State<'_, App>, jid: String, before: Option<i64>, limit: Option<i64>) -> Result<Vec<Msg>, String> {
    let store = app.store.lock().unwrap();
    store.read_chat(&jid, None, None, before, limit.unwrap_or(80).clamp(1, 400)).map_err(err)
}

#[tauri::command(async)]
fn search_messages(app: State<'_, App>, query: String) -> Result<Vec<Msg>, String> {
    app.store.lock().unwrap().search(&query, None, None, None, None, 80).map_err(err)
}

#[tauri::command(async)]
fn set_allowed(app: State<'_, App>, jid: String, allowed: bool) -> Result<(), String> {
    app.store.lock().unwrap().set_allowed(&jid, allowed).map_err(err)
}

#[tauri::command(async)]
fn activity(app: State<'_, App>) -> Result<Vec<Access>, String> {
    let rows = app.store.lock().unwrap().recent_access(100).map_err(err)?;
    Ok(rows.into_iter().map(|(ts, client, tool, chat, n)| Access { ts, client, tool, chat, n }).collect())
}

#[tauri::command(async)]
fn import_chat(app: State<'_, App>, handle: tauri::AppHandle, path: String, me: Option<String>) -> Result<String, String> {
    let opts = import::Options { name: None, me: me.filter(|m| !m.trim().is_empty()), month_first: false };
    let mut store = app.store.lock().unwrap();
    let s = import::import(&mut store, &app.paths, std::path::Path::new(&path), &opts).map_err(|e| format!("{e:#}"))?;
    let _ = handle.emit("colibri", WaEvent::Changed);
    Ok(format!("«{}»: {} mensajes nuevos de {} leídos.", s.chat_name, s.new, s.parsed))
}

#[tauri::command(async)]
fn download_model(handle: tauri::AppHandle) -> Result<(), String> {
    let app = handle.state::<App>();
    if app.downloading_model.swap(true, Ordering::Relaxed) {
        return Ok(());
    }
    *app.model_error.lock().unwrap() = None;
    let model = audio::model_name(&app.store.lock().unwrap());
    let paths = app.paths.clone();
    let handle = handle.clone();
    std::thread::spawn(move || {
        let result = audio::download_model(&paths, &model);
        let app = handle.state::<App>();
        if let Err(e) = result {
            *app.model_error.lock().unwrap() = Some(format!("{e:#}"));
        }
        app.downloading_model.store(false, Ordering::Relaxed);
        let _ = handle.emit("colibri", WaEvent::Changed);
    });
    Ok(())
}

/// Mensajes que la IA preparó y esperan la decisión del usuario.
#[tauri::command(async)]
fn drafts(app: State<'_, App>) -> Result<Vec<Draft>, String> {
    app.store.lock().unwrap().outbox_list(true, 50).map_err(err)
}

#[tauri::command(async)]
fn decide_draft(app: State<'_, App>, id: i64, approve: bool) -> Result<bool, String> {
    app.store.lock().unwrap().outbox_decide(id, approve).map_err(err)
}

/// Permisos de la IA: "send" (preparar mensajes) e "images" (ver fotos).
#[tauri::command(async)]
fn set_permission(app: State<'_, App>, what: String, on: bool) -> Result<(), String> {
    let key = match what.as_str() {
        "send" => "allow_send",
        "images" => "allow_images",
        _ => return Err("permiso desconocido".into()),
    };
    app.store.lock().unwrap().set_flag(key, on).map_err(err)
}

/// Pregunta a GitHub si hay una versión más nueva. Las versiones van firmadas
/// con la clave del proyecto y la app rechaza cualquiera que no lo esté.
async fn check_update(handle: &tauri::AppHandle) -> Option<tauri_plugin_updater::Update> {
    let found = match handle.updater() {
        Ok(updater) => updater.check().await,
        Err(e) => Err(e),
    };
    let app = handle.state::<App>();
    match found {
        Ok(update) => {
            *app.update.lock().unwrap() =
                update.as_ref().map(|u| UpdateInfo { version: u.version.clone(), notes: u.body.clone() });
            let _ = handle.emit("colibri", WaEvent::Changed);
            update
        }
        Err(e) => {
            log::info!("no pude comprobar actualizaciones: {e}");
            None
        }
    }
}

/// Pregunta con un aviso del sistema si se envía un mensaje preparado por la
/// IA, sin abrir la ventana de Colibrí. `None` = no decidió (revisarlo en la app).
fn quick_confirm(handle: &tauri::AppHandle, draft: &Draft) -> Option<bool> {
    let who = if draft.client.is_empty() { "Tu IA" } else { draft.client.as_str() };
    let body = format!("{who} preparó este mensaje de WhatsApp para {}:\n\n{}", draft.chat_name, draft.text);
    #[cfg(target_os = "macos")]
    {
        let _ = handle;
        // Texto como literal de AppleScript: se escapan barra y comillas, nada más.
        let lit = body.replace('\\', "\\\\").replace('"', "\\\"").replace('\r', "").replace('\n', "\\n");
        let icon = std::env::current_exe()
            .ok()
            .and_then(|e| e.ancestors().find(|p| p.extension().is_some_and(|x| x == "app")).map(|p| p.join("Contents/Resources/icon.icns")))
            .filter(|p| p.exists())
            .map(|p| format!(" with icon POSIX file \"{}\"", p.display().to_string().replace('\\', "\\\\").replace('"', "\\\"")))
            .unwrap_or_default();
        // Sin botón por defecto: pulsar Intro sin querer no envía nada.
        let script = format!(
            "display dialog \"{lit}\" with title \"Colibrí\" buttons {{\"Abrir Colibrí\", \"Descartar\", \"Enviar\"}} cancel button \"Descartar\"{icon} giving up after 240"
        );
        let out = std::process::Command::new("osascript").arg("-e").arg(script).output().ok()?;
        let answer = String::from_utf8_lossy(&out.stdout).to_string();
        if !out.status.success() {
            return Some(false); // "Descartar" es el botón de cancelar
        }
        if answer.contains("gave up:true") || answer.contains("Abrir Colibrí") {
            return None;
        }
        Some(answer.contains("button returned:Enviar"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
        Some(
            handle
                .dialog()
                .message(body)
                .title("Colibrí")
                .buttons(MessageDialogButtons::OkCancelCustom("Enviar".into(), "Descartar".into()))
                .blocking_show(),
        )
    }
}

/// Cierra la conexión en orden, abre la app recién instalada y sale.
fn relaunch(handle: &tauri::AppHandle) -> ! {
    let app = handle.state::<App>();
    if app.engine_running.load(Ordering::Relaxed) {
        app.shutdown.notify_one();
        let _ = app.engine_done.1.lock().unwrap().recv_timeout(std::time::Duration::from_secs(4));
    }
    if let Ok(exe) = std::env::current_exe() {
        // En Mac se abre el paquete .app; en el resto, el ejecutable.
        let bundle = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(|p| p.to_path_buf());
        let _ = match bundle {
            Some(b) if cfg!(target_os = "macos") => std::process::Command::new("open").arg("-n").arg(b).spawn(),
            _ => std::process::Command::new(exe).spawn(),
        };
    }
    colibri::exit_now(0)
}

async fn run_update(handle: tauri::AppHandle) {
    let app = handle.state::<App>();
    if app.updating.swap(true, Ordering::Relaxed) {
        return;
    }
    *app.update_error.lock().unwrap() = None;
    let _ = handle.emit("colibri", WaEvent::Changed);
    let result = match check_update(&handle).await {
        Some(update) => update.download_and_install(|_, _| {}, || {}).await.map(|_| true),
        None => Ok(false),
    };
    match result {
        Ok(true) => {
            log::info!("actualización instalada; reiniciando");
            relaunch(&handle);
        }
        Ok(false) => {}
        Err(e) => {
            log::warn!("no se pudo actualizar: {e}");
            *app.update_error.lock().unwrap() = Some(e.to_string());
        }
    }
    app.updating.store(false, Ordering::Relaxed);
    let _ = handle.emit("colibri", WaEvent::Changed);
}

/// Descarga la versión nueva, comprueba su firma, la instala y reinicia.
#[tauri::command]
async fn install_update(handle: tauri::AppHandle) -> Result<(), String> {
    run_update(handle).await;
    Ok(())
}

/// Cómo se aprueban los envíos: "direct", "quick" o "window".
#[tauri::command(async)]
fn set_send_mode(app: State<'_, App>, mode: String) -> Result<(), String> {
    app.store.lock().unwrap().set_send_mode(&mode).map_err(err)
}

/// Apps de IA que Colibrí puede conectar con un clic.
#[tauri::command(async)]
fn ai_apps() -> Vec<AiApp> {
    connect::apps()
}

#[tauri::command(async)]
fn connect_ai(id: String) -> Result<AiApp, String> {
    let exe = std::env::current_exe().map_err(err)?;
    connect::connect(&id, &exe).map_err(|e| format!("{e:#}"))
}

#[tauri::command(async)]
fn disconnect_ai(id: String) -> Result<AiApp, String> {
    connect::disconnect(&id).map_err(|e| format!("{e:#}"))
}

/// Desvincula este equipo de WhatsApp y, si se pide, borra los chats guardados.
#[tauri::command(async)]
fn unlink_whatsapp(handle: tauri::AppHandle, delete_data: bool) -> Result<String, String> {
    let app = handle.state::<App>();
    let mut confirmed = true;
    if app.engine_running.load(Ordering::Relaxed) {
        {
            let done = app.engine_done.1.lock().unwrap();
            while done.try_recv().is_ok() {}
            app.unlink.notify_one();
            // El motor avisa a WhatsApp, cierra y borra la sesión local.
            confirmed = done.recv_timeout(std::time::Duration::from_secs(25)).is_ok();
        }
    }
    {
        let mut store = app.store.lock().unwrap();
        if linked(&store) {
            // No había conexión (o no respondió): olvidamos la sesión igualmente.
            wa::forget_session(&app.paths, &store);
            confirmed = false;
        }
        if delete_data {
            store.wipe().map_err(err)?;
            let media = app.paths.media_dir();
            let _ = std::fs::remove_dir_all(&media);
            let _ = std::fs::create_dir_all(&media);
        }
    }
    *app.qr_svg.lock().unwrap() = None;
    *app.connection.lock().unwrap() = "needs_link";
    let _ = handle.emit("colibri", WaEvent::Changed);
    Ok(if confirmed {
        "Equipo desvinculado de WhatsApp.".into()
    } else {
        "Sesión borrada en este equipo. Si «Colibrí» sigue en Dispositivos vinculados de tu teléfono, quítalo ahí.".into()
    })
}

/// Arranca la conexión con WhatsApp. Si no hay sesión, emitirá un QR.
#[tauri::command(async)]
fn start_link(handle: tauri::AppHandle) -> Result<(), String> {
    start_engine(&handle);
    Ok(())
}

fn start_engine(handle: &tauri::AppHandle) {
    let app = handle.state::<App>();
    if app.engine_running.swap(true, Ordering::Relaxed) {
        return;
    }
    *app.connection.lock().unwrap() = "connecting";
    let paths = app.paths.clone();
    let handle = handle.clone();
    std::thread::spawn(move || {
        let notify_handle = handle.clone();
        let notify: wa::Notify = Arc::new(move |event: WaEvent| {
            let app = notify_handle.state::<App>();
            match &event {
                WaEvent::Qr { code } => {
                    *app.qr_svg.lock().unwrap() = Some(wa::qr_svg(code));
                    *app.connection.lock().unwrap() = "waiting_scan";
                }
                WaEvent::Paired => {
                    *app.qr_svg.lock().unwrap() = None;
                    *app.connection.lock().unwrap() = "connecting";
                }
                WaEvent::Connected => {
                    *app.qr_svg.lock().unwrap() = None;
                    *app.connection.lock().unwrap() = "connected";
                }
                WaEvent::Disconnected => *app.connection.lock().unwrap() = "offline",
                WaEvent::LoggedOut => *app.connection.lock().unwrap() = "needs_link",
                WaEvent::Changed | WaEvent::History { .. } => {}
            }
            let _ = notify_handle.emit("colibri", event);
        });
        let result = (|| -> Result<(), String> {
            // El motor usa su propia conexión a la base.
            let store = Arc::new(Mutex::new(Store::open(&paths.db()).map_err(err)?));
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map_err(err)?;
            let stop = handle.state::<App>().shutdown.clone();
            let unlink = handle.state::<App>().unlink.clone();
            rt.block_on(wa::run(paths, store, 30, false, notify, async move { stop.notified().await }, unlink))
                .map_err(|e| format!("{e:#}"))
        })();
        if let Err(e) = result {
            log::error!("la conexión con WhatsApp se detuvo: {e}");
        }
        let app = handle.state::<App>();
        app.engine_running.store(false, Ordering::Relaxed);
        *app.connection.lock().unwrap() = "offline";
        let _ = app.engine_done.0.send(());
        let _ = handle.emit("colibri", WaEvent::Disconnected);
    });
}

/// Trae la ventana al frente (y, en Mac, devuelve el icono al Dock).
fn show_main(app: &tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Esconde la ventana; Colibrí sigue sincronizando desde la barra de menús.
fn hide_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
}

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let about = MenuItem::with_id(
        app,
        "about",
        concat!("Colibrí ", env!("CARGO_PKG_VERSION"), " · por Anthony Chilán"),
        false,
        None::<&str>,
    )?;
    let open = MenuItem::with_id(app, "open", "Abrir Colibrí", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Salir de Colibrí", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[&about, &PredefinedMenuItem::separator(app)?, &open, &PredefinedMenuItem::separator(app)?, &quit],
    )?;
    let mut tray = TrayIconBuilder::with_id("colibri")
        .tooltip("Colibrí sigue sincronizando tus chats")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main(app),
            "quit" => app.exit(0),
            _ => {}
        });
    // En Mac, un icono monocromo que se adapta a la barra clara u oscura.
    #[cfg(target_os = "macos")]
    {
        tray = tray.icon_templated(tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?);
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,colibri=info,colibri_app=info"))
        .format_timestamp_secs()
        .init();

    let paths = Paths::resolve(None).expect("no pude preparar la carpeta de datos");

    // Modo servidor MCP: sin ventana, hablando por stdin/stdout.
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        let store = Store::open(&paths.db()).expect("no pude abrir la base de datos");
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        if let Err(e) = rt.block_on(mcp::serve_stdio(Arc::new(Mutex::new(store)), paths)) {
            eprintln!("colibri mcp: {e:#}");
            std::process::exit(1);
        }
        return;
    }

    let mut store = Store::open(&paths.db()).expect("no pude abrir la base de datos");
    store.see_blocked = true;
    let was_linked = linked(&store);
    let state = App {
        paths: paths.clone(),
        store: Arc::new(Mutex::new(store)),
        engine_running: AtomicBool::new(false),
        connection: Mutex::new(if was_linked { "connecting" } else { "needs_link" }),
        qr_svg: Mutex::new(None),
        downloading_model: AtomicBool::new(false),
        model_error: Mutex::new(None),
        update: Mutex::new(None),
        updating: AtomicBool::new(false),
        update_error: Mutex::new(None),
        unlink: Arc::new(tokio::sync::Notify::new()),
        shutdown: Arc::new(tokio::sync::Notify::new()),
        engine_done: {
            let (tx, rx) = std::sync::mpsc::channel();
            (tx, Mutex::new(rx))
        },
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(state)
        // Cerrar la ventana no detiene Colibrí: se queda en segundo plano.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                hide_main(window.app_handle());
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            build_tray(app)?;
            // Cola de transcripción: funciona aunque no haya conexión (chats importados).
            {
                let store = Arc::new(Mutex::new(Store::open(&paths.db())?));
                let (paths, h) = (paths.clone(), handle.clone());
                let notify: wa::Notify = Arc::new(move |e| {
                    let _ = h.emit("colibri", e);
                });
                std::thread::spawn(move || {
                    wa::transcription_worker(store, paths, notify, Arc::new(AtomicBool::new(false)))
                });
            }
            // Si la IA deja un mensaje por aprobar, la ventana vuelve al frente.
            {
                let h = handle.clone();
                std::thread::spawn(move || {
                    let mut seen = std::collections::HashSet::new();
                    loop {
                        std::thread::sleep(std::time::Duration::from_secs(1));
                        let (drafts, mode) = {
                            let app = h.state::<App>();
                            let store = app.store.lock().unwrap();
                            (store.outbox_list(true, 10).unwrap_or_default(), store.send_mode())
                        };
                        for draft in drafts {
                            if !seen.insert(draft.id) {
                                continue;
                            }
                            let _ = h.emit("colibri", WaEvent::Changed);
                            // Envío directo: un borrador creado por un servidor
                            // antiguo se aprueba solo, dentro del tope de seguridad.
                            if mode == "direct" {
                                let app = h.state::<App>();
                                let store = app.store.lock().unwrap();
                                if store.direct_send_allowed() {
                                    let _ = store.outbox_decide(draft.id, true);
                                    continue;
                                }
                            }
                            // Los mensajes largos se revisan enteros en la ventana.
                            if mode == "window" || draft.text.chars().count() > 600 {
                                show_main(&h);
                                continue;
                            }
                            let h2 = h.clone();
                            std::thread::spawn(move || {
                                match quick_confirm(&h2, &draft) {
                                    Some(approve) => {
                                        let _ = h2.state::<App>().store.lock().unwrap().outbox_decide(draft.id, approve);
                                    }
                                    None => show_main(&h2),
                                }
                                let _ = h2.emit("colibri", WaEvent::Changed);
                            });
                        }
                    }
                });
            }
            // Actualizaciones: una comprobación al arrancar y otra cada seis horas.
            // Solo avisa; instalar lo decide el usuario. La autoprueba
            // COLIBRI_SELFTEST_UPDATE=1 instala sin preguntar y no reabre la app.
            {
                let h = handle.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                    if std::env::var_os("COLIBRI_SELFTEST_UPDATE").is_some() {
                        let code = match check_update(&h).await {
                            Some(u) => match u.download_and_install(|_, _| {}, || {}).await {
                                Ok(()) => {
                                    eprintln!("AUTOPRUEBA: instalada la versión {}", u.version);
                                    0
                                }
                                Err(e) => {
                                    eprintln!("AUTOPRUEBA: fallo al instalar: {e}");
                                    2
                                }
                            },
                            None => {
                                eprintln!("AUTOPRUEBA: no hay versión nueva");
                                3
                            }
                        };
                        colibri::exit_now(code);
                    }
                    loop {
                        check_update(&h).await;
                        tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
                    }
                });
            }
            // Autoprueba: COLIBRI_QUIT_AFTER=N sale a los N segundos por la misma
            // vía que "Salir de Colibrí", para comprobar el cierre sin intervención.
            if let Some(secs) = std::env::var("COLIBRI_QUIT_AFTER").ok().and_then(|v| v.parse::<u64>().ok()) {
                let h = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(secs));
                    h.exit(0);
                });
            }
            // Abierta por el servidor MCP para enviar un mensaje: sin ventana.
            if std::env::args().any(|a| a == "--background") {
                hide_main(&handle);
            }
            if was_linked {
                start_engine(&handle);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            overview,
            list_chats,
            read_messages,
            search_messages,
            set_allowed,
            activity,
            import_chat,
            download_model,
            drafts,
            decide_draft,
            set_permission,
            set_send_mode,
            install_update,
            unlink_whatsapp,
            ai_apps,
            connect_ai,
            disconnect_ai,
            start_link
        ])
        .build(tauri::generate_context!())
        .expect("no pude iniciar Colibrí")
        .run(|_app, _event| {
            // En Mac, pulsar el icono del Dock vuelve a mostrar la ventana.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                show_main(_app);
            }
            if let tauri::RunEvent::Exit = _event {
                // Salida ordenada: cerrar la conexión con WhatsApp (guarda la
                // sesión) y terminar sin pasar por los destructores de Whisper.
                let app = _app.state::<App>();
                if app.engine_running.load(Ordering::Relaxed) {
                    app.shutdown.notify_one();
                    let _ = app.engine_done.1.lock().unwrap().recv_timeout(std::time::Duration::from_secs(4));
                }
                colibri::exit_now(0);
            }
        });
}
