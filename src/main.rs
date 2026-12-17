//! Colibrí: tu WhatsApp, legible para cualquier IA por MCP, sin salir de tu máquina.

// Las funciones asíncronas instrumentadas de whatsapp-rust necesitan más margen.
#![recursion_limit = "512"]

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use colibri::paths::Paths;
use colibri::store::{self, Store};
use colibri::{audio, connect, import, mcp, render, status_text, timefmt};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Parser)]
#[command(name = "colibri", version, author = "Anthony Chilán", after_help = "Creado por Anthony Chilán · https://github.com/achilan/colibri", about = "Tu WhatsApp, legible para cualquier IA, sin salir de tu máquina")]
struct Cli {
    /// Carpeta de datos (por defecto la del sistema, o COLIBRI_HOME).
    #[arg(long, global = true)]
    home: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Vincula este equipo a tu WhatsApp (muestra un QR) y empieza a sincronizar.
    Link {
        /// Transcribir audios del historial de los últimos N días.
        #[arg(long, default_value_t = 30)]
        audio_days: i64,
    },
    /// Mantiene la sincronización con WhatsApp y transcribe los audios que llegan.
    Daemon {
        #[arg(long, default_value_t = 30)]
        audio_days: i64,
    },
    /// Servidor MCP por stdio: es lo que lanza tu cliente de IA.
    Mcp,
    /// Importa un chat exportado desde el teléfono (.zip o .txt).
    Import {
        file: PathBuf,
        /// Nombre del chat (por defecto se deduce del archivo).
        #[arg(long)]
        name: Option<String>,
        /// Tu nombre tal como sale en el archivo, para marcar tus mensajes.
        #[arg(long)]
        me: Option<String>,
        /// Las fechas del archivo son mes/día en vez de día/mes.
        #[arg(long)]
        month_first: bool,
    },
    /// Qué hay guardado y qué falta.
    Status,
    /// Lista los chats.
    Chats {
        query: Option<String>,
        #[arg(long, default_value_t = 40)]
        limit: i64,
    },
    /// Muestra los últimos mensajes de un chat.
    Read {
        chat: String,
        #[arg(long, default_value_t = 30)]
        limit: i64,
    },
    /// Busca en mensajes y transcripciones.
    Search { query: Vec<String> },
    /// Impide que la IA vea un chat.
    Block { chat: String },
    /// Vuelve a permitir un chat bloqueado.
    Allow { chat: String },
    /// Transcribe ahora los audios pendientes.
    Transcribe {
        #[arg(long, default_value_t = 100000)]
        max: usize,
    },
    /// Descarga el modelo de Whisper para transcribir.
    Model {
        /// Por ejemplo: large-v3-turbo-q5_0 (defecto), small, base, tiny.
        name: Option<String>,
    },
    /// Qué ha leído cada cliente de IA últimamente.
    Log {
        #[arg(long, default_value_t = 30)]
        limit: i64,
    },
    /// Desvincula este equipo de tu WhatsApp (desaparece de Dispositivos vinculados).
    Unlink {
        /// Borra también los chats y audios guardados en este equipo.
        #[arg(long)]
        delete_data: bool,
    },
    /// Mensajes que la IA preparó y esperan tu decisión.
    Outbox,
    /// Aprueba un mensaje preparado: se enviará por WhatsApp.
    Approve { id: i64 },
    /// Descarta un mensaje preparado.
    Reject { id: i64 },
    /// Cómo se aprueban los envíos de la IA: direct (sin aviso), quick (aviso
    /// del sistema) o window (en la ventana de Colibrí). Sin valor, lo muestra.
    SendMode { mode: Option<String> },
    /// Permisos de la IA: `colibri permit send on`, `colibri permit images off`.
    Permit { what: String, state: String },
    /// Conecta Colibrí a una app de IA (claude, cursor, lmstudio). Sin nombre, las lista.
    Connect {
        app: Option<String>,
        /// Ejecutable que debe lanzar la app de IA (por defecto, este mismo).
        #[arg(long)]
        exe: Option<PathBuf>,
        /// Desconecta en vez de conectar.
        #[arg(long)]
        remove: bool,
    },
    /// Imprime la configuración MCP para pegar en tu cliente de IA.
    McpConfig,
}

