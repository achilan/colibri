//! Dónde vive todo: una sola carpeta local, privada para el usuario.

use anyhow::{Context, Result};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    /// `--home`, luego `COLIBRI_HOME`, luego la carpeta de datos del sistema.
    pub fn resolve(custom: Option<PathBuf>) -> Result<Self> {
        let root = custom
            .or_else(|| std::env::var_os("COLIBRI_HOME").map(PathBuf::from))
            .or_else(|| dirs::data_dir().map(|d| d.join("colibri")))
            .context("no pude determinar la carpeta de datos; usa --home")?;
        let paths = Self { root };
        for dir in [paths.root.clone(), paths.media_dir(), paths.models_dir()] {
            std::fs::create_dir_all(&dir).with_context(|| format!("creando {}", dir.display()))?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Solo el dueño puede entrar: aquí hay mensajes y la sesión de WhatsApp.
            let _ = std::fs::set_permissions(&paths.root, std::fs::Permissions::from_mode(0o700));
        }
        Ok(paths)
    }

    pub fn db(&self) -> PathBuf {
        self.root.join("colibri.db")
    }
    pub fn session_db(&self) -> PathBuf {
        self.root.join("session.db")
    }
    pub fn media_dir(&self) -> PathBuf {
        self.root.join("media")
    }
    pub fn models_dir(&self) -> PathBuf {
        self.root.join("models")
    }
    pub fn model_file(&self, name: &str) -> PathBuf {
        self.models_dir().join(format!("ggml-{name}.bin"))
    }
}
