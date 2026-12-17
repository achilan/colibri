//! Colibrí: tu WhatsApp, legible para cualquier IA por MCP, sin salir de tu máquina.
//!
//! Esta librería es el motor; la usan la línea de comandos y la app de escritorio.

// Las funciones asíncronas instrumentadas de whatsapp-rust necesitan más margen.
#![recursion_limit = "512"]

pub mod audio;
pub mod connect;
pub mod import;
pub mod mcp;
pub mod paths;
pub mod redact;
pub mod render;
pub mod store;
pub mod timefmt;
#[cfg(feature = "whatsapp")]
pub mod wa;

use anyhow::Result;
use paths::Paths;
use store::Store;

/// Si la app de escritorio no está en marcha, la abre en segundo plano (sin
/// ventana). La llama el servidor MCP cuando hay un mensaje que aprobar y
/// enviar: la conexión con WhatsApp vive en la app.
pub fn ensure_app_running(store: &Store) {
    let beat = store.meta_get("daemon_heartbeat").and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    if timefmt::now() - beat < 90 {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    // Solo sabemos dónde está la app si este proceso es la propia app.
    if !exe.file_name().and_then(|f| f.to_str()).is_some_and(|f| f.starts_with("colibri-app")) {
        return;
    }
    let bundle = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(|p| p.to_path_buf());
    let _ = match bundle {
        Some(b) if cfg!(target_os = "macos") => std::process::Command::new("open")
            .args(["-g", "-j"])
            .arg(b)
            .args(["--args", "--background"])
            .spawn(),
        _ => std::process::Command::new(exe).arg("--background").spawn(),
    };
}

/// Termina el proceso al instante, sin ejecutar los destructores globales.
///
/// whisper.cpp (Metal) aborta en su destructor global si el modelo sigue
/// cargado en algún hilo, y macOS lo muestra como "se cerró inesperadamente".
/// Llamar a esto solo después de haber cerrado bien lo importante: SQLite es
/// seguro ante un corte así y la sesión de WhatsApp ya se habrá guardado.
pub fn exit_now(code: i32) -> ! {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    #[cfg(unix)]
    unsafe {
        libc::_exit(code)
    }
    #[cfg(not(unix))]
    std::process::exit(code)
}

/// Texto de estado compartido por `colibri status` y la herramienta MCP.
pub fn status_text(store: &Store, paths: &Paths) -> Result<String> {
    let s = store.stats()?;
    let mut out = format!("Colibrí {}\n", env!("CARGO_PKG_VERSION"));
    out.push_str(&format!("Guardado: {} chats, {} mensajes", s.chats, s.messages));
    if let (Some(a), Some(b)) = (s.first_ts, s.last_ts) {
        out.push_str(&format!(" (del {} al {})", timefmt::day_hm(a), timefmt::day_hm(b)));
    }
    out.push('\n');

    let beat = store.meta_get("daemon_heartbeat").and_then(|v| v.parse::<i64>().ok());
    let paired = store.meta_get("wa_jid");
    let wa = match (beat, &paired) {
        (Some(b), _) if timefmt::now() - b < 120 => "conectado y sincronizando".to_string(),
        (Some(b), Some(_)) => format!("vinculado, pero el daemon está detenido (última actividad {})", timefmt::day_hm(b)),
        (_, Some(_)) => "vinculado; el daemon no está en marcha".to_string(),
        _ if cfg!(feature = "whatsapp") => "sin vincular (ejecuta `colibri link`)".to_string(),
        _ => "no incluido en este binario".to_string(),
    };
    out.push_str(&format!("WhatsApp en vivo: {wa}\n"));

    let model = audio::model_name(store);
    let engine = if !audio::whisper_compiled() {
        "no incluido en este binario (compila con --features whisper)".to_string()
    } else if !paths.model_file(&model).exists() {
        format!("falta el modelo {model} (ejecuta `colibri model`)")
    } else {
        format!("listo, modelo {model}")
    };
    out.push_str(&format!(
        "Audios: {} en total, {} transcritos, {} por transcribir, {} por descargar, {} fallidos\n",
        s.audios, s.transcribed, s.to_transcribe, s.to_download, s.failed
    ));
    out.push_str(&format!("Transcripción: {engine}\n"));
    Ok(out)
}

