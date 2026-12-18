//! Almacén local: SQLite en modo WAL con búsqueda de texto (FTS5).
//!
//! El daemon es quien escribe mensajes; el servidor MCP lee (y solo anota el
//! registro de accesos y las transcripciones pedidas a mano).

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value};
use std::path::Path;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS chats (
    jid      TEXT PRIMARY KEY,
    name     TEXT,
    is_group INTEGER NOT NULL DEFAULT 0,
    last_ts  INTEGER NOT NULL DEFAULT 0,
    unread   INTEGER NOT NULL DEFAULT 0,
    allowed  INTEGER NOT NULL DEFAULT 1,
    source   TEXT NOT NULL DEFAULT 'whatsapp'
);
CREATE TABLE IF NOT EXISTS contacts (
    jid       TEXT PRIMARY KEY,
    name      TEXT,
    push_name TEXT
);
CREATE TABLE IF NOT EXISTS jid_alias (
    alias TEXT PRIMARY KEY,
    jid   TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS messages (
    pk          INTEGER PRIMARY KEY,
    id          TEXT NOT NULL,
    chat_jid    TEXT NOT NULL,
    sender_jid  TEXT,
    sender_name TEXT,
    from_me     INTEGER NOT NULL DEFAULT 0,
    ts          INTEGER NOT NULL,
    kind        TEXT NOT NULL,
    text        TEXT,
    quoted_id   TEXT,
    UNIQUE (chat_jid, id)
);
CREATE INDEX IF NOT EXISTS messages_chat_ts ON messages (chat_jid, ts, pk);
CREATE INDEX IF NOT EXISTS messages_ts ON messages (ts);
CREATE TABLE IF NOT EXISTS media (
    message_pk      INTEGER PRIMARY KEY,
    mime            TEXT,
    duration_s      INTEGER,
    path            TEXT,
    -- pending | downloaded | transcribed | skipped | failed
    state           TEXT NOT NULL,
    priority        INTEGER NOT NULL DEFAULT 0,
    attempts        INTEGER NOT NULL DEFAULT 0,
    error           TEXT,
    direct_path     TEXT,
    media_key       BLOB,
    file_enc_sha256 BLOB,
    file_sha256     BLOB,
    file_length     INTEGER
);
CREATE INDEX IF NOT EXISTS media_state ON media (state, priority);
CREATE TABLE IF NOT EXISTS transcripts (
    message_pk INTEGER PRIMARY KEY,
    text       TEXT NOT NULL,
    lang       TEXT,
    model      TEXT,
    created_ts INTEGER NOT NULL
);
CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts
    USING fts5 (body, tokenize = 'unicode61 remove_diacritics 2');
CREATE TABLE IF NOT EXISTS access_log (
    ts         INTEGER NOT NULL,
    client     TEXT,
    tool       TEXT NOT NULL,
    chat_jid   TEXT,
    n_messages INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS outbox (
    id         INTEGER PRIMARY KEY,
    chat_jid   TEXT NOT NULL,
    text       TEXT NOT NULL,
    client     TEXT,
    -- draft | approved | sending | sent | rejected | failed
    state      TEXT NOT NULL DEFAULT 'draft',
    created_ts INTEGER NOT NULL,
    decided_ts INTEGER,
    message_id TEXT,
    error      TEXT
);
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#;

/// Cambios de esquema posteriores a la primera versión, en orden. Cada uno se
/// aplica una sola vez; `PRAGMA user_version` recuerda cuántos van.
const MIGRATIONS: &[&str] = &[
    // 1 · Ediciones y reacciones.
    "ALTER TABLE messages ADD COLUMN edited_ts INTEGER;
     CREATE TABLE reactions (
         message_pk INTEGER NOT NULL,
         sender_jid TEXT NOT NULL,
         from_me    INTEGER NOT NULL DEFAULT 0,
         emoji      TEXT NOT NULL,
         ts         INTEGER NOT NULL DEFAULT 0,
         PRIMARY KEY (message_pk, sender_jid)
     );",
];

/// Lleva la base a la última versión. La app y el servidor MCP pueden abrirla
/// a la vez: la transacción inmediata hace que solo uno aplique cada cambio.
fn migrate(conn: &mut Connection) -> Result<()> {
    let version = |c: &Connection| -> rusqlite::Result<usize> {
        c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).map(|v| v.max(0) as usize)
    };
    if version(conn)? >= MIGRATIONS.len() {
        return Ok(());
    }
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let from = version(&tx)?;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(from) {
        tx.execute_batch(sql).with_context(|| format!("migración {}", i + 1))?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
    }
    tx.commit()?;
    Ok(())
}

pub struct Store {
    conn: Connection,
    /// La app del dueño ve también los chats ocultos a la IA; el MCP nunca.
    pub see_blocked: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Chat {
    pub jid: String,
    pub name: String,
    pub is_group: bool,
    pub last_ts: i64,
    pub unread: i64,
    pub allowed: bool,
    pub n_messages: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Msg {
    pub pk: i64,
    pub chat_jid: String,
    pub chat_name: String,
    pub is_group: bool,
    pub sender: String,
    pub from_me: bool,
    pub ts: i64,
    pub kind: String,
    pub text: Option<String>,
    pub duration_s: Option<i64>,
    pub media_state: Option<String>,
    pub transcript: Option<String>,
    /// Su autor lo corrigió después de enviarlo; `text` es la versión vigente.
    pub edited: bool,
    /// Mensaje al que responde, si lo tenemos guardado.
    pub quoted_pk: Option<i64>,
    pub quoted_kind: Option<String>,
    pub quoted_text: Option<String>,
    pub reactions: Vec<Reaction>,
}

/// Reacción a un mensaje: el emoji y quién lo puso.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Reaction {
    pub emoji: String,
    pub who: String,
    pub from_me: bool,
}

/// Reacción que llega con el historial, junto a su mensaje.
#[derive(Debug, Clone, Default)]
pub struct NewReaction {
    pub sender_jid: String,
    pub from_me: bool,
    pub emoji: String,
    pub ts: i64,
}

/// Quién pide corregir o eliminar un mensaje. Solo su autor puede hacerlo
/// (o, para eliminar, un administrador del grupo).
#[derive(Debug, Clone, Copy)]
pub struct Author<'a> {
    pub from_me: bool,
    pub sender_jid: &'a str,
}

#[derive(Debug, Clone, Default)]
pub struct NewMessage {
    pub id: String,
    pub chat_jid: String,
    pub is_group: bool,
    pub sender_jid: Option<String>,
    pub sender_name: Option<String>,
    pub from_me: bool,
    pub ts: i64,
    pub kind: String,
    pub text: Option<String>,
    pub quoted_id: Option<String>,
    /// Llegó en vivo (cuenta para "no leídos"), no del historial.
    pub live: bool,
    pub source: &'static str,
    pub media: Option<NewMedia>,
    /// Reacciones que ya traía (historial). Se aplican aunque el mensaje ya existiera.
    pub reactions: Vec<NewReaction>,
}

#[derive(Debug, Clone, Default)]
pub struct NewMedia {
    pub mime: Option<String>,
    pub duration_s: Option<i64>,
    pub path: Option<String>,
    pub state: &'static str,
    pub direct_path: Option<String>,
    pub media_key: Option<Vec<u8>>,
    pub file_enc_sha256: Option<Vec<u8>>,
    pub file_sha256: Option<Vec<u8>>,
    pub file_length: Option<i64>,
}

/// Mensaje que la IA preparó y espera la decisión del usuario.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Draft {
    pub id: i64,
    pub chat_jid: String,
    pub chat_name: String,
    pub text: String,
    pub client: String,
    pub state: String,
    pub created_ts: i64,
    pub error: Option<String>,
}

