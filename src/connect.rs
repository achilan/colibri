//! Conectar Colibrí a una app de IA con un clic: escribe por el usuario la
//! entrada que esa app necesita en su archivo de configuración.
//!
//! Solo toca la entrada `whatsapp`; el resto del archivo se conserva, y antes
//! de escribir se guarda una copia de seguridad al lado.

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// Nombre con el que Colibrí aparece dentro de la app de IA. Es el que el
/// usuario dirá ("usa colibri"), así que debe coincidir con el de la app.
pub const ENTRY: &str = "colibri";

/// Nombre que usaban las primeras versiones; se migra al conectar.
const LEGACY: &str = "whatsapp";

/// ¿Esta entrada antigua es de Colibrí (y no otro servidor llamado igual)?
fn is_ours(entry: &Value) -> bool {
    let command = entry.get("command").and_then(Value::as_str).unwrap_or("");
    let file = Path::new(command).file_name().and_then(|f| f.to_str()).unwrap_or("").to_lowercase();
    file.starts_with("colibri") && entry.get("args").and_then(|a| a.get(0)).and_then(Value::as_str) == Some("mcp")
}

#[derive(Debug, Clone, Serialize)]
pub struct AiApp {
    pub id: &'static str,
    pub name: &'static str,
    /// Qué hacer después de conectar para que surta efecto.
    pub after: &'static str,
    pub installed: bool,
    pub connected: bool,
    #[serde(skip)]
    pub config: PathBuf,
}

fn known() -> Vec<(&'static str, &'static str, &'static str, Option<PathBuf>)> {
    let home = dirs::home_dir();
    vec![
        (
            "claude",
            "Claude",
            "Cierra Claude por completo y vuelve a abrirlo.",
            // macOS: ~/Library/Application Support/Claude · Windows: %APPDATA%\Claude
            dirs::config_dir().map(|d| d.join("Claude").join("claude_desktop_config.json")),
        ),
        (
            "cursor",
            "Cursor",
            "Cierra Cursor y vuelve a abrirlo.",
            home.as_ref().map(|h| h.join(".cursor").join("mcp.json")),
        ),
        (
            "lmstudio",
            "LM Studio",
            "Cierra LM Studio y vuelve a abrirlo. Con un modelo local, nada sale de tu equipo.",
            home.as_ref().map(|h| h.join(".lmstudio").join("mcp.json")),
        ),
    ]
}

fn read_config(path: &Path) -> Result<Map<String, Value>> {
    if !path.exists() {
        return Ok(Map::new());
    }
    let text = std::fs::read_to_string(path).with_context(|| format!("leyendo {}", path.display()))?;
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => Ok(map),
        // Si no lo entendemos, no lo tocamos.
        _ => bail!("el archivo de configuración de la app no tiene el formato esperado; no lo he modificado"),
    }
}

fn is_connected(path: &Path) -> bool {
    read_config(path)
        .ok()
        .and_then(|c| c.get("mcpServers").cloned())
        .is_some_and(|s| s.get(ENTRY).is_some() || s.get(LEGACY).is_some_and(is_ours))
}

/// Las apps de IA que Colibrí sabe conectar, con su estado en este equipo.
pub fn apps() -> Vec<AiApp> {
    known()
        .into_iter()
        .filter_map(|(id, name, after, config)| {
            let config = config?;
            // La app está instalada si existe su carpeta de configuración.
            let installed = config.parent().is_some_and(Path::exists);
            Some(AiApp { id, name, after, installed, connected: installed && is_connected(&config), config })
        })
        .collect()
}

fn find(id: &str) -> Result<AiApp> {
    apps().into_iter().find(|a| a.id == id).with_context(|| format!("no conozco la app «{id}»"))
}

