//! Colibrí: tu WhatsApp, legible para cualquier IA por MCP, sin salir de tu máquina.

// Las funciones asíncronas instrumentadas de whatsapp-rust necesitan más margen.
#![recursion_limit = "512"]

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use colibri::paths::Paths;
use colibri::store::{self, Store};
use colibri::{audio, import, mcp, render, status_text, timefmt};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Parser)]
#[command(name = "colibri", version, about = "Tu WhatsApp, legible para cualquier IA, sin salir de tu máquina")]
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
                rt.block_on(wa::run(paths, Arc::new(Mutex::new(store)), audio_days, true, notify, async {
                    let _ = tokio::signal::ctrl_c().await;
                }))?;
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
        Command::McpConfig => {
            let exe = std::env::current_exe()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "mcpServers": { "whatsapp": { "command": exe, "args": ["mcp"] } }
                }))?
            );
        }
    }
    Ok(())
}
