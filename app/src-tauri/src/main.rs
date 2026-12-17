//! Colibrí, app de escritorio. El mismo ejecutable sirve de servidor MCP
//! cuando se lanza con el argumento `mcp`: es lo que usa tu cliente de IA.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![recursion_limit = "512"]

use colibri::paths::Paths;
use colibri::store::{Chat, Msg, Stats, Store};
use colibri::wa::{self, WaEvent};
use colibri::{audio, import, mcp};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State};

struct App {
    paths: Paths,
    /// Conexión de la interfaz: ve también los chats ocultos a la IA.
    store: Arc<Mutex<Store>>,
    engine_running: AtomicBool,
    connection: Mutex<&'static str>,
    qr_svg: Mutex<Option<String>>,
    downloading_model: AtomicBool,
    model_error: Mutex<Option<String>>,
}

#[derive(Serialize)]
struct Overview {
    version: &'static str,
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
        "mcpServers": { "whatsapp": { "command": exe, "args": ["mcp"] } }
    }))
    .map_err(err)?;
    Ok(Overview {
        version: env!("CARGO_PKG_VERSION"),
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
            rt.block_on(wa::run(paths, store, 30, false, notify, std::future::pending::<()>()))
                .map_err(|e| format!("{e:#}"))
        })();
        if let Err(e) = result {
            log::error!("la conexión con WhatsApp se detuvo: {e}");
        }
        let app = handle.state::<App>();
        app.engine_running.store(false, Ordering::Relaxed);
        *app.connection.lock().unwrap() = "offline";
        let _ = handle.emit("colibri", WaEvent::Disconnected);
    });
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
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(state)
        .setup(move |app| {
            let handle = app.handle().clone();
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
            start_link
        ])
        .run(tauri::generate_context!())
        .expect("no pude iniciar Colibrí");
}
