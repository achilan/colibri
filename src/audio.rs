//! Audios: decodificación con ffmpeg y transcripción local con Whisper.

use crate::paths::Paths;
use crate::store::Store;
use anyhow::{Context, Result, bail};
use std::path::Path;
use std::sync::{Arc, Mutex};

pub const DEFAULT_MODEL: &str = "large-v3-turbo-q5_0";
pub const MODEL_URL_BASE: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";

pub fn whisper_compiled() -> bool {
    cfg!(feature = "whisper")
}

/// Nombre del modelo elegido: `COLIBRI_MODEL`, el guardado, o el de defecto.
pub fn model_name(store: &Store) -> String {
    std::env::var("COLIBRI_MODEL")
        .ok()
        .or_else(|| store.meta_get("model"))
        .unwrap_or_else(|| DEFAULT_MODEL.to_string())
}

pub fn ffmpeg_available() -> bool {
    std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Notas de voz de WhatsApp (Ogg/Opus): se decodifican aquí mismo, en Rust,
/// sin depender de ningún programa instalado.
fn decode_opus16k(path: &Path) -> Result<Vec<f32>> {
    use opus_pure::{MAX_PACKET_SAMPLES, OggOpusReader, Trim};
    let file = std::fs::File::open(path)?;
    let mut reader = OggOpusReader::new(std::io::BufReader::new(file)).map_err(|e| anyhow::anyhow!("{e}"))?;
    let channels = (reader.head().channel_count as usize).max(1);
    let mut decoder = reader.head().decoder(16_000).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut trim = Trim::new(reader.head(), 16_000, channels).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut block = vec![0.0f32; MAX_PACKET_SAMPLES * channels];
    let mut pcm = Vec::new();
    for packet in reader.packets() {
        let packet = packet.map_err(|e| anyhow::anyhow!("{e}"))?;
        let n = decoder
            .decode(&packet.data, MAX_PACKET_SAMPLES, &mut block)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        pcm.extend_from_slice(trim.keep(&packet, &block[..n * channels]));
    }
    if channels == 1 {
        return Ok(pcm);
    }
    // Varias pistas: promedio a mono.
    Ok(pcm.chunks_exact(channels).map(|c| c.iter().sum::<f32>() / channels as f32).collect())
}

fn is_ogg(path: &Path) -> bool {
    use std::io::Read;
    let mut magic = [0u8; 4];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && &magic == b"OggS"
}

/// Audio a PCM mono de 16 kHz, lo que pide Whisper. Opus se decodifica en la
/// propia app; para otros formatos (AAC, MP3…) se recurre a ffmpeg si existe.
pub fn decode_pcm16k(path: &Path) -> Result<Vec<f32>> {
    if is_ogg(path) {
        match decode_opus16k(path) {
            Ok(pcm) => return Ok(pcm),
            Err(e) => log::debug!("decodificador interno: {e:#}; pruebo con ffmpeg"),
        }
    }
    decode_with_ffmpeg(path)
}

fn decode_with_ffmpeg(path: &Path) -> Result<Vec<f32>> {
    let out = std::process::Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-f", "f32le", "-"])
        .output()
        .context("este audio no es Opus y hace falta ffmpeg para abrirlo")?;
    if !out.status.success() {
        bail!("ffmpeg falló: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out
        .stdout
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect())
}

#[cfg(feature = "whisper")]
pub struct Transcriber {
    ctx: whisper_rs::WhisperContext,
    pub model: String,
}

#[cfg(feature = "whisper")]
impl Transcriber {
    pub fn load(paths: &Paths, model: &str) -> Result<Self> {
        let file = paths.model_file(model);
        if !file.exists() {
            bail!("falta el modelo {}. Descárgalo con: colibri model", file.display());
        }
        // whisper.cpp escribe mucho por stderr; lo mandamos al logger.
        whisper_rs::install_logging_hooks();
        let ctx = whisper_rs::WhisperContext::new_with_params(
            file.as_path(),
            whisper_rs::WhisperContextParameters::default(),
        )
        .map_err(|e| anyhow::anyhow!("cargando el modelo: {e}"))?;
        Ok(Self { ctx, model: model.to_string() })
    }

    /// Devuelve (texto, idioma detectado).
    pub fn transcribe(&self, pcm: &[f32]) -> Result<(String, String)> {
        use whisper_rs::{FullParams, SamplingStrategy};
        let mut state = self.ctx.create_state().map_err(|e| anyhow::anyhow!("whisper: {e}"))?;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        let lang = std::env::var("COLIBRI_LANG").unwrap_or_else(|_| "auto".into());
        params.set_language(Some(&lang));
        params.set_translate(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_special(false);
        params.set_print_timestamps(false);
        params.set_n_threads(std::thread::available_parallelism().map_or(4, |n| n.get().min(8)) as i32);
        state.full(params, pcm).map_err(|e| anyhow::anyhow!("whisper: {e}"))?;
        let mut text = String::new();
        for segment in state.as_iter() {
            text.push_str(&segment.to_string());
        }
        let detected = whisper_rs::get_lang_str(state.full_lang_id_from_state()).unwrap_or("?").to_string();
        Ok((text.split_whitespace().collect::<Vec<_>>().join(" "), detected))
    }
}

#[cfg(not(feature = "whisper"))]
pub struct Transcriber {
    pub model: String,
}

#[cfg(not(feature = "whisper"))]
impl Transcriber {
    pub fn load(_paths: &Paths, _model: &str) -> Result<Self> {
        bail!("este binario se compiló sin Whisper (cargo build --features whisper)")
    }
    pub fn transcribe(&self, _pcm: &[f32]) -> Result<(String, String)> {
        bail!("este binario se compiló sin Whisper")
    }
}

/// Transcribe un audio ya descargado y guarda el resultado.
pub fn transcribe_one(store: &Arc<Mutex<Store>>, t: &Transcriber, pk: i64, path: &str) -> Result<String> {
    let result = (|| -> Result<(String, String)> {
        let pcm = decode_pcm16k(Path::new(path))?;
        if pcm.len() < 1600 {
            // Menos de una décima de segundo: nada que oír.
            return Ok((String::new(), "?".into()));
        }
        t.transcribe(&pcm)
    })();
    let mut s = store.lock().unwrap();
    match result {
        Ok((text, lang)) => {
            let shown = if text.is_empty() { "(sin voz audible)" } else { text.as_str() };
            s.save_transcript(pk, shown, &lang, &t.model)?;
            Ok(shown.to_string())
        }
        Err(e) => {
            s.media_failed(pk, &format!("{e:#}"), 3)?;
            Err(e)
        }
    }
}

/// Vacía la cola de audios descargados. Devuelve cuántos transcribió.
pub fn drain_queue(store: &Arc<Mutex<Store>>, t: &Transcriber, max: usize) -> usize {
    let mut done = 0;
    while done < max {
        let next = store.lock().unwrap().next_to_transcribe();
        let Ok(Some((pk, path))) = next else { break };
        match transcribe_one(store, t, pk, &path) {
            Ok(text) => {
                done += 1;
                log::info!("audio #{pk} transcrito ({} caracteres)", text.chars().count());
            }
            Err(e) => log::warn!("audio #{pk}: {e:#}"),
        }
    }
    done
}

/// Descarga el modelo con curl (viene con macOS) a la carpeta de modelos.
pub fn download_model(paths: &Paths, model: &str) -> Result<()> {
    let dest = paths.model_file(model);
    if dest.exists() {
        println!("El modelo ya está en {}", dest.display());
        return Ok(());
    }
    let url = format!("{MODEL_URL_BASE}/ggml-{model}.bin");
    let tmp = dest.with_extension("bin.part");
    println!("Descargando {url}");
    let status = std::process::Command::new("curl")
        .args(["-L", "--fail", "--progress-bar", "-o"])
        .arg(&tmp)
        .arg(&url)
        .status()
        .context("no pude ejecutar curl")?;
    if !status.success() {
        let _ = std::fs::remove_file(&tmp);
        bail!("la descarga falló; revisa el nombre del modelo ({model})");
    }
    std::fs::rename(&tmp, &dest)?;
    println!("Modelo guardado en {}", dest.display());
    Ok(())
}