fn write_config(path: &Path, config: &Map<String, Value>) -> Result<()> {
    if path.exists() {
        let backup = path.with_extension("json.colibri-copia");
        std::fs::copy(path, &backup).with_context(|| format!("guardando copia en {}", backup.display()))?;
    }
    let text = serde_json::to_string_pretty(&Value::Object(config.clone()))? + "\n";
    // Escribir aparte y renombrar: el archivo nunca queda a medias.
    let tmp = path.with_extension("json.colibri-tmp");
    std::fs::write(&tmp, text).with_context(|| format!("escribiendo {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("guardando {}", path.display()))?;
    Ok(())
}

/// Añade (o actualiza) la entrada de Colibrí en el archivo indicado.
pub fn connect_file(path: &Path, exe: &Path) -> Result<()> {
    let mut config = read_config(path)?;
    let servers = config.entry("mcpServers").or_insert_with(|| json!({}));
    let Value::Object(servers) = servers else {
        bail!("el archivo de configuración de la app no tiene el formato esperado; no lo he modificado");
    };
    if servers.get(LEGACY).is_some_and(is_ours) {
        servers.remove(LEGACY);
    }
    servers.insert(ENTRY.to_string(), json!({ "command": exe, "args": ["mcp"] }));
    write_config(path, &config)
}

/// Quita la entrada de Colibrí; el resto queda igual.
pub fn disconnect_file(path: &Path) -> Result<()> {
    let mut config = read_config(path)?;
    let removed = match config.get_mut("mcpServers") {
        Some(Value::Object(servers)) => {
            let legacy = servers.get(LEGACY).is_some_and(is_ours) && servers.remove(LEGACY).is_some();
            servers.remove(ENTRY).is_some() || legacy
        }
        _ => false,
    };
    if removed { write_config(path, &config) } else { Ok(()) }
}

/// Conecta la app `id` a este Colibrí. Devuelve la app con su estado nuevo.
pub fn connect(id: &str, exe: &Path) -> Result<AiApp> {
    let app = find(id)?;
    if !app.installed {
        bail!("{} no está instalada en este equipo", app.name);
    }
    connect_file(&app.config, exe)?;
    find(id)
}

pub fn disconnect(id: &str) -> Result<AiApp> {
    let app = find(id)?;
    disconnect_file(&app.config)?;
    find(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("colibri-connect-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config.json")
    }

    #[test]
    fn conserva_lo_que_ya_habia() {
        let path = temp("conserva");
        std::fs::write(&path, r#"{"theme":"dark","mcpServers":{"otro":{"command":"x"}}}"#).unwrap();
        connect_file(&path, Path::new("/apps/colibri")).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["theme"], "dark");
        assert_eq!(v["mcpServers"]["otro"]["command"], "x");
        assert_eq!(v["mcpServers"][ENTRY]["command"], "/apps/colibri");
        assert_eq!(v["mcpServers"][ENTRY]["args"][0], "mcp");
        assert!(path.with_extension("json.colibri-copia").exists());
        assert!(is_connected(&path));

        disconnect_file(&path).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(v["mcpServers"].get(ENTRY).is_none());
        assert_eq!(v["mcpServers"]["otro"]["command"], "x");
        assert_eq!(v["theme"], "dark");
    }

    #[test]
    fn migra_el_nombre_antiguo_sin_tocar_servidores_ajenos() {
        let path = temp("migra");
        std::fs::write(&path, r#"{"mcpServers":{"whatsapp":{"command":"/x/Colibrí.app/Contents/MacOS/colibri-app","args":["mcp"]}}}"#).unwrap();
        assert!(is_connected(&path));
        connect_file(&path, Path::new("/apps/colibri")).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(v["mcpServers"].get("whatsapp").is_none());
        assert_eq!(v["mcpServers"][ENTRY]["command"], "/apps/colibri");

        // Un servidor "whatsapp" de otro programa no es nuestro: se respeta.
        std::fs::write(&path, r#"{"mcpServers":{"whatsapp":{"command":"/usr/bin/otro","args":["serve"]}}}"#).unwrap();
        assert!(!is_connected(&path));
        connect_file(&path, Path::new("/apps/colibri")).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["whatsapp"]["command"], "/usr/bin/otro");
        disconnect_file(&path).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["whatsapp"]["command"], "/usr/bin/otro");
        assert!(v["mcpServers"].get(ENTRY).is_none());
    }

    #[test]
    fn crea_el_archivo_si_no_existe() {
        let path = temp("crea");
        connect_file(&path, Path::new("/apps/colibri")).unwrap();
        assert!(is_connected(&path));
    }

    #[test]
    fn no_toca_un_archivo_que_no_entiende() {
        let path = temp("raro");
        std::fs::write(&path, "esto no es json {").unwrap();
        assert!(connect_file(&path, Path::new("/apps/colibri")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "esto no es json {");

        std::fs::write(&path, r#"{"mcpServers":[1,2]}"#).unwrap();
        assert!(connect_file(&path, Path::new("/apps/colibri")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"mcpServers":[1,2]}"#);
    }
}