/// Audio o imagen pendiente de bajar desde WhatsApp.
#[derive(Debug, Clone)]
pub struct DownloadJob {
    pub pk: i64,
    /// "audio" o "image".
    pub kind: String,
    pub chat_jid: String,
    pub msg_id: String,
    pub mime: Option<String>,
    pub direct_path: Option<String>,
    pub media_key: Option<Vec<u8>>,
    pub file_enc_sha256: Option<Vec<u8>>,
    pub file_sha256: Option<Vec<u8>>,
    pub file_length: Option<i64>,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Stats {
    pub chats: i64,
    pub messages: i64,
    pub audios: i64,
    pub transcribed: i64,
    pub to_download: i64,
    pub to_transcribe: i64,
    pub failed: i64,
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
}

// Nombre que se muestra de un chat, por orden de confianza: el de la agenda
// del usuario, el nombre propio del chat (grupos), el que la otra persona se
// puso y, si no hay ninguno, su número. WhatsApp a veces entrega como "nombre"
// un número enmascarado (+593•••••58): eso nunca gana a un nombre real.
const MSG_SELECT: &str = "
SELECT m.pk, m.chat_jid,
       COALESCE(NULLIF(cc.name, ''),
                CASE WHEN ch.name GLOB '+*' OR ch.name GLOB '[0-9]*' THEN NULL ELSE NULLIF(ch.name, '') END,
                NULLIF(cc.push_name, ''),
                CASE WHEN ch.jid LIKE '%@s.whatsapp.net' THEN ch.jid ELSE COALESCE(NULLIF(ch.name, ''), ch.jid) END),
       ch.is_group,
       COALESCE(NULLIF(c.name, ''), NULLIF(m.sender_name, ''), NULLIF(c.push_name, ''), m.sender_jid, ''),
       m.from_me, m.ts, m.kind, m.text, md.duration_s, md.state, t.text,
       m.edited_ts IS NOT NULL, q.pk, q.kind, COALESCE(NULLIF(q.text, ''), qt.text),
       (SELECT json_group_array(json_object(
                   'emoji', r.emoji, 'from_me', json(CASE WHEN r.from_me = 1 THEN 'true' ELSE 'false' END),
                   'who', CASE WHEN r.from_me = 1 THEN 'Tú'
                               ELSE COALESCE(NULLIF(rc.name, ''), NULLIF(rc.push_name, ''), r.sender_jid) END))
        FROM reactions r LEFT JOIN contacts rc ON rc.jid = r.sender_jid
        WHERE r.message_pk = m.pk)
FROM messages m
JOIN chats ch ON ch.jid = m.chat_jid
LEFT JOIN contacts cc ON cc.jid = ch.jid
LEFT JOIN contacts c ON c.jid = m.sender_jid
LEFT JOIN media md ON md.message_pk = m.pk
LEFT JOIN transcripts t ON t.message_pk = m.pk
LEFT JOIN messages q ON m.quoted_id IS NOT NULL AND q.chat_jid = m.chat_jid AND q.id = m.quoted_id
LEFT JOIN transcripts qt ON qt.message_pk = q.pk
WHERE ch.allowed = 1";

const CHAT_SELECT: &str = "
SELECT ch.jid,
       COALESCE(NULLIF(cc.name, ''),
                CASE WHEN ch.name GLOB '+*' OR ch.name GLOB '[0-9]*' THEN NULL ELSE NULLIF(ch.name, '') END,
                NULLIF(cc.push_name, ''),
                CASE WHEN ch.jid LIKE '%@s.whatsapp.net' THEN ch.jid ELSE COALESCE(NULLIF(ch.name, ''), ch.jid) END) AS shown,
       ch.is_group, ch.last_ts, ch.unread, ch.allowed,
       (SELECT COUNT(*) FROM messages m WHERE m.chat_jid = ch.jid)
FROM chats ch
LEFT JOIN contacts cc ON cc.jid = ch.jid";

/// Sin nombre conocido, un número se lee mejor que un identificador interno.
fn pretty(name: String) -> String {
    match name.split_once('@') {
        Some((user, "s.whatsapp.net")) if !user.is_empty() && user.chars().all(|c| c.is_ascii_digit()) => {
            format!("+{user}")
        }
        _ => name,
    }
}

fn reactions_from_json(json: Option<String>) -> Vec<Reaction> {
    let mut list: Vec<Reaction> = json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
    for r in &mut list {
        r.who = pretty(std::mem::take(&mut r.who));
    }
    list
}

fn row_to_msg(r: &rusqlite::Row<'_>) -> rusqlite::Result<Msg> {
    Ok(Msg {
        pk: r.get(0)?,
        chat_jid: r.get(1)?,
        chat_name: pretty(r.get(2)?),
        is_group: r.get::<_, i64>(3)? != 0,
        sender: pretty(r.get(4)?),
        from_me: r.get::<_, i64>(5)? != 0,
        ts: r.get(6)?,
        kind: r.get(7)?,
        text: r.get(8)?,
        duration_s: r.get(9)?,
        media_state: r.get(10)?,
        transcript: r.get(11)?,
        edited: r.get::<_, i64>(12)? != 0,
        quoted_pk: r.get(13)?,
        quoted_kind: r.get(14)?,
        quoted_text: r.get(15)?,
        reactions: reactions_from_json(r.get::<_, Option<String>>(16)?),
    })
}

fn row_to_chat(r: &rusqlite::Row<'_>) -> rusqlite::Result<Chat> {
    Ok(Chat {
        jid: r.get(0)?,
        name: pretty(r.get(1)?),
        is_group: r.get::<_, i64>(2)? != 0,
        last_ts: r.get(3)?,
        unread: r.get(4)?,
        allowed: r.get::<_, i64>(5)? != 0,
        n_messages: r.get(6)?,
    })
}

/// Una palabra de la búsqueda, ya como expresión FTS5 segura.
struct Term {
    fts: String,
    /// Demasiado corta («de», «a») para buscarla suelta.
    weak: bool,
}

/// Quita el plural a una palabra: «papeles» → «papel», «casas» → «casa».
/// Es solo para ampliar la búsqueda; la palabra original siempre se busca.
fn singular(word: &str) -> String {
    let c: Vec<char> = word.chars().collect();
    let n = c.len();
    if n < 5 || !matches!(c[n - 1], 's' | 'S') {
        return word.to_string();
    }
    let vowel = |ch: char| "aeiouáéíóúAEIOUÁÉÍÓÚ".contains(ch);
    let cut = if n >= 7 && matches!(c[n - 2], 'e' | 'E') && !vowel(c[n - 3]) { 2 } else { 1 };
    c[..n - cut].iter().collect()
}

/// Convierte texto libre en palabras de búsqueda. Cada una encuentra también
/// su singular y su plural; las largas, además, cualquier palabra que empiece
/// igual («consultorio» encuentra «consultorios»). Las cortas se buscan tal
/// cual, para que «sol» no traiga «solo» ni «solicitud».
fn terms(q: &str) -> Vec<Term> {
    q.split_whitespace()
        .filter_map(|raw| {
            let word = raw.trim_matches(|c: char| !c.is_alphanumeric()).replace('"', "");
            if word.is_empty() {
                return None;
            }
            let weak = word.chars().count() < 3;
            if weak || !word.chars().all(char::is_alphabetic) {
                return Some(Term { fts: format!("\"{word}\""), weak });
            }
            let stem = singular(&word);
            let fts = if stem.chars().count() >= 6 {
                format!("\"{stem}\"*")
            } else {
                let mut forms = vec![word.clone(), stem.clone(), format!("{stem}s"), format!("{stem}es")];
                forms.dedup();
                let forms: Vec<String> = forms.iter().map(|f| format!("\"{f}\"")).collect();
                format!("({})", forms.join(" OR "))
            };
            Some(Term { fts, weak })
        })
        .collect()
}

fn like(q: &str) -> String {
    format!("%{}%", q.replace('%', "").replace('_', " ").trim())
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let mut conn = Connection::open(path).with_context(|| format!("abriendo {}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA).context("creando el esquema")?;
        migrate(&mut conn).context("actualizando el esquema")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(Self { conn, see_blocked: false })
    }

    // ── Identidades ───────────────────────────────────────────────────────

    /// JID canónico: WhatsApp usa a veces un identificador oculto (`@lid`) y a
    /// veces el número; guardamos todo bajo el número cuando lo conocemos.
    pub fn canon(&self, jid: &str) -> String {
        self.conn
            .query_row("SELECT jid FROM jid_alias WHERE alias = ?1", [jid], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
            .unwrap_or_else(|| jid.to_string())
    }

    /// Aprende que `alias` y `jid` son la misma persona y fusiona lo guardado.
    pub fn learn_alias(&mut self, alias: &str, jid: &str) -> Result<()> {
        if alias == jid || alias.is_empty() || jid.is_empty() {
            return Ok(());
        }
        let known: Option<String> = self
            .conn
            .query_row("SELECT jid FROM jid_alias WHERE alias = ?1", [alias], |r| r.get(0))
            .optional()?;
        if known.as_deref() == Some(jid) {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO jid_alias (alias, jid) VALUES (?1, ?2)
             ON CONFLICT (alias) DO UPDATE SET jid = excluded.jid",
            [alias, jid],
        )?;
        // Chat: crea el destino con los datos del alias y mueve los mensajes.
        tx.execute(
            "INSERT INTO chats (jid, name, is_group, last_ts, unread, allowed, source)
             SELECT ?2, name, is_group, last_ts, unread, allowed, source FROM chats WHERE jid = ?1
             ON CONFLICT (jid) DO UPDATE SET
                 name = COALESCE(NULLIF(chats.name, ''), excluded.name),
                 last_ts = MAX(chats.last_ts, excluded.last_ts),
                 unread = MAX(chats.unread, excluded.unread),
                 allowed = MIN(chats.allowed, excluded.allowed)",
            [alias, jid],
        )?;
        tx.execute("UPDATE OR IGNORE messages SET chat_jid = ?2 WHERE chat_jid = ?1", [alias, jid])?;
        // Lo que no se pudo mover ya existía en el destino: es un duplicado.
        for table in ["media", "transcripts", "reactions"] {
            tx.execute(
                &format!(
                    "DELETE FROM {table} WHERE message_pk IN (SELECT pk FROM messages WHERE chat_jid = ?1)"
                ),
                [alias],
            )?;
        }
        tx.execute(
            "DELETE FROM messages_fts WHERE rowid IN (SELECT pk FROM messages WHERE chat_jid = ?1)",
            [alias],
        )?;
        tx.execute("DELETE FROM messages WHERE chat_jid = ?1", [alias])?;
        tx.execute("DELETE FROM chats WHERE jid = ?1", [alias])?;
        tx.execute("UPDATE messages SET sender_jid = ?2 WHERE sender_jid = ?1", [alias, jid])?;
        tx.execute("UPDATE OR REPLACE reactions SET sender_jid = ?2 WHERE sender_jid = ?1", [alias, jid])?;
        tx.execute(
            "INSERT INTO contacts (jid, name, push_name)
             SELECT ?2, name, push_name FROM contacts WHERE jid = ?1
             ON CONFLICT (jid) DO UPDATE SET
                 name = COALESCE(NULLIF(contacts.name, ''), excluded.name),
                 push_name = COALESCE(NULLIF(contacts.push_name, ''), excluded.push_name)",
            [alias, jid],
        )?;
        tx.execute("DELETE FROM contacts WHERE jid = ?1", [alias])?;
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_chat(
        &self,
        jid: &str,
        name: Option<&str>,
        is_group: bool,
        unread: Option<i64>,
        source: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO chats (jid, name, is_group, unread, source) VALUES (?1, ?2, ?3, COALESCE(?4, 0), ?5)
             ON CONFLICT (jid) DO UPDATE SET
                 name = COALESCE(NULLIF(excluded.name, ''), chats.name),
                 is_group = MAX(chats.is_group, excluded.is_group),
                 unread = COALESCE(?4, chats.unread)",
            params![jid, name, is_group as i64, unread, source],
        )?;
        Ok(())
    }

    pub fn set_unread(&self, jid: &str, unread: i64) -> Result<()> {
        self.conn
            .execute("UPDATE chats SET unread = ?2 WHERE jid = ?1", params![jid, unread])?;
        Ok(())
    }

    pub fn upsert_contact(&self, jid: &str, name: Option<&str>, push_name: Option<&str>) -> Result<()> {
        self.conn.execute(
            "INSERT INTO contacts (jid, name, push_name) VALUES (?1, ?2, ?3)
             ON CONFLICT (jid) DO UPDATE SET
                 name = COALESCE(NULLIF(excluded.name, ''), contacts.name),
                 push_name = COALESCE(NULLIF(excluded.push_name, ''), contacts.push_name)",
            params![jid, name, push_name],
        )?;
        Ok(())
    }

    // ── Escritura de mensajes ─────────────────────────────────────────────

    fn insert_one(conn: &Connection, m: &NewMessage) -> Result<Option<i64>> {
        conn.execute(
            "INSERT INTO chats (jid, is_group, last_ts, source) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (jid) DO UPDATE SET
                 last_ts = MAX(chats.last_ts, excluded.last_ts),
                 is_group = MAX(chats.is_group, excluded.is_group)",
            params![m.chat_jid, m.is_group as i64, m.ts, m.source],
        )?;
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO messages
                 (id, chat_jid, sender_jid, sender_name, from_me, ts, kind, text, quoted_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                m.id,
                m.chat_jid,
                m.sender_jid,
                m.sender_name,
                m.from_me as i64,
                m.ts,
                m.kind,
                m.text,
                m.quoted_id
            ],
        )?;
        if inserted == 0 {
            Self::put_reactions(conn, m)?;
            return Ok(None);
        }
        let pk = conn.last_insert_rowid();
        if let Some(text) = m.text.as_deref().filter(|t| !t.trim().is_empty()) {
            conn.execute("INSERT INTO messages_fts (rowid, body) VALUES (?1, ?2)", params![pk, text])?;
        }
        if let Some(md) = &m.media {
            conn.execute(
                "INSERT OR REPLACE INTO media
                     (message_pk, mime, duration_s, path, state, direct_path, media_key,
                      file_enc_sha256, file_sha256, file_length)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    pk,
                    md.mime,
                    md.duration_s,
                    md.path,
                    md.state,
                    md.direct_path,
                    md.media_key,
                    md.file_enc_sha256,
                    md.file_sha256,
                    md.file_length
                ],
            )?;
        }
        if m.live {
            if m.from_me {
                // Si respondiste, ya lo viste.
                conn.execute("UPDATE chats SET unread = 0 WHERE jid = ?1", [&m.chat_jid])?;
            } else {
                conn.execute("UPDATE chats SET unread = unread + 1 WHERE jid = ?1", [&m.chat_jid])?;
            }
        }
        Self::put_reactions(conn, m)?;
        Ok(Some(pk))
    }

    fn put_reactions(conn: &Connection, m: &NewMessage) -> Result<()> {
        for r in &m.reactions {
            Self::react(conn, &m.chat_jid, &m.id, &r.sender_jid, r.from_me, &r.emoji, r.ts)?;
        }
        Ok(())
    }

    // ── Cambios sobre mensajes ya guardados ───────────────────────────────

    /// Clave interna de un mensaje si existe y `by` es su autor. En un chat
    /// de dos, quien no eres tú es la otra persona, se identifique como sea.
    fn owned_pk(conn: &Connection, chat_jid: &str, id: &str, by: Author<'_>) -> Result<Option<i64>> {
        Ok(conn
            .query_row(
                "SELECT pk FROM messages
                 WHERE chat_jid = ?1 AND id = ?2 AND from_me = ?3
                   AND (?3 = 1 OR chat_jid NOT LIKE '%@g.us' OR sender_jid IS NULL OR sender_jid = ?4)",
                params![chat_jid, id, by.from_me as i64, by.sender_jid],
                |r| r.get(0),
            )
            .optional()?)
    }

    fn pk_of(conn: &Connection, chat_jid: &str, id: &str) -> Result<Option<i64>> {
        Ok(conn
            .query_row("SELECT pk FROM messages WHERE chat_jid = ?1 AND id = ?2", [chat_jid, id], |r| r.get(0))
            .optional()?)
    }

    /// Rehace la entrada de búsqueda de un mensaje: su texto y su transcripción.
    fn reindex(conn: &Connection, pk: i64) -> Result<()> {
        conn.execute("DELETE FROM messages_fts WHERE rowid = ?1", [pk])?;
        conn.execute(
            "INSERT INTO messages_fts (rowid, body)
             SELECT m.pk, TRIM(COALESCE(m.text, '') || ' ' || COALESCE(t.text, ''))
             FROM messages m LEFT JOIN transcripts t ON t.message_pk = m.pk
             WHERE m.pk = ?1 AND TRIM(COALESCE(m.text, '') || ' ' || COALESCE(t.text, '')) <> ''",
            [pk],
        )?;
        Ok(())
    }

    /// El autor corrigió su mensaje: guardamos solo la versión vigente.
    /// Devuelve si había algo que corregir.
    pub fn apply_edit(&mut self, chat_jid: &str, id: &str, by: Author<'_>, text: Option<&str>, ts: i64) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let Some(pk) = Self::owned_pk(&tx, chat_jid, id, by)? else {
            return Ok(false);
        };
        let n = tx.execute(
            "UPDATE messages SET text = ?2, edited_ts = ?3 WHERE pk = ?1 AND kind <> 'deleted'",
            params![pk, text, ts],
        )?;
        if n > 0 {
            Self::reindex(&tx, pk)?;
        }
        tx.commit()?;
        Ok(n > 0)
    }