fn pick_chat(store: &Store, q: &str) -> Result<store::Chat> {
    let found = store.find_chats(q, true)?;
    match found.len() {
        0 => bail!("ningún chat coincide con «{q}»"),
        1 => Ok(found.into_iter().next().unwrap()),
        _ => bail!(
            "varios chats coinciden con «{q}»:\n{}",
            found.iter().take(15).map(|c| format!("  {}", c.name)).collect::<Vec<_>>().join("\n")
        ),
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    // Los registros van siempre a stderr: stdout es del protocolo MCP.
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,colibri=info"))
        .format_timestamp_secs()
        .init();

    let paths = Paths::resolve(cli.home)?;
    let mut store = Store::open(&paths.db())?;

    match cli.command {
        Command::Link { audio_days } | Command::Daemon { audio_days } => {
            #[cfg(feature = "whatsapp")]
            {
                use colibri::wa::{self, WaEvent};
                eprintln!("Colibrí solo lee: no envía mensajes ni marca nada como leído. Ctrl+C para salir.");
                let notify: wa::Notify = Arc::new(|event| match event {
                    WaEvent::Qr { code } => eprintln!(
                        "\nEscanea este código desde WhatsApp > Dispositivos vinculados > Vincular un dispositivo:\n\n{}\n",
                        wa::qr_terminal(&code)
                    ),
                    WaEvent::Paired => eprintln!("Vinculado. Sincronizando el historial; puede tardar unos minutos."),
                    WaEvent::Connected => eprintln!("Conectado a WhatsApp."),
                    WaEvent::Disconnected => eprintln!("Desconectado; reintentando…"),
                    WaEvent::LoggedOut => eprintln!("WhatsApp cerró esta sesión. Ejecuta `colibri link` para volver a vincular."),
                    WaEvent::History { chats, messages } => eprintln!("Historial: {chats} chats, {messages} mensajes nuevos."),
                    WaEvent::Changed => {}
                });
                let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
                rt.block_on(wa::run(
                    paths,
                    Arc::new(Mutex::new(store)),
                    audio_days,
                    true,
                    notify,
                    async {
                        let _ = tokio::signal::ctrl_c().await;
                    },
                    Arc::new(tokio::sync::Notify::new()),
                ))?;
                // La conexión ya se cerró en orden; evitamos el aborto de Whisper al salir.
                colibri::exit_now(0);
            }
            #[cfg(not(feature = "whatsapp"))]
            {
                let _ = audio_days;
                bail!("este binario se compiló sin la conexión a WhatsApp");
            }
        }
        Command::Mcp => {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
            rt.block_on(mcp::serve_stdio(Arc::new(Mutex::new(store)), paths))?;
        }
        Command::Import { file, name, me, month_first } => {
            let s = import::import(&mut store, &paths, &file, &import::Options { name, me, month_first })?;
            println!(
                "Chat «{}»: {} mensajes leídos, {} nuevos, {} audios listos para transcribir.",
                s.chat_name, s.parsed, s.new, s.audios
            );
            if s.audios > 0 {
                println!("Transcríbelos con: colibri transcribe");
            }
        }
        Command::Status => {
            print!("{}", status_text(&store, &paths)?);
            println!("Datos en: {}", paths.root.display());
        }
        Command::Chats { query, limit } => {
            for c in store.list_chats(query.as_deref(), false, true, limit)? {
                println!("{}", render::chat_line(&c));
            }
        }
        Command::Read { chat, limit } => {
            let c = pick_chat(&store, &chat)?;
            print!("{}", render::conversation(&store.read_chat(&c.jid, None, None, None, limit)?));
        }
        Command::Search { query } => {
            print!("{}", render::mixed(&store.search(&query.join(" "), None, None, None, None, 50)?));
        }
        Command::Block { chat } => {
            let c = pick_chat(&store, &chat)?;
            store.set_allowed(&c.jid, false)?;
            println!("La IA ya no puede ver «{}».", c.name);
        }
        Command::Allow { chat } => {
            let c = pick_chat(&store, &chat)?;
            store.set_allowed(&c.jid, true)?;
            println!("La IA puede volver a ver «{}».", c.name);
        }
        Command::Transcribe { max } => {
            let model = audio::model_name(&store);
            let t = audio::Transcriber::load(&paths, &model)?;
            let store = Arc::new(Mutex::new(store));
            let n = audio::drain_queue(&store, &t, max);
            println!("{n} audios transcritos.");
        }
        Command::Model { name } => {
            let model = name.unwrap_or_else(|| audio::model_name(&store));
            audio::download_model(&paths, &model)?;
            store.meta_set("model", &model)?;
        }
        Command::Log { limit } => {
            for (ts, client, tool, chat, n) in store.recent_access(limit)? {
                println!(
                    "{}  {:<16} {:<16} {:>4} mensajes  {}",
                    timefmt::day_hm(ts),
                    client,
                    tool,
                    n,
                    chat.unwrap_or_default()
                );
            }
        }
        Command::Unlink { delete_data } => {
            #[cfg(feature = "whatsapp")]
            {
                use colibri::wa::{self, WaEvent};
                let was_linked = store.meta_get("wa_jid").is_some_and(|v| !v.is_empty());
                let media = paths.media_dir();
                if was_linked {
                    let unlink = Arc::new(tokio::sync::Notify::new());
                    let trigger = unlink.clone();
                    // En cuanto haya conexión, pedimos la desvinculación.
                    let notify: wa::Notify = Arc::new(move |event| {
                        if matches!(event, WaEvent::Connected) {
                            trigger.notify_one();
                        }
                    });
                    let shared = Arc::new(Mutex::new(Store::open(&paths.db())?));
                    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
                    let p = paths.clone();
                    rt.block_on(wa::run(p, shared.clone(), 0, false, notify, tokio::time::sleep(std::time::Duration::from_secs(40)), unlink))?;
                    if shared.lock().unwrap().meta_get("wa_jid").is_some_and(|v| !v.is_empty()) {
                        // No hubo conexión a tiempo: al menos olvidamos la sesión local.
                        wa::forget_session(&paths, &shared.lock().unwrap());
                        println!("No pude avisar a WhatsApp. Sesión local borrada; quita «Colibrí» a mano en tu teléfono, en Dispositivos vinculados.");
                    } else {
                        println!("Equipo desvinculado de WhatsApp.");
                    }
                } else {
                    println!("Este equipo no estaba vinculado.");
                }
                if delete_data {
                    store.wipe()?;
                    let _ = std::fs::remove_dir_all(&media);
                    let _ = std::fs::create_dir_all(&media);
                    println!("Chats y audios guardados: borrados.");
                }
                colibri::exit_now(0);
            }
            #[cfg(not(feature = "whatsapp"))]
            {
                let _ = delete_data;
                bail!("este binario se compiló sin la conexión a WhatsApp");
            }
        }
        Command::Outbox => {
            println!(
                "La IA {} preparar mensajes y {} ver fotos.",
                if store.flag("allow_send") { "puede" } else { "no puede" },
                if store.flag("allow_images") { "puede" } else { "no puede" }
            );
            for d in store.outbox_list(false, 30)? {
                println!("{:>4}  {:<9} {:<22} {}", d.id, d.state, d.chat_name, d.text.replace('\n', " "));
            }
        }
        Command::Approve { id } => {
            if store.outbox_decide(id, true)? {
                println!("Aprobado. Se enviará en cuanto Colibrí esté conectado.");
            } else {
                println!("No hay ningún borrador {id} esperando.");
            }
        }
        Command::Reject { id } => {
            if store.outbox_decide(id, false)? {
                println!("Descartado.");
            } else {
                println!("No hay ningún borrador {id} esperando.");
            }
        }
        Command::SendMode { mode } => {
            if let Some(mode) = mode {
                store.set_send_mode(&mode)?;
            }
            println!("Envíos de la IA: {}", match store.send_mode() {
                "direct" => "directos, sin aviso de Colibrí",
                "window" => "se aprueban en la ventana de Colibrí",
                _ => "se aprueban con un aviso rápido",
            });
        }
        Command::Permit { what, state } => {
            let key = match what.as_str() {
                "send" | "enviar" => "allow_send",
                "images" | "fotos" => "allow_images",
                _ => bail!("permisos disponibles: send, images (para el modo de envío usa `colibri send-mode`)"),
            };
            let on = matches!(state.as_str(), "on" | "si" | "sí" | "1");
            store.set_flag(key, on)?;
            println!("{what}: {}", if on { "permitido" } else { "no permitido" });
        }
        Command::Connect { app: None, .. } => {
            for a in connect::apps() {
                let state = match (a.installed, a.connected) {
                    (false, _) => "no instalada",
                    (true, true) => "conectada",
                    (true, false) => "lista para conectar",
                };
                println!("{:<9} {:<10} {state}", a.id, a.name);
            }
        }
        Command::Connect { app: Some(id), remove, exe } => {
            if remove {
                let a = connect::disconnect(&id)?;
                println!("{} ya no está conectada a Colibrí. {}", a.name, a.after);
            } else {
                let exe = match exe {
                    Some(e) => e,
                    None => std::env::current_exe()?,
                };
                let a = connect::connect(&id, &exe)?;
                println!("{} conectada. {}", a.name, a.after);
            }
        }
        Command::McpConfig => {
            let exe = std::env::current_exe()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "mcpServers": { "colibri": { "command": exe, "args": ["mcp"] } }
                }))?
            );
        }
    }
    Ok(())
}
