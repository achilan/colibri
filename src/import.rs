//! Importa chats exportados desde el teléfono ("Exportar chat" → .zip o .txt).
//! Es la vía oficial: no toca el protocolo de WhatsApp.

use crate::paths::Paths;
use crate::store::{NewMedia, NewMessage, Store};
use crate::timefmt;
use anyhow::{Context, Result, bail};
use regex::Regex;
use std::io::Read;
use std::path::Path;

pub struct Options {
    pub name: Option<String>,
    /// Tu nombre tal como aparece en el archivo, para marcar tus mensajes.
    pub me: Option<String>,
    /// Fuerza fechas mes/día (exportaciones en inglés de EE. UU.).
    pub month_first: bool,
}

pub struct Summary {
    pub chat_name: String,
    pub parsed: usize,
    pub new: usize,
    pub audios: usize,
}

struct Line {
    a: u32,
    b: u32,
    year: i32,
    hour: u32,
    min: u32,
    sec: u32,
    pm: Option<bool>,
    sender: Option<String>,
    text: String,
}

fn fnv1a(parts: &[&str]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for p in parts {
        for b in p.as_bytes().iter().chain(&[0u8]) {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    h
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

fn kind_for(file: &str) -> &'static str {
    let ext = file.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "opus" | "ogg" | "m4a" | "mp3" | "aac" | "wav" | "amr" => "audio",
        "jpg" | "jpeg" | "png" | "gif" | "heic" => "image",
        "mp4" | "mov" | "3gp" | "mkv" => "video",
        "webp" => "sticker",
        "vcf" => "contact",
        _ => "document",
    }
}

/// Nombre del chat a partir del nombre del archivo exportado.
fn name_from_file(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("chat");
    let prefixes = [
        "Chat de WhatsApp con ",
        "WhatsApp Chat with ",
        "WhatsApp Chat - ",
        "Chat de WhatsApp - ",
        "Conversa do WhatsApp com ",
    ];
    for p in prefixes {
        if let Some(rest) = stem.strip_prefix(p) {
            return rest.trim().to_string();
        }
    }
    stem.trim().to_string()
}

pub fn import(store: &mut Store, paths: &Paths, file: &Path, opts: &Options) -> Result<Summary> {
    let is_zip = file.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    let chat_name = opts.name.clone().unwrap_or_else(|| name_from_file(file));
    let chat_jid = format!("import:{}", slug(&chat_name));
    let media_dir = paths.media_dir().join(slug(&chat_name));

    // 1. El texto del chat y, si es un zip, los audios adjuntos.
    let mut text = String::new();
    let mut audio_files: Vec<String> = Vec::new();
    if is_zip {
        let f = std::fs::File::open(file).with_context(|| format!("abriendo {}", file.display()))?;
        let mut zip = zip::ZipArchive::new(f).context("el archivo no es un zip válido")?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            // `enclosed_name` descarta rutas que intenten salir de la carpeta.
            let Some(inner) = entry.enclosed_name() else { continue };
            let Some(fname) = inner.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
            if !entry.is_file() {
                continue;
            }
            if fname.to_lowercase().ends_with(".txt") && text.is_empty() {
                entry.read_to_string(&mut text)?;
            } else if kind_for(&fname) == "audio" {
                std::fs::create_dir_all(&media_dir)?;
                let mut out = std::fs::File::create(media_dir.join(&fname))?;
                std::io::copy(&mut entry, &mut out)?;
                audio_files.push(fname);
            }
        }
        if text.is_empty() {
            bail!("el zip no contiene el .txt del chat");
        }
    } else {
        text = std::fs::read_to_string(file).with_context(|| format!("leyendo {}", file.display()))?;
    }

    // 2. Cabecera de cada mensaje, en los formatos de iOS y Android:
    //    "[15/12/26, 21:04:33] Ana: hola"   "15/12/26, 21:04 - Ana: hola"
    let header = Regex::new(
        r"^\[?(\d{1,2})[/.\-](\d{1,2})[/.\-](\d{2,4}),?[\s\u{202f}\u{a0}]+(\d{1,2}):(\d{2})(?::(\d{2}))?(?:[\s\u{202f}\u{a0}]*([AaPp])\.?[\s\u{202f}\u{a0}]?[Mm]\.?)?\]?[\s\u{202f}\u{a0}]*(?:-[\s\u{202f}\u{a0}])?(.*)$",
    )?;
    let attach_ios = Regex::new(r"^<(?:adjunto|attached|anexado|archivo adjunto):\s*([^>]+)>$")?;
    let attach_android = Regex::new(
        r"^(.+\.[A-Za-z0-9]{2,5})\s+\((?:archivo adjunto|file attached|arquivo anexado)\)$",
    )?;
    let omitted = Regex::new(
        r"(?i)^<?\s*(multimedia omitido|media omitted|audio omitido|audio omitted|imagen omitida|image omitted|video omitido|video omitted|sticker omitido|sticker omitted|documento omitido|document omitted|gif omitido|gif omitted|mídia oculta)\s*>?$",
    )?;

    let mut lines: Vec<Line> = Vec::new();
    for raw in text.lines() {
        let clean: String = raw.chars().filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{feff}')).collect();
        if let Some(c) = header.captures(&clean) {
            let n = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<u32>().ok());
            let rest = c.get(8).map_or("", |m| m.as_str());
            // "Remitente: texto". Sin remitente es un aviso del sistema.
            let (sender, body) = match rest.split_once(": ") {
                Some((s, b)) if s.chars().count() <= 60 => (Some(s.trim().to_string()), b.to_string()),
                _ => (None, rest.to_string()),
            };
            let mut year = n(3).unwrap_or(2000) as i32;
            if year < 100 {
                year += 2000;
            }
            lines.push(Line {
                a: n(1).unwrap_or(1),
                b: n(2).unwrap_or(1),
                year,
                hour: n(4).unwrap_or(0),
                min: n(5).unwrap_or(0),
                sec: n(6).unwrap_or(0),
                pm: c.get(7).map(|m| m.as_str().eq_ignore_ascii_case("p")),
                sender,
                text: body,
            });
        } else if let Some(last) = lines.last_mut() {
            // Línea de continuación de un mensaje con saltos de línea.
            last.text.push('\n');
            last.text.push_str(&clean);
        }
    }
    if lines.is_empty() {
        bail!("no reconocí ningún mensaje; ¿es un chat exportado de WhatsApp?");
    }

    // 3. ¿Día/mes o mes/día? Lo decide el propio archivo cuando puede.
    let month_first = opts.month_first
        || (lines.iter().any(|l| l.b > 12) && !lines.iter().any(|l| l.a > 12));

    let mut items: Vec<NewMessage> = Vec::new();
    let mut seq = 0u32;
    let mut last_ts = 0i64;
    for l in &lines {
        let Some(sender) = &l.sender else { continue };
        let (day, month) = if month_first { (l.b, l.a) } else { (l.a, l.b) };
        let hour = match l.pm {
            Some(true) if l.hour < 12 => l.hour + 12,
            Some(false) if l.hour == 12 => 0,
            _ => l.hour,
        };
        let Ok(ts) = timefmt::from_local(l.year as i16, month as i8, day as i8, hour as i8, l.min as i8, l.sec as i8)
        else {
            continue;
        };
        seq = if ts == last_ts { seq + 1 } else { 0 };
        last_ts = ts;

        let body = l.text.trim().to_string();
        let attached = attach_ios
            .captures(&body)
            .or_else(|| attach_android.captures(body.lines().next().unwrap_or("")))
            .map(|c| c[1].trim().to_string());
        let (kind, text, media) = if let Some(fname) = attached {
            let kind = kind_for(&fname);
            let media = (kind == "audio").then(|| {
                let present = audio_files.iter().any(|a| a == &fname);
                NewMedia {
                    path: present.then(|| media_dir.join(&fname).to_string_lossy().into_owned()),
                    state: if present { "downloaded" } else { "failed" },
                    ..Default::default()
                }
            });
            (kind, (kind != "audio").then(|| fname.clone()), media)
        } else if omitted.is_match(&body) {
            let lower = body.to_lowercase();
            let kind = if lower.contains("audio") {
                "audio"
            } else if lower.contains("imagen") || lower.contains("image") {
                "image"
            } else if lower.contains("video") {
                "video"
            } else if lower.contains("sticker") {
                "sticker"
            } else if lower.contains("document") {
                "document"
            } else {
                "media"
            };
            let media = (kind == "audio").then(|| NewMedia { state: "failed", ..Default::default() });
            (kind, None, media)
        } else {
            ("text", Some(body.clone()), None)
        };

        let from_me = opts.me.as_deref().is_some_and(|me| me.eq_ignore_ascii_case(sender));
        items.push(NewMessage {
            id: format!("imp-{:016x}", fnv1a(&[&ts.to_string(), sender, &body, &seq.to_string()])),
            chat_jid: chat_jid.clone(),
            is_group: false,
            sender_jid: None,
            sender_name: Some(sender.clone()),
            from_me,
            ts,
            kind: kind.to_string(),
            text,
            quoted_id: None,
            live: false,
            source: "import",
            media,
            reactions: Vec::new(),
        });
    }

    let senders: std::collections::BTreeSet<&str> =
        items.iter().filter(|m| !m.from_me).filter_map(|m| m.sender_name.as_deref()).collect();
    let is_group = senders.len() > 2;
    store.upsert_chat(&chat_jid, Some(&chat_name), is_group, None, "import")?;
    let audios = items.iter().filter(|m| m.media.as_ref().is_some_and(|md| md.state == "downloaded")).count();
    let new = store.insert_many(&items)?;
    Ok(Summary { chat_name, parsed: items.len(), new, audios })
}