    /// Vacía un mensaje eliminado: no queda texto, transcripción, audio,
    /// reacciones ni rastro en la búsqueda. Solo la marca de que existió.
    fn erase(conn: &Connection, pk: i64) -> Result<()> {
        let path: Option<String> = conn
            .query_row("SELECT path FROM media WHERE message_pk = ?1", [pk], |r| r.get(0))
            .optional()?
            .flatten();
        conn.execute(
            "UPDATE messages SET kind = 'deleted', text = NULL, quoted_id = NULL, edited_ts = NULL WHERE pk = ?1",
            [pk],
        )?;
        for table in ["media", "transcripts", "reactions"] {
            conn.execute(&format!("DELETE FROM {table} WHERE message_pk = ?1"), [pk])?;
        }
        conn.execute("DELETE FROM messages_fts WHERE rowid = ?1", [pk])?;
        if let Some(path) = path {
            let _ = std::fs::remove_file(path);
        }
        Ok(())
    }

    /// «Eliminar para todos», pedido por su autor o por un administrador del
    /// grupo (`admin`). Devuelve si había algo que eliminar.
    pub fn apply_revoke(&mut self, chat_jid: &str, id: &str, by: Author<'_>, admin: bool) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let pk = if admin && chat_jid.ends_with("@g.us") {
            Self::pk_of(&tx, chat_jid, id)?
        } else {
            Self::owned_pk(&tx, chat_jid, id, by)?
        };
        let Some(pk) = pk else { return Ok(false) };
        Self::erase(&tx, pk)?;
        tx.commit()?;
        Ok(true)
    }

    /// El historial del propio teléfono dice que este mensaje fue eliminado.
    pub fn mark_deleted(&mut self, chat_jid: &str, id: &str) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let Some(pk) = Self::pk_of(&tx, chat_jid, id)? else { return Ok(false) };
        Self::erase(&tx, pk)?;
        tx.commit()?;
        Ok(true)
    }

    /// «Eliminar para mí» desde el teléfono: el mensaje desaparece por completo.
    pub fn forget_message(&mut self, chat_jid: &str, id: &str) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let Some(pk) = Self::pk_of(&tx, chat_jid, id)? else { return Ok(false) };
        Self::erase(&tx, pk)?;
        tx.execute("DELETE FROM messages WHERE pk = ?1", [pk])?;
        tx.commit()?;
        Ok(true)
    }

    fn react(conn: &Connection, chat_jid: &str, id: &str, sender_jid: &str, from_me: bool, emoji: &str, ts: i64) -> Result<bool> {
        let Some(pk) = Self::pk_of(conn, chat_jid, id)? else { return Ok(false) };
        // Un emoji puede ocupar varios caracteres, pero no es un texto libre.
        let emoji: String = emoji.trim().chars().take(16).collect();
        if emoji.is_empty() {
            conn.execute("DELETE FROM reactions WHERE message_pk = ?1 AND sender_jid = ?2", params![pk, sender_jid])?;
        } else {
            conn.execute(
                "INSERT INTO reactions (message_pk, sender_jid, from_me, emoji, ts) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (message_pk, sender_jid) DO UPDATE SET
                     emoji = excluded.emoji, from_me = excluded.from_me, ts = excluded.ts
                 WHERE excluded.ts >= reactions.ts",
                params![pk, sender_jid, from_me as i64, emoji, ts],
            )?;
        }
        Ok(true)
    }

    /// Pone, cambia o quita (emoji vacío) la reacción de una persona a un
    /// mensaje. Devuelve si el mensaje existe.
    pub fn set_reaction(&self, chat_jid: &str, id: &str, sender_jid: &str, from_me: bool, emoji: &str, ts: i64) -> Result<bool> {
        Self::react(&self.conn, chat_jid, id, sender_jid, from_me, emoji, ts)
    }

    /// Devuelve la clave interna si el mensaje era nuevo.
    pub fn insert_message(&mut self, m: &NewMessage) -> Result<Option<i64>> {
        let tx = self.conn.transaction()?;
        let pk = Self::insert_one(&tx, m)?;
        tx.commit()?;
        Ok(pk)
    }

    /// Inserta en bloque (historial, importaciones). Devuelve cuántos eran nuevos.
    pub fn insert_many(&mut self, items: &[NewMessage]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut new = 0;
        for m in items {
            if Self::insert_one(&tx, m)?.is_some() {
                new += 1;
            }
        }
        tx.commit()?;
        Ok(new)
    }

    // ── Lectura ───────────────────────────────────────────────────────────

    fn msgs(&self, extra: &str, args: Vec<Value>) -> Result<Vec<Msg>> {
        let base = if self.see_blocked { MSG_SELECT.replace("WHERE ch.allowed = 1", "WHERE 1 = 1") } else { MSG_SELECT.to_string() };
        let sql = format!("{base} {extra}");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(args), row_to_msg)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn list_chats(&self, query: Option<&str>, unread_only: bool, include_blocked: bool, limit: i64) -> Result<Vec<Chat>> {
        let mut sql = format!("{CHAT_SELECT} WHERE 1 = 1");
        let mut args: Vec<Value> = Vec::new();
        if !include_blocked {
            sql.push_str(" AND ch.allowed = 1");
        }
        if unread_only {
            sql.push_str(" AND ch.unread > 0");
        }
        if let Some(q) = query.filter(|q| !q.trim().is_empty()) {
            sql.push_str(" AND (shown LIKE ? OR ch.jid LIKE ?)");
            args.push(like(q).into());
            args.push(like(q).into());
        }
        sql.push_str(" ORDER BY ch.last_ts DESC LIMIT ?");
        args.push(limit.into());
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(args), row_to_chat)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Busca un chat por JID exacto, nombre exacto o fragmento del nombre.
    pub fn find_chats(&self, q: &str, include_blocked: bool) -> Result<Vec<Chat>> {
        let q = q.trim();
        let all = self.list_chats(Some(q), false, include_blocked, 50)?;
        let exact: Vec<Chat> = all
            .iter()
            .filter(|c| c.jid == q || c.name.to_lowercase() == q.to_lowercase())
            .cloned()
            .collect();
        Ok(if exact.is_empty() { all } else { exact })
    }

    /// Los `limit` mensajes más recientes del rango, en orden cronológico.
    pub fn read_chat(
        &self,
        jid: &str,
        since: Option<i64>,
        until: Option<i64>,
        before_pk: Option<i64>,
        limit: i64,
    ) -> Result<Vec<Msg>> {
        let mut extra = String::from(" AND m.chat_jid = ?");
        let mut args: Vec<Value> = vec![jid.to_string().into()];
        if let Some(s) = since {
            extra.push_str(" AND m.ts >= ?");
            args.push(s.into());
        }
        if let Some(u) = until {
            extra.push_str(" AND m.ts <= ?");
            args.push(u.into());
        }
        if let Some(pk) = before_pk {
            extra.push_str(
                " AND (m.ts, m.pk) < (SELECT ts, pk FROM messages WHERE pk = ?)",
            );
            args.push(pk.into());
        }
        extra.push_str(" ORDER BY m.ts DESC, m.pk DESC LIMIT ?");
        args.push(limit.into());
        let mut v = self.msgs(&extra, args)?;
        v.reverse();
        Ok(v)
    }

    /// Mensajes que contienen todas las palabras, los más recientes primero.
    /// No distingue mayúsculas, tildes ni plurales.
    pub fn search(
        &self,
        query: &str,
        chat_jid: Option<&str>,
        sender: Option<&str>,
        since: Option<i64>,
        until: Option<i64>,
        limit: i64,
    ) -> Result<Vec<Msg>> {
        let all: Vec<String> = terms(query).into_iter().map(|t| t.fts).collect();
        self.search_all(&all.join(" AND "), chat_jid, sender, since, until, limit)
    }

    /// Como `search`, pero si ningún mensaje tiene todas las palabras devuelve
    /// los que tienen algunas, los más parecidos primero. El segundo valor
    /// dice si el resultado es de ese segundo tipo.
    pub fn search_tolerant(
        &self,
        query: &str,
        chat_jid: Option<&str>,
        sender: Option<&str>,
        since: Option<i64>,
        until: Option<i64>,
        limit: i64,
    ) -> Result<(Vec<Msg>, bool)> {
        let exact = self.search(query, chat_jid, sender, since, until, limit)?;
        let strong: Vec<String> = terms(query).into_iter().filter(|t| !t.weak).map(|t| t.fts).collect();
        if !exact.is_empty() || strong.len() < 2 {
            return Ok((exact, false));
        }
        let some = self.search_some(&strong.join(" OR "), chat_jid, sender, since, until, limit)?;
        Ok((some, true))
    }

    /// Mensajes con alguna de las palabras, ordenados por FTS5: pesan más las
    /// palabras poco comunes y cuántas de ellas aparecen.
    fn search_some(
        &self,
        fts: &str,
        chat_jid: Option<&str>,
        sender: Option<&str>,
        since: Option<i64>,
        until: Option<i64>,
        limit: i64,
    ) -> Result<Vec<Msg>> {
        let mut stmt = self.conn.prepare(
            "SELECT messages_fts.rowid
             FROM messages_fts
             JOIN messages m ON m.pk = messages_fts.rowid
             JOIN chats ch ON ch.jid = m.chat_jid
             WHERE messages_fts MATCH ?1
               AND (?2 IS NULL OR m.chat_jid = ?2)
               AND (?3 IS NULL OR m.ts >= ?3)
               AND (?4 IS NULL OR m.ts <= ?4)
               AND (ch.allowed = 1 OR ?5)
             ORDER BY messages_fts.rank LIMIT 300",
        )?;
        let best: Vec<i64> = stmt
            .query_map(params![fts, chat_jid, since, until, self.see_blocked], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if best.is_empty() {
            return Ok(Vec::new());
        }
        let mut extra = format!(" AND m.pk IN ({})", vec!["?"; best.len()].join(", "));
        let mut args: Vec<Value> = best.iter().map(|pk| (*pk).into()).collect();
        if let Some(s) = sender.filter(|s| !s.trim().is_empty()) {
            extra.push_str(
                " AND COALESCE(NULLIF(c.name, ''), NULLIF(m.sender_name, ''), NULLIF(c.push_name, ''), m.sender_jid, '') LIKE ?",
            );
            args.push(like(s).into());
        }
        let mut found = self.msgs(&extra, args)?;
        found.sort_by_key(|m| best.iter().position(|pk| *pk == m.pk));
        found.truncate(limit.max(0) as usize);
        Ok(found)
    }

    fn search_all(
        &self,
        fts: &str,
        chat_jid: Option<&str>,
        sender: Option<&str>,
        since: Option<i64>,
        until: Option<i64>,
        limit: i64,
    ) -> Result<Vec<Msg>> {
        if fts.is_empty() {
            return Ok(Vec::new());
        }
        let mut extra = String::from(
            " AND m.pk IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?)",
        );
        let mut args: Vec<Value> = vec![fts.to_string().into()];
        if let Some(j) = chat_jid {
            extra.push_str(" AND m.chat_jid = ?");
            args.push(j.to_string().into());
        }
        if let Some(s) = sender.filter(|s| !s.trim().is_empty()) {
            extra.push_str(
                " AND COALESCE(NULLIF(c.name, ''), NULLIF(m.sender_name, ''), NULLIF(c.push_name, ''), m.sender_jid, '') LIKE ?",
            );
            args.push(like(s).into());
        }
        if let Some(s) = since {
            extra.push_str(" AND m.ts >= ?");
            args.push(s.into());
        }
        if let Some(u) = until {
            extra.push_str(" AND m.ts <= ?");
            args.push(u.into());
        }
        extra.push_str(" ORDER BY m.ts DESC, m.pk DESC LIMIT ?");
        args.push(limit.into());
        self.msgs(&extra, args)
    }

    /// El último mensaje de un chat, para la vista previa de la lista.
    pub fn last_msg(&self, jid: &str) -> Option<Msg> {
        self.read_chat(jid, None, None, None, 1).ok().and_then(|mut v| v.pop())
    }

    pub fn get_msg(&self, pk: i64) -> Result<Option<Msg>> {
        Ok(self.msgs(" AND m.pk = ?", vec![pk.into()])?.into_iter().next())
    }

    /// El mensaje y sus vecinos en el mismo chat.
    pub fn context(&self, pk: i64, before: i64, after: i64) -> Result<Vec<Msg>> {
        let Some(center) = self.get_msg(pk)? else {
            return Ok(Vec::new());
        };
        let mut prev = self.msgs(
            " AND m.chat_jid = ? AND (m.ts, m.pk) < (?, ?) ORDER BY m.ts DESC, m.pk DESC LIMIT ?",
            vec![center.chat_jid.clone().into(), center.ts.into(), pk.into(), before.into()],
        )?;
        prev.reverse();
        let next = self.msgs(
            " AND m.chat_jid = ? AND (m.ts, m.pk) > (?, ?) ORDER BY m.ts ASC, m.pk ASC LIMIT ?",
            vec![center.chat_jid.clone().into(), center.ts.into(), pk.into(), after.into()],
        )?;
        prev.push(center);
        prev.extend(next);
        Ok(prev)
    }

    /// Todo lo llegado desde `since`, en orden cronológico (tope `limit`).
    pub fn since(&self, since: i64, only_incoming: bool, limit: i64) -> Result<Vec<Msg>> {
        let mut extra = String::from(" AND m.ts >= ?");
        if only_incoming {
            extra.push_str(" AND m.from_me = 0");
        }
        extra.push_str(" ORDER BY m.ts DESC, m.pk DESC LIMIT ?");
        let mut v = self.msgs(&extra, vec![since.into(), limit.into()])?;
        v.reverse();
        Ok(v)
    }

    pub fn set_allowed(&self, jid: &str, allowed: bool) -> Result<()> {
        self.conn
            .execute("UPDATE chats SET allowed = ?2 WHERE jid = ?1", params![jid, allowed as i64])?;
        Ok(())
    }

    // ── Audios ────────────────────────────────────────────────────────────

    pub fn next_download(&self, max_attempts: i64) -> Result<Option<DownloadJob>> {
        Ok(self
            .conn
            .query_row(
                "SELECT md.message_pk, m.chat_jid, m.id, md.mime, md.direct_path, md.media_key,
                        md.file_enc_sha256, md.file_sha256, md.file_length, m.kind
                 FROM media md JOIN messages m ON m.pk = md.message_pk
                 WHERE md.state = 'pending' AND md.attempts < ?1
                 ORDER BY md.priority DESC, m.ts DESC LIMIT 1",
                [max_attempts],
                |r| {
                    Ok(DownloadJob {
                        pk: r.get(0)?,
                        chat_jid: r.get(1)?,
                        msg_id: r.get(2)?,
                        mime: r.get(3)?,
                        direct_path: r.get(4)?,
                        media_key: r.get(5)?,
                        file_enc_sha256: r.get(6)?,
                        file_sha256: r.get(7)?,
                        file_length: r.get(8)?,
                        kind: r.get(9)?,
                    })
                },
            )
            .optional()?)
    }

    /// Devuelve `false` si el mensaje fue eliminado mientras se descargaba:
    /// quien llama debe borrar el archivo.
    pub fn media_downloaded(&self, pk: i64, path: &str) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE media SET state = 'downloaded', path = ?2, error = NULL WHERE message_pk = ?1",
            params![pk, path],
        )?;
        Ok(n > 0)
    }

    /// Anota un fallo; tras `max_attempts` queda como `failed`.
    pub fn media_failed(&self, pk: i64, error: &str, max_attempts: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET attempts = attempts + 1, error = ?2,
                    state = CASE WHEN attempts + 1 >= ?3 THEN 'failed' ELSE state END
             WHERE message_pk = ?1",
            params![pk, error, max_attempts],
        )?;
        Ok(())
    }

    pub fn next_to_transcribe(&self) -> Result<Option<(i64, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT md.message_pk, md.path
                 FROM media md JOIN messages m ON m.pk = md.message_pk
                 WHERE md.state = 'downloaded' AND md.path IS NOT NULL AND md.attempts < 3
                       AND m.kind = 'audio'
                 ORDER BY md.priority DESC, m.ts DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// (estado, ruta) del audio o la imagen de un mensaje.
    pub fn media_info(&self, pk: i64) -> Result<Option<(String, Option<String>)>> {
        Ok(self
            .conn
            .query_row("SELECT state, path FROM media WHERE message_pk = ?1", [pk], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?)
    }

    pub fn media_mime(&self, pk: i64) -> Option<String> {
        self.conn
            .query_row("SELECT mime FROM media WHERE message_pk = ?1", [pk], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
            .flatten()
    }

    // ── Envíos con aprobación ─────────────────────────────────────────────

    pub fn flag(&self, key: &str) -> bool {
        self.meta_get(key).as_deref() == Some("1")
    }

    /// Cómo se aprueban los envíos: "direct" (sin aviso de Colibrí), "quick"
    /// (aviso del sistema, por defecto) o "window" (en la ventana).
    pub fn send_mode(&self) -> &'static str {
        match self.meta_get("send_mode").as_deref() {
            Some("direct") => "direct",
            Some("window") => "window",
            Some("quick") => "quick",
            // Instalaciones anteriores: el interruptor antiguo.
            _ if self.meta_get("approve_in_chat").as_deref() == Some("0") => "window",
            _ => "quick",
        }
    }

    pub fn set_send_mode(&self, mode: &str) -> Result<()> {
        let mode = match mode {
            "direct" | "quick" | "window" => mode,
            _ => anyhow::bail!("modos disponibles: direct, quick, window"),
        };
        self.meta_set("send_mode", mode)
    }

    /// Freno del envío directo: como mucho 10 mensajes en 10 minutos y 40 en
    /// una hora. Pasado el tope, los envíos vuelven a pedir aprobación.
    pub fn direct_send_allowed(&self) -> bool {
        let sent = |secs: i64| -> i64 {
            self.conn
                .query_row(
                    "SELECT COUNT(*) FROM outbox
                     WHERE state IN ('approved', 'sending', 'sent') AND created_ts > strftime('%s', 'now') - ?1",
                    [secs],
                    |r| r.get(0),
                )
                .unwrap_or(i64::MAX)
        };
        sent(600) < 10 && sent(3600) < 40
    }

    /// Como `flag`, pero con el valor que rige si el usuario nunca lo tocó.
    pub fn flag_or(&self, key: &str, default: bool) -> bool {
        match self.meta_get(key).as_deref() {
            Some("1") => true,
            Some("0") => false,
            _ => default,
        }
    }

    pub fn set_flag(&self, key: &str, on: bool) -> Result<()> {
        self.meta_set(key, if on { "1" } else { "0" })
    }

    pub fn outbox_add(&self, chat_jid: &str, text: &str, client: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO outbox (chat_jid, text, client, created_ts) VALUES (?1, ?2, ?3, strftime('%s', 'now'))",
            params![chat_jid, text, client],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Registra un mensaje ya decidido en el chat de la IA: aprobado (se
    /// enviará) o descartado (queda solo como constancia).
    pub fn outbox_add_decided(&self, chat_jid: &str, text: &str, client: &str, approved: bool) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO outbox (chat_jid, text, client, state, created_ts, decided_ts)
             VALUES (?1, ?2, ?3, ?4, strftime('%s', 'now'), strftime('%s', 'now'))",
            params![chat_jid, text, client, if approved { "approved" } else { "rejected" }],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// (estado, error) de un mensaje de la bandeja.
    pub fn outbox_state(&self, id: i64) -> Option<(String, Option<String>)> {
        self.conn
            .query_row("SELECT state, error FROM outbox WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .ok()
            .flatten()
    }

    pub fn outbox_list(&self, only_drafts: bool, limit: i64) -> Result<Vec<Draft>> {
        let filter = if only_drafts { "WHERE o.state = 'draft'" } else { "" };
        let sql = format!(
            "SELECT o.id, o.chat_jid,
                    COALESCE(NULLIF(cc.name, ''),
                CASE WHEN ch.name GLOB '+*' OR ch.name GLOB '[0-9]*' THEN NULL ELSE NULLIF(ch.name, '') END,
                NULLIF(cc.push_name, ''),
                CASE WHEN o.chat_jid LIKE '%@s.whatsapp.net' THEN o.chat_jid ELSE COALESCE(NULLIF(ch.name, ''), o.chat_jid) END),
                    o.text, COALESCE(o.client, ''), o.state, o.created_ts, o.error
             FROM outbox o
             LEFT JOIN chats ch ON ch.jid = o.chat_jid
             LEFT JOIN contacts cc ON cc.jid = o.chat_jid
             {filter} ORDER BY o.id DESC LIMIT ?1"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([limit], |r| {
            Ok(Draft {
                id: r.get(0)?,
                chat_jid: r.get(1)?,
                chat_name: pretty(r.get(2)?),
                text: r.get(3)?,
                client: r.get(4)?,
                state: r.get(5)?,
                created_ts: r.get(6)?,
                error: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn outbox_pending(&self) -> i64 {
        self.conn
            .query_row("SELECT COUNT(*) FROM outbox WHERE state = 'draft'", [], |r| r.get(0))
            .unwrap_or(0)
    }

    /// Borradores creados en los últimos `secs` segundos (para poner un tope).
    pub fn outbox_recent(&self, secs: i64) -> i64 {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM outbox WHERE created_ts > strftime('%s', 'now') - ?1",
                [secs],
                |r| r.get(0),
            )
            .unwrap_or(0)
    }

    /// El usuario aprueba o descarta un borrador. Devuelve si había algo que decidir.
    pub fn outbox_decide(&self, id: i64, approve: bool) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE outbox SET state = ?2, decided_ts = strftime('%s', 'now') WHERE id = ?1 AND state = 'draft'",
            params![id, if approve { "approved" } else { "rejected" }],
        )?;
        Ok(n > 0)
    }

    /// Toma el siguiente mensaje aprobado y lo marca como "enviando".
    pub fn outbox_take_approved(&self) -> Result<Option<(i64, String, String)>> {
        let next: Option<(i64, String, String)> = self
            .conn
            .query_row(
                "SELECT id, chat_jid, text FROM outbox WHERE state = 'approved' ORDER BY id LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((id, _, _)) = &next {
            self.conn.execute("UPDATE outbox SET state = 'sending' WHERE id = ?1", [id])?;
        }
        Ok(next)
    }

    pub fn outbox_finish(&self, id: i64, result: std::result::Result<&str, &str>) -> Result<()> {
        match result {
            Ok(message_id) => self.conn.execute(
                "UPDATE outbox SET state = 'sent', message_id = ?2, error = NULL WHERE id = ?1",
                params![id, message_id],
            )?,
            Err(error) => self.conn.execute(
                "UPDATE outbox SET state = 'failed', error = ?2 WHERE id = ?1",
                params![id, error],
            )?,
        };
        Ok(())
    }

    /// Lo que quedó "enviando" al cerrarse la app no se reintenta solo: podría
    /// haber salido ya, y un duplicado es peor que un aviso.
    pub fn outbox_recover(&self) -> Result<()> {
        self.conn.execute(
            "UPDATE outbox SET state = 'failed', error = 'La app se cerró durante el envío; revisa el chat antes de reintentar.'
             WHERE state = 'sending'",
            [],
        )?;
        Ok(())
    }

    /// Pide que este audio pase al frente de la cola.
    pub fn request_media(&self, pk: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET priority = 1, attempts = 0,
                    state = CASE WHEN state IN ('skipped', 'failed')
                                 THEN CASE WHEN path IS NULL THEN 'pending' ELSE 'downloaded' END
                                 ELSE state END
             WHERE message_pk = ?1",
            [pk],
        )?;
        Ok(())
    }

    pub fn save_transcript(&mut self, pk: i64, text: &str, lang: &str, model: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        // Si lo eliminaron mientras se transcribía, no se guarda nada.
        let n = tx.execute(
            "INSERT OR REPLACE INTO transcripts (message_pk, text, lang, model, created_ts)
             SELECT ?1, ?2, ?3, ?4, strftime('%s', 'now')
             WHERE EXISTS (SELECT 1 FROM messages WHERE pk = ?1 AND kind <> 'deleted')",
            params![pk, text, lang, model],
        )?;
        if n == 0 {
            return Ok(());
        }
        tx.execute("UPDATE media SET state = 'transcribed', error = NULL WHERE message_pk = ?1", [pk])?;
        Self::reindex(&tx, pk)?;
        tx.commit()?;
        Ok(())
    }

    // ── Varios ────────────────────────────────────────────────────────────

    pub fn log_access(&self, client: &str, tool: &str, chat_jid: Option<&str>, n: usize) {
        let _ = self.conn.execute(
            "INSERT INTO access_log (ts, client, tool, chat_jid, n_messages)
             VALUES (strftime('%s', 'now'), ?1, ?2, ?3, ?4)",
            params![client, tool, chat_jid, n as i64],
        );
    }

    pub fn recent_access(&self, limit: i64) -> Result<Vec<(i64, String, String, Option<String>, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT a.ts, COALESCE(a.client, ''), a.tool,
                    COALESCE(NULLIF(ch.name, ''), a.chat_jid), a.n_messages
             FROM access_log a LEFT JOIN chats ch ON ch.jid = a.chat_jid
             ORDER BY a.rowid DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn meta_get(&self, key: &str) -> Option<String> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn meta_set(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    /// Borra todos los chats guardados. Se conservan los ajustes (permisos,
    /// modelo elegido); la sesión de WhatsApp se gestiona aparte.
    pub fn wipe(&mut self) -> Result<()> {
        let tx = self.conn.transaction()?;
        for table in [
            "messages_fts", "transcripts", "media", "reactions", "messages", "chats", "contacts", "jid_alias", "outbox", "access_log",
        ] {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        tx.commit()?;
        let _ = self.conn.execute_batch("VACUUM");
        Ok(())
    }

    pub fn stats(&self) -> Result<Stats> {
        let one = |sql: &str| -> Result<i64> { Ok(self.conn.query_row(sql, [], |r| r.get(0))?) };
        let (first_ts, last_ts) = self
            .conn
            .query_row("SELECT MIN(ts), MAX(ts) FROM messages", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(Stats {
            chats: one("SELECT COUNT(*) FROM chats")?,
            messages: one("SELECT COUNT(*) FROM messages")?,
            audios: one("SELECT COUNT(*) FROM media md JOIN messages m ON m.pk = md.message_pk WHERE m.kind = 'audio'")?,
            transcribed: one("SELECT COUNT(*) FROM transcripts")?,
            to_download: one("SELECT COUNT(*) FROM media md JOIN messages m ON m.pk = md.message_pk WHERE m.kind = 'audio' AND md.state = 'pending'")?,
            to_transcribe: one("SELECT COUNT(*) FROM media md JOIN messages m ON m.pk = md.message_pk WHERE m.kind = 'audio' AND md.state = 'downloaded'")?,
            failed: one("SELECT COUNT(*) FROM media md JOIN messages m ON m.pk = md.message_pk WHERE m.kind = 'audio' AND md.state = 'failed'")?,
            first_ts,
            last_ts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("colibri-store-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Store::open(&dir.join("t.db")).unwrap()
    }

    fn shown(store: &Store, jid: &str) -> String {
        store.list_chats(None, false, true, 50).unwrap().into_iter().find(|c| c.jid == jid).unwrap().name
    }

    #[test]
    fn un_numero_enmascarado_nunca_gana_a_un_nombre() {
        let store = temp_store("nombres");
        let masked = "+593\u{2219}\u{2219}\u{2219}58";
        // En la agenda: gana la agenda.
        store.upsert_chat("593900000001@s.whatsapp.net", Some(masked), false, None, "whatsapp").unwrap();
        store.upsert_contact("593900000001@s.whatsapp.net", Some("Ana Agenda"), Some("anita")).unwrap();
        assert_eq!(shown(&store, "593900000001@s.whatsapp.net"), "Ana Agenda");
        // Sin agenda: el nombre que se puso la persona.
        store.upsert_chat("593900000002@s.whatsapp.net", Some(masked), false, None, "whatsapp").unwrap();
        store.upsert_contact("593900000002@s.whatsapp.net", None, Some("Beto")).unwrap();
        assert_eq!(shown(&store, "593900000002@s.whatsapp.net"), "Beto");
        // Sin ningún nombre: el número completo, no el enmascarado.
        store.upsert_chat("593900000003@s.whatsapp.net", Some(masked), false, None, "whatsapp").unwrap();
        assert_eq!(shown(&store, "593900000003@s.whatsapp.net"), "+593900000003");
        // Identificador oculto y sin nombre: lo único que hay es el enmascarado.
        store.upsert_chat("12345@lid", Some(masked), false, None, "whatsapp").unwrap();
        assert_eq!(shown(&store, "12345@lid"), masked);
        // Los grupos conservan su nombre, aunque empiece por un dígito.
        store.upsert_chat("1203630@g.us", Some("Familia"), true, None, "whatsapp").unwrap();
        assert_eq!(shown(&store, "1203630@g.us"), "Familia");
        // Buscar por el nombre de la agenda encuentra el chat.
        assert_eq!(store.find_chats("ana agenda", true).unwrap().len(), 1);
    }

    const ANA: &str = "593900000001@s.whatsapp.net";
    const GRUPO: &str = "1203630@g.us";
    const BETO: &str = "593900000002@s.whatsapp.net";

    fn text(chat: &str, id: &str, sender: &str, from_me: bool, ts: i64, body: &str) -> NewMessage {
        NewMessage {
            id: id.into(),
            chat_jid: chat.into(),
            is_group: chat.ends_with("@g.us"),
            sender_jid: Some(sender.into()),
            from_me,
            ts,
            kind: "text".into(),
            text: Some(body.into()),
            source: "whatsapp",
            ..Default::default()
        }
    }

    fn chat_msgs(store: &Store, jid: &str) -> Vec<Msg> {
        store.read_chat(jid, None, None, None, 50).unwrap()
    }

    #[test]
    fn una_base_anterior_se_actualiza_sin_perder_mensajes() {
        let dir = std::env::temp_dir().join(format!("colibri-store-{}-migra", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db");
        {
            // Como la dejaba la versión 0.2.6: sin reacciones ni ediciones.
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(SCHEMA).unwrap();
            conn.execute("INSERT INTO chats (jid, name) VALUES (?1, 'Ana')", [ANA]).unwrap();
            conn.execute(
                "INSERT INTO messages (id, chat_jid, ts, kind, text) VALUES ('A1', ?1, 100, 'text', 'hola')",
                [ANA],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let msgs = chat_msgs(&store, ANA);
        assert_eq!(msgs.len(), 1);
        assert!(!msgs[0].edited && msgs[0].reactions.is_empty());
        drop(store);
        // Abrirla otra vez no repite la migración.
        Store::open(&path).unwrap();
    }

    #[test]
    fn una_edicion_reemplaza_el_texto_y_la_busqueda() {
        let mut store = temp_store("edicion");
        store.insert_message(&text(ANA, "A1", ANA, false, 100, "nos vemos a las nueve")).unwrap();
        let ana = Author { from_me: false, sender_jid: ANA };
        // Tú no puedes corregir un mensaje de Ana.
        assert!(!store.apply_edit(ANA, "A1", Author { from_me: true, sender_jid: ME_JID }, Some("x"), 150).unwrap());
        assert!(store.apply_edit(ANA, "A1", ana, Some("nos vemos a las diez"), 160).unwrap());
        let m = &chat_msgs(&store, ANA)[0];
        assert_eq!(m.text.as_deref(), Some("nos vemos a las diez"));
        assert!(m.edited);
        assert!(store.search("nueve", None, None, None, None, 10).unwrap().is_empty());
        assert_eq!(store.search("diez", None, None, None, None, 10).unwrap().len(), 1);
        // Corregir algo que no tenemos no hace nada.
        assert!(!store.apply_edit(ANA, "NO-EXISTE", ana, Some("x"), 170).unwrap());
    }

    const ME_JID: &str = "593911111111@s.whatsapp.net";

    #[test]
    fn eliminar_para_todos_no_deja_contenido() {
        let mut store = temp_store("borrado");
        let dir = std::env::temp_dir().join(format!("colibri-store-{}-borrado", std::process::id()));
        let audio = dir.join("nota.ogg");
        std::fs::write(&audio, b"audio").unwrap();
        let mut voz = text(ANA, "A1", ANA, false, 100, "");
        voz.kind = "audio".into();
        voz.text = None;
        voz.media = Some(NewMedia { state: "pending", ..Default::default() });
        let pk = store.insert_message(&voz).unwrap().unwrap();
        store.media_downloaded(pk, &audio.to_string_lossy()).unwrap();
        store.save_transcript(pk, "la clave del portón es girasol", "es", "base").unwrap();
        store.set_reaction(ANA, "A1", "me", true, "👍", 110).unwrap();
        assert_eq!(store.search("girasol", None, None, None, None, 10).unwrap().len(), 1);

        assert!(store.apply_revoke(ANA, "A1", Author { from_me: false, sender_jid: ANA }, false).unwrap());
        let m = &chat_msgs(&store, ANA)[0];
        assert_eq!(m.kind, "deleted");
        assert!(m.text.is_none() && m.transcript.is_none() && m.reactions.is_empty());
        assert!(store.search("girasol", None, None, None, None, 10).unwrap().is_empty());
        assert!(!audio.exists(), "el audio eliminado sigue en el disco");
        // Una transcripción que termina tarde no lo resucita.
        store.save_transcript(pk, "la clave del portón es girasol", "es", "base").unwrap();
        assert!(chat_msgs(&store, ANA)[0].transcript.is_none());
        assert!(store.search("girasol", None, None, None, None, 10).unwrap().is_empty());
        // Tampoco se puede corregir después.
        assert!(!store.apply_edit(ANA, "A1", Author { from_me: false, sender_jid: ANA }, Some("x"), 200).unwrap());
        // Si el historial lo vuelve a traer, sigue eliminado.
        assert_eq!(store.insert_many(&[text(ANA, "A1", ANA, false, 100, "otra vez")]).unwrap(), 0);
        assert_eq!(chat_msgs(&store, ANA)[0].kind, "deleted");
    }

    #[test]
    fn en_un_grupo_solo_borra_el_autor_o_un_administrador() {
        let mut store = temp_store("grupo");
        store.insert_message(&text(GRUPO, "G1", ANA, false, 100, "mensaje de Ana")).unwrap();
        store.insert_message(&text(GRUPO, "G2", ANA, false, 101, "otro de Ana")).unwrap();
        let beto = Author { from_me: false, sender_jid: BETO };
        assert!(!store.apply_revoke(GRUPO, "G1", beto, false).unwrap());
        assert!(!store.apply_edit(GRUPO, "G1", beto, Some("falso"), 120).unwrap());
        assert_eq!(chat_msgs(&store, GRUPO)[0].text.as_deref(), Some("mensaje de Ana"));
        // Beto como administrador sí puede eliminarlo.
        assert!(store.apply_revoke(GRUPO, "G1", beto, true).unwrap());
        assert_eq!(chat_msgs(&store, GRUPO)[0].kind, "deleted");
        assert!(store.apply_revoke(GRUPO, "G2", Author { from_me: false, sender_jid: ANA }, false).unwrap());
        // «Administrador» no vale fuera de un grupo.
        store.insert_message(&text(ANA, "A1", ME_JID, true, 100, "mío")).unwrap();
        assert!(!store.apply_revoke(ANA, "A1", Author { from_me: false, sender_jid: ANA }, true).unwrap());
    }

    #[test]
    fn las_reacciones_se_ponen_cambian_y_quitan() {
        let mut store = temp_store("reacciones");
        store.upsert_contact(ANA, Some("Ana Agenda"), None).unwrap();
        store.insert_message(&text(GRUPO, "G1", BETO, false, 100, "llevo el postre")).unwrap();
        assert!(store.set_reaction(GRUPO, "G1", ANA, false, "❤️", 110).unwrap());
        assert!(store.set_reaction(GRUPO, "G1", "me", true, "👍", 111).unwrap());
        assert!(!store.set_reaction(GRUPO, "NO-EXISTE", ANA, false, "👍", 112).unwrap());
        let r = chat_msgs(&store, GRUPO)[0].reactions.clone();
        assert_eq!(r.len(), 2);
        assert!(r.contains(&Reaction { emoji: "❤️".into(), who: "Ana Agenda".into(), from_me: false }));
        assert!(r.contains(&Reaction { emoji: "👍".into(), who: "Tú".into(), from_me: true }));
        // Cada persona tiene una sola; una más antigua no pisa a la nueva.
        store.set_reaction(GRUPO, "G1", ANA, false, "😂", 120).unwrap();
        store.set_reaction(GRUPO, "G1", ANA, false, "😡", 90).unwrap();
        store.set_reaction(GRUPO, "G1", "me", true, "", 121).unwrap();
        let r = chat_msgs(&store, GRUPO)[0].reactions.clone();
        assert_eq!(r, vec![Reaction { emoji: "😂".into(), who: "Ana Agenda".into(), from_me: false }]);
        // Las que trae el historial se aplican aunque el mensaje ya estuviera.
        let mut again = text(GRUPO, "G1", BETO, false, 100, "llevo el postre");
        again.reactions = vec![NewReaction { sender_jid: BETO.into(), from_me: false, emoji: "🎉".into(), ts: 130 }];
        assert_eq!(store.insert_many(&[again]).unwrap(), 0);
        let r = chat_msgs(&store, GRUPO)[0].reactions.clone();
        assert_eq!(r.len(), 2);
        assert!(r.contains(&Reaction { emoji: "🎉".into(), who: "+593900000002".into(), from_me: false }));
    }

    #[test]
    fn una_respuesta_sabe_a_que_mensaje_responde() {
        let mut store = temp_store("citas");
        let first = store.insert_message(&text(ANA, "A1", ANA, false, 100, "¿mañana a las 9?")).unwrap().unwrap();
        let mut reply = text(ANA, "A2", ME_JID, true, 110, "dale");
        reply.quoted_id = Some("A1".into());
        store.insert_message(&reply).unwrap();
        // Responde a algo que no tenemos guardado: sin cita.
        let mut lost = text(ANA, "A3", ANA, false, 120, "ok");
        lost.quoted_id = Some("ANTIGUO".into());
        store.insert_message(&lost).unwrap();
        let msgs = chat_msgs(&store, ANA);
        assert_eq!(msgs[1].quoted_pk, Some(first));
        assert_eq!(msgs[1].quoted_text.as_deref(), Some("¿mañana a las 9?"));
        assert_eq!(msgs[2].quoted_pk, None);
        // Si eliminan el original, la cita ya no lo repite.
        store.mark_deleted(ANA, "A1").unwrap();
        let m = &chat_msgs(&store, ANA)[1];
        assert_eq!((m.quoted_kind.as_deref(), m.quoted_text.as_deref()), (Some("deleted"), None));
    }

    fn found(store: &Store, q: &str) -> Vec<String> {
        store.search(q, None, None, None, None, 20).unwrap().into_iter().filter_map(|m| m.text).collect()
    }

    #[test]
    fn la_busqueda_no_distingue_plurales_ni_tildes() {
        let mut store = temp_store("plurales");
        store.insert_message(&text(ANA, "A1", ANA, false, 100, "la dirección del consultorio es Kennedy 215")).unwrap();
        store.insert_message(&text(ANA, "A2", ANA, false, 101, "llevo los papeles")).unwrap();
        store.insert_message(&text(ANA, "A3", ANA, false, 102, "solo quería saber si hay sol")).unwrap();
        store.insert_message(&text(ANA, "A4", ANA, false, 103, "mi solicitud sigue en trámite")).unwrap();
        assert_eq!(found(&store, "consultorios").len(), 1);
        assert_eq!(found(&store, "DIRECCIONES consultorio").len(), 1);
        assert_eq!(found(&store, "papel").len(), 1);
        assert_eq!(found(&store, "papeles").len(), 1);
        assert_eq!(found(&store, "tramites").len(), 1);
        // Una palabra larga encuentra las que empiezan igual.
        assert_eq!(found(&store, "solicitu").len(), 1);
        // Una corta no: «sol» no es «solo» ni «solicitud».
        assert_eq!(found(&store, "sol"), vec!["solo quería saber si hay sol"]);
        // Los números se buscan tal cual.
        assert_eq!(found(&store, "215").len(), 1);
        assert!(found(&store, "21").is_empty());
        // Signos y comillas no rompen la consulta.
        assert_eq!(found(&store, "¿consultorio? \"kennedy\"").len(), 1);
        assert!(found(&store, "¿? \" *").is_empty());
        // Todas las palabras son obligatorias.
        assert!(found(&store, "consultorio papeles").is_empty());
    }

    #[test]
    fn si_no_hay_nada_con_todas_las_palabras_devuelve_lo_mas_parecido() {
        let mut store = temp_store("tolerante");
        store.upsert_chat(BETO, Some("Beto"), false, None, "whatsapp").unwrap();
        store.insert_message(&text(ANA, "A1", ANA, false, 100, "la dirección del consultorio es Kennedy 215")).unwrap();
        store.insert_message(&text(ANA, "A2", ANA, false, 200, "te paso la dirección luego")).unwrap();
        store.insert_message(&text(ANA, "A3", ANA, false, 300, "nos vemos el jueves")).unwrap();
        store.insert_message(&text(BETO, "B1", BETO, false, 400, "el consultorio abre a las ocho")).unwrap();
        let search = |q: &str, chat: Option<&str>| {
            let (msgs, partial) = store.search_tolerant(q, chat, None, None, None, 20).unwrap();
            (msgs.into_iter().filter_map(|m| m.text).collect::<Vec<_>>(), partial)
        };
        // Con todas las palabras: tal cual, lo más reciente primero.
        let (msgs, partial) = search("dirección", None);
        assert_eq!((msgs.len(), partial), (2, false));
        assert!(msgs[0].starts_with("te paso"));
        // Ninguno dice «clínica»: gana el que tiene más de las otras palabras.
        let (msgs, partial) = search("dirección de la clínica consultorio", None);
        assert!(partial);
        assert_eq!(msgs.len(), 3);
        assert!(msgs[0].starts_with("la dirección del consultorio"));
        // Los filtros siguen valiendo.
        let (msgs, partial) = search("clínica consultorio", Some(BETO));
        assert_eq!((msgs.len(), partial), (1, true));
        // Una sola palabra sin resultados no tiene nada parecido que ofrecer.
        assert_eq!(search("clínica", None), (vec![], false));
        // Un chat oculto a la IA tampoco aparece por esta vía.
        store.set_allowed(BETO, false).unwrap();
        let (msgs, _) = search("clínica consultorio", None);
        assert_eq!(msgs, vec!["la dirección del consultorio es Kennedy 215"]);
    }

    #[test]
    fn eliminar_para_mi_lo_quita_del_todo() {
        let mut store = temp_store("para-mi");
        store.insert_message(&text(ANA, "A1", ANA, false, 100, "borrable")).unwrap();
        store.insert_message(&text(ANA, "A2", ANA, false, 101, "se queda")).unwrap();
        assert!(store.forget_message(ANA, "A1").unwrap());
        assert!(!store.forget_message(ANA, "A1").unwrap());
        let msgs = chat_msgs(&store, ANA);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].text.as_deref(), Some("se queda"));
        assert!(store.search("borrable", None, None, None, None, 10).unwrap().is_empty());
    }
}
