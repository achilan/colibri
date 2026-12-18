import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { call, onEvent, pickChatFile } from "./api.js";

// ── Fechas ────────────────────────────────────────────────────────────────

const fmtTime = new Intl.DateTimeFormat("es", { hour: "2-digit", minute: "2-digit" });
const fmtWeekday = new Intl.DateTimeFormat("es", { weekday: "long" });
const fmtShort = new Intl.DateTimeFormat("es", { day: "numeric", month: "numeric", year: "2-digit" });
const fmtDay = new Intl.DateTimeFormat("es", { weekday: "long", day: "numeric", month: "long" });
const fmtDayYear = new Intl.DateTimeFormat("es", { day: "numeric", month: "long", year: "numeric" });

const startOfDay = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
const daysAgo = (ts) => Math.round((startOfDay(new Date()) - startOfDay(new Date(ts * 1000))) / 86400000);

function listTime(ts) {
  if (!ts) return "";
  const d = new Date(ts * 1000);
  const ago = daysAgo(ts);
  if (ago <= 0) return fmtTime.format(d);
  if (ago === 1) return "ayer";
  if (ago < 7) return fmtWeekday.format(d);
  return fmtShort.format(d);
}

function dayLabel(ts) {
  const d = new Date(ts * 1000);
  const ago = daysAgo(ts);
  if (ago <= 0) return "Hoy";
  if (ago === 1) return "Ayer";
  if (d.getFullYear() !== new Date().getFullYear()) return fmtDayYear.format(d);
  const s = fmtDay.format(d);
  return s.charAt(0).toUpperCase() + s.slice(1);
}

const clock = (secs) => `${Math.floor(secs / 60)}:${String(secs % 60).padStart(2, "0")}`;

// ── Piezas pequeñas ───────────────────────────────────────────────────────

const paths = {
  search: "M10.5 17a6.5 6.5 0 1 1 0-13 6.5 6.5 0 0 1 0 13Zm5-1.5L20 20",
  mic: "M12 3.5a2.7 2.7 0 0 0-2.7 2.7v5.3a2.7 2.7 0 0 0 5.4 0V6.2A2.7 2.7 0 0 0 12 3.5ZM6.5 11.3a5.5 5.5 0 0 0 11 0M12 16.8v3.7",
  eyeOff: "M4 4l16 16M9.9 5.4A9.6 9.6 0 0 1 12 5.2c5 0 8.3 4.6 9 6.8a11.7 11.7 0 0 1-2.9 4M6.2 7.2C4.400 8.600 3.300 10.600 3 12c.7 2.200 4 6.800 9 6.800 1.100 0 2.100-.2 3-.6M9.900 9.900a3 3 0 0 0 4.200 4.200",
  plus: "M12 5v14M5 12h14",
  clock: "M12 20.500a8.500 8.500 0 1 0 0-17 8.500 8.500 0 0 0 0 17ZM12 7.500V12l3 2",
  group: "M9 11.500a3.200 3.200 0 1 0 0-6.400 3.200 3.200 0 0 0 0 6.400ZM3 19c.3-3 2.800-4.800 6-4.800s5.700 1.800 6 4.800M16 11.300a2.700 2.700 0 1 0-.9-5.200M17.300 14.400c2.100.5 3.500 2.100 3.700 4.600",
  photo: "M5 5.500h14a1.500 1.500 0 0 1 1.500 1.500v10a1.500 1.500 0 0 1-1.500 1.500H5A1.500 1.500 0 0 1 3.500 17V7A1.500 1.500 0 0 1 5 5.500ZM4 16l4.500-4.500 3.500 3.500 2.500-2.500L20 17.500M15.500 9.500h.01",
  doc: "M7 3.500h7l4.500 4.500v11a1.500 1.500 0 0 1-1.500 1.500H7A1.500 1.500 0 0 1 5.500 19V5A1.500 1.500 0 0 1 7 3.500ZM14 3.500V8h4.500",
  check: "M5 12.500l4.500 4.500L19 7.500",
  phone: "M8 3.500h8A1.500 1.500 0 0 1 17.500 5v14a1.500 1.500 0 0 1-1.500 1.500H8A1.500 1.500 0 0 1 6.500 19V5A1.500 1.500 0 0 1 8 3.500ZM10.500 17.500h3",
};

function Icon({ name, size = 16 }) {
  return (
    <svg className="icon" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d={paths[name]} />
    </svg>
  );
}

function Avatar({ name, group, size = 40 }) {
  const initials = useMemo(() => {
    const words = name.replace(/[^\p{L}\p{N} ]/gu, " ").split(/\s+/).filter(Boolean);
    return ((words[0]?.[0] ?? "") + (words[1]?.[0] ?? "")).toUpperCase() || "#";
  }, [name]);
  return (
    <span className="avatar" style={{ width: size, height: size, fontSize: size * 0.38 }} aria-hidden="true">
      {group ? <Icon name="group" size={size * 0.52} /> : initials}
    </span>
  );
}

function Switch({ checked, onChange, label }) {
  return (
    <label className="switch">
      <span className="switch-label">{label}</span>
      <input type="checkbox" role="switch" checked={checked} onChange={(e) => onChange(e.target.checked)} />
      <span className="switch-track" aria-hidden="true"><span className="switch-thumb" /></span>
    </label>
  );
}

const kindLabel = { image: "Foto", video: "Video", document: "Documento", sticker: "Sticker", location: "Ubicación", contact: "Contacto", poll: "Encuesta", media: "Archivo", audio: "Nota de voz", deleted: "Mensaje eliminado" };
const audioState = { pending: "Descargando…", downloaded: "Transcribiendo…", failed: "Audio no disponible", skipped: "Sin transcribir" };

function previewText(m) {
  if (!m) return "";
  const who = m.from_me ? "Tú: " : m.is_group && m.sender ? `${m.sender.split(" ")[0]}: ` : "";
  if (m.kind === "text") return who + (m.text ?? "");
  if (m.kind === "deleted") return who + "Se eliminó este mensaje";
  if (m.kind === "audio") return who + (m.transcript ? `🎤 ${m.transcript}` : "🎤 Nota de voz");
  return who + (kindLabel[m.kind] ?? "Mensaje") + (m.text ? `: ${m.text}` : "");
}

// ── Conversación ──────────────────────────────────────────────────────────

// Reacciones iguales se juntan: 👍 2. El detalle de quién va en el título.
function Reactions({ list }) {
  const groups = new Map();
  for (const r of list) groups.set(r.emoji, [...(groups.get(r.emoji) ?? []), r.who]);
  return (
    <div className="reactions">
      {[...groups].map(([emoji, who]) => (
        <span key={emoji} className="reaction" title={who.join(", ")}>
          {emoji}{who.length > 1 && <span className="reaction-n">{who.length}</span>}
        </span>
      ))}
    </div>
  );
}

function Bubble({ m, showSender, focused }) {
  const side = m.from_me ? "out" : "in";
  let content;
  if (m.kind === "deleted") {
    content = <p className="bubble-text deleted">Se eliminó este mensaje</p>;
  } else if (m.kind === "text") {
    content = <p className="bubble-text">{m.text}</p>;
  } else if (m.kind === "audio") {
    content = (
      <div className="voice">
        <div className="voice-head">
          <span className="voice-mic"><Icon name="mic" size={15} /></span>
          <span>Nota de voz</span>
          {m.duration_s != null && <span className="voice-dur">{clock(m.duration_s)}</span>}
        </div>
        {m.transcript ? <p className="bubble-text">{m.transcript}</p> : <p className="voice-state">{audioState[m.media_state] ?? "Pendiente"}</p>}
      </div>
    );
  } else {
    content = (
      <div className="attachment">
        <Icon name={m.kind === "document" ? "doc" : "photo"} size={18} />
        <span>{kindLabel[m.kind] ?? "Archivo"}</span>
        {m.text && <p className="bubble-text">{m.text}</p>}
      </div>
    );
  }
  return (
    <div className={`row ${side}${focused ? " focused" : ""}`} data-pk={m.pk}>
      <div className="bubble-wrap">
        {showSender && <span className="sender">{m.sender || "Desconocido"}</span>}
        <div className={`bubble ${side} k-${m.kind}`}>
          {m.quoted_pk != null && (
            <div className="quote">{m.quoted_text || kindLabel[m.quoted_kind] || "Mensaje"}</div>
          )}
          {content}
        </div>
        {m.reactions?.length > 0 && <Reactions list={m.reactions} />}
        <time className={m.edited ? "stamp edited" : "stamp"}>{m.edited && "Editado · "}{fmtTime.format(new Date(m.ts * 1000))}</time>
      </div>
    </div>
  );
}

function Conversation({ chat, focusPk, version, onToggle }) {
  const [msgs, setMsgs] = useState([]);
  const [more, setMore] = useState(false);
  const scroller = useRef(null);
  const stick = useRef(true);
  const PAGE = 120;

  useEffect(() => {
    let alive = true;
    stick.current = true;
    call("read_messages", { jid: chat.jid, limit: focusPk ? 400 : PAGE }).then((list) => {
      if (!alive) return;
      setMsgs(list ?? []);
      setMore((list ?? []).length >= (focusPk ? 400 : PAGE));
    });
    return () => { alive = false; };
  }, [chat.jid, focusPk]);

  // Datos nuevos: recarga sin perder los mensajes antiguos ya cargados.
  useEffect(() => {
    if (!version) return;
    call("read_messages", { jid: chat.jid, limit: Math.max(PAGE, msgs.length) }).then((list) => list && setMsgs(list));
  }, [version]); // eslint-disable-line react-hooks/exhaustive-deps

  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const target = focusPk && el.querySelector(`[data-pk="${focusPk}"]`);
    if (target) target.scrollIntoView({ block: "center" });
    else if (stick.current) el.scrollTop = el.scrollHeight;
  }, [msgs, focusPk]);

  const loadOlder = async () => {
    const el = scroller.current;
    const before = el.scrollHeight;
    const older = await call("read_messages", { jid: chat.jid, before: msgs[0].pk, limit: PAGE });
    stick.current = false;
    setMore((older ?? []).length >= PAGE);
    setMsgs((cur) => [...(older ?? []), ...cur]);
    requestAnimationFrame(() => { el.scrollTop = el.scrollHeight - before; });
  };

  let lastDay = null;
  let lastSender = null;
  return (
    <section className="conversation">
      <header className="toolbar" data-tauri-drag-region>
        <Avatar name={chat.name} group={chat.is_group} size={32} />
        <div className="toolbar-title" data-tauri-drag-region>
          <h1>{chat.name}</h1>
          <p>{chat.n_messages.toLocaleString("es")} mensajes guardados</p>
        </div>
        <Switch checked={chat.allowed} onChange={(v) => onToggle(chat, v)} label="Visible para la IA" />
      </header>
      {!chat.allowed && (
        <p className="notice"><Icon name="eyeOff" /> Este chat está oculto: ninguna IA puede leerlo ni encontrarlo.</p>
      )}
      <div className="messages" ref={scroller} onScroll={(e) => { const el = e.currentTarget; stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80; }}>
        {more && <button className="link older" onClick={loadOlder}>Ver mensajes anteriores</button>}
        {msgs.map((m) => {
          const day = dayLabel(m.ts);
          const newDay = day !== lastDay;
          const showSender = chat.is_group && !m.from_me && (newDay || lastSender !== m.sender);
          lastDay = day;
          lastSender = m.from_me ? null : m.sender;
          return (
            <React.Fragment key={m.pk}>
              {newDay && <div className="day">{day}</div>}
              <Bubble m={m} showSender={showSender} focused={m.pk === focusPk} />
            </React.Fragment>
          );
        })}
        {msgs.length === 0 && <p className="empty-thread">Todavía no hay mensajes guardados de este chat.</p>}
      </div>
    </section>
  );
}

// ── Hojas ─────────────────────────────────────────────────────────────────

function Sheet({ title, onClose, children, wide }) {
  useEffect(() => {
    const onKey = (e) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className={`sheet${wide ? " wide" : ""}`} role="dialog" aria-modal="true" aria-label={title}>
        <header className="sheet-head">
          <h2>{title}</h2>
          <button className="btn" onClick={onClose}>Listo</button>
        </header>
        <div className="sheet-body">{children}</div>
      </div>
    </div>
  );
}

function DraftsSheet({ onClose, onChanged }) {
  const [list, setList] = useState(null);
  const load = useCallback(() => call("drafts").then((d) => setList(d ?? [])), []);
  useEffect(() => { load(); }, [load]);
  const decide = async (d, approve) => {
    await call("decide_draft", { id: d.id, approve });
    const rest = list.filter((x) => x.id !== d.id);
    setList(rest);
    onChanged(approve ? `Enviando el mensaje a ${d.chat_name}…` : "Mensaje descartado.");
    if (rest.length === 0) onClose();
  };
  return (
    <Sheet title="Mensajes por aprobar" onClose={onClose}>
      <p className="lead">Tu IA preparó estos mensajes. Nada se envía hasta que tú lo decidas.</p>
      {list?.length === 0 && <p className="hint">No queda ninguno por revisar.</p>}
      {list?.map((d) => (
        <article key={d.id} className="draft">
          <p className="draft-to">Para <strong>{d.chat_name}</strong></p>
          <div className="bubble out"><p className="bubble-text">{d.text}</p></div>
          <p className="hint">Preparado por {d.client || "tu IA"} a las {fmtTime.format(new Date(d.created_ts * 1000))}</p>
          <div className="draft-actions">
            <button className="btn" onClick={() => decide(d, false)}>Descartar</button>
            <button className="btn primary" onClick={() => decide(d, true)}>Enviar</button>
          </div>
        </article>
      ))}
    </Sheet>
  );
}

const sendModes = [
  { id: "direct", label: "Enviar directo", hint: "El mensaje sale en cuanto la IA lo pide, sin aviso de Colibrí. La única confirmación es la que muestre tu app de IA: si ahí eliges «permitir siempre», nadie revisará los mensajes y un texto malicioso que la IA lea podría hacerla escribir a tus contactos. Hay un tope de 10 envíos cada 10 minutos." },
  { id: "quick", label: "Aviso rápido", hint: "Aparece un aviso con el mensaje y los botones Enviar o Descartar sobre lo que estés haciendo, sin abrir Colibrí." },
  { id: "window", label: "Revisar aquí", hint: "El mensaje espera en esta ventana hasta que lo apruebes." },
];

const joinNames = (names) => (names.length <= 1 ? names.join("") : `${names.slice(0, -1).join(", ")} y ${names.at(-1)}`);

function ConnectSheet({ ov, onClose, onDownload, onPermission, onSendMode, onApps }) {
  const [copied, setCopied] = useState(false);
  const [apps, setApps] = useState([]);
  const [just, setJust] = useState(null);
  const [failure, setFailure] = useState(null);
  useEffect(() => { call("ai_apps").then((a) => setApps(a ?? [])); }, []);
  const setConnected = async (app, on) => {
    setFailure(null);
    try {
      const updated = await call(on ? "connect_ai" : "disconnect_ai", { id: app.id });
      setApps((cur) => cur.map((a) => (a.id === app.id ? updated : a)));
      setJust(on ? updated : null);
      onApps();
    } catch (e) {
      setFailure(`No se pudo conectar ${app.name}: ${e}`);
    }
  };
  const sorted = [...apps].sort((a, b) => Number(b.connected) - Number(a.connected) || Number(b.installed) - Number(a.installed));
  const linked = apps.length ? apps.filter((a) => a.connected).map((a) => a.name) : ov.connected_apps;
  const canAdd = apps.some((a) => a.installed && !a.connected);
  const copy = async () => {
    await navigator.clipboard.writeText(ov.mcp_config);
    setCopied(true);
    setTimeout(() => setCopied(false), 1800);
  };
  const s = ov.stats;
  let voice;
  if (!ov.whisper_compiled) voice = { text: "Esta versión de Colibrí no incluye el motor de transcripción. Los audios se guardan, pero la IA no verá su contenido." };
  else if (ov.downloading_model) voice = { text: "Descargando el modelo de transcripción… puedes cerrar esta ventana." };
  else if (!ov.model_present) voice = { text: "Para convertir las notas de voz en texto hace falta descargar una vez el modelo (unos 570 MB). Después todo ocurre en este equipo.", action: true };
  else voice = { text: `Activa. ${s.transcribed.toLocaleString("es")} notas de voz ya son texto y quedan ${(s.to_transcribe + s.to_download).toLocaleString("es")} en cola.`, ok: true };

  return (
    <Sheet title={linked.length ? "Tus IA conectadas" : "Conectar una IA"} onClose={onClose} wide>
      {linked.length ? (
        <p className="lead">{joinNames(linked)} ya {linked.length === 1 ? "puede" : "pueden"} leer y buscar en tus chats.{canAdd ? " Puedes conectar otra app cuando quieras." : ""} Lo demás lo decides tú más abajo.</p>
      ) : (
        <p className="lead">Elige la app con la que quieres preguntar por tus chats. Colibrí la deja lista por ti: no hay nada que copiar ni configurar. La IA podrá leer y buscar en tus chats; lo demás lo decides tú más abajo.</p>
      )}
      <ul className="apps">
        {sorted.map((a) => (
          <li key={a.id} className={a.installed ? "" : "missing"}>
            <span className="app-mark" aria-hidden="true">{a.name[0]}</span>
            <span className="app-text">
              <strong>{a.name}</strong>
              <span>{!a.installed ? "No está instalada en este equipo" : a.connected ? "Conectada a tus chats" : "Lista para conectar"}</span>
            </span>
            {a.installed && (a.connected
              ? <button className="btn" onClick={() => setConnected(a, false)}>Desconectar</button>
              : <button className="btn primary" onClick={() => setConnected(a, true)}>Conectar</button>)}
          </li>
        ))}
      </ul>
      {just && (
        <div className="callout" role="status">
          <strong>{just.name} ya puede leer tus chats.</strong>
          <p>{just.after} Después pregúntale, por ejemplo: «¿Qué me escribieron hoy por WhatsApp?»</p>
        </div>
      )}
      {failure && <p className="error">{failure}</p>}
      <p className="hint">Lo que una IA en la nube lea de tus chats viaja a su proveedor. Con un modelo que corre en tu equipo, nada sale de aquí.</p>
      <details className="manual">
        <summary>Uso otra app</summary>
        <p className="hint">Si tu app admite servidores MCP, pega esta configuración en sus ajustes.</p>
        <div className="code">
          <pre>{ov.mcp_config}</pre>
          <button className="btn" onClick={copy}>{copied ? "Copiada" : "Copiar configuración"}</button>
        </div>
      </details>

      <h3>Qué puede hacer la IA</h3>
      <div className="perms">
        <div className="perm">
          <Switch checked={ov.allow_send} onChange={(v) => onPermission("send", v)} label="Preparar mensajes" />
          <p className="hint">La IA puede dejar un mensaje listo, pero nunca lo envía: aparece aquí y sale solo cuando pulsas Enviar.</p>
        </div>
        {ov.allow_send && (
          <div className="perm">
            <div className="perm-row">
              <span className="perm-title">Antes de enviar</span>
              <div className="segmented" role="radiogroup" aria-label="Antes de enviar">
                {sendModes.map((m) => (
                  <button key={m.id} role="radio" aria-checked={ov.send_mode === m.id} className={ov.send_mode === m.id ? "on" : ""} onClick={() => onSendMode(m.id)}>{m.label}</button>
                ))}
              </div>
            </div>
            <p className={`hint${ov.send_mode === "direct" ? " warn" : ""}`}>{sendModes.find((m) => m.id === ov.send_mode)?.hint}</p>
          </div>
        )}
        <div className="perm">
          <Switch checked={ov.allow_images} onChange={(v) => onPermission("images", v)} label="Ver fotos" />
          <p className="hint">La IA puede pedir una foto concreta de un chat. Las fotos no se pueden filtrar: una imagen de una tarjeta o un documento se vería completa.</p>
        </div>
      </div>

      <h3>Protección</h3>
      <p className="hint">Colibrí oculta a la IA los números de tarjeta, códigos de seguridad, contraseñas y códigos de verificación que detecta en tus mensajes y notas de voz. Ninguna detección es perfecta: para conversaciones delicadas, apaga «Visible para la IA» en ese chat.</p>

      <h3>Notas de voz</h3>
      <div className="setting">
        <span className={`dot ${voice.ok ? "on" : "idle"}`} />
        <p>{voice.text}</p>
        {voice.action && <button className="btn" onClick={onDownload}>Descargar modelo</button>}
      </div>
      {ov.model_error && <p className="error">No se pudo descargar: {ov.model_error}</p>}

      <h3>Tus datos</h3>
      <p className="hint">{s.messages.toLocaleString("es")} mensajes de {s.chats.toLocaleString("es")} chats, guardados solo en este equipo, en <code>{ov.data_dir}</code>.</p>

      <p className="credit">Colibrí {ov.version}, creado por {ov.author}. Código abierto en github.com/achilan/colibri</p>
    </Sheet>
  );
}

function WhatsAppSheet({ ov, onClose, onLink, onUnlinked }) {
  const [wipe, setWipe] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState(null);
  const unlink = async () => {
    setBusy(true);
    setFailure(null);
    try {
      onUnlinked(await call("unlink_whatsapp", { deleteData: wipe }));
    } catch (e) {
      setFailure(`No se pudo desvincular: ${e}`);
      setBusy(false);
    }
  };
  return (
    <Sheet title="WhatsApp" onClose={onClose}>
      <div className="setting">
        <span className={`dot ${ov.connection === "connected" ? "on" : ov.linked ? "idle" : "off"}`} />
        <p>{ov.linked ? `Este equipo está vinculado a tu WhatsApp. ${connLabel[ov.connection] ?? ""}.` : "Este equipo no está vinculado a ningún WhatsApp."}</p>
        {!ov.linked && <button className="btn primary" onClick={onLink}>Vincular</button>}
      </div>
      <p className="hint spaced">{ov.stats.messages.toLocaleString("es")} mensajes de {ov.stats.chats.toLocaleString("es")} chats guardados en este equipo.</p>

      <h3>{ov.linked ? "Desvincular este equipo" : "Chats guardados"}</h3>
      <p className="hint">{ov.linked
        ? "Colibrí dejará de recibir mensajes y desaparecerá de Dispositivos vinculados en tu teléfono. Podrás volver a vincularlo cuando quieras escaneando otro código."
        : "Puedes borrar de este equipo los chats y audios que Colibrí guardó."}</p>
      <div className="perms spaced">
        <div className="perm">
          <Switch checked={wipe} onChange={setWipe} label="Borrar también los chats guardados" />
          <p className="hint">Elimina de este equipo los mensajes, audios y transcripciones. No borra nada de tu teléfono ni de WhatsApp.</p>
        </div>
      </div>
      {failure && <p className="error">{failure}</p>}
      <div className="sheet-actions">
        {confirming ? (
          <>
            <button className="btn" onClick={() => setConfirming(false)} disabled={busy}>Cancelar</button>
            <button className="btn danger" onClick={unlink} disabled={busy}>{busy ? "Desvinculando…" : wipe ? "Sí, desvincular y borrar" : "Sí, desvincular"}</button>
          </>
        ) : (
          (ov.linked || wipe) && <button className="btn danger-soft" onClick={() => setConfirming(true)}>{ov.linked ? "Desvincular WhatsApp" : "Borrar los chats guardados"}</button>
        )}
      </div>
    </Sheet>
  );
}

const toolLabel = { read_chat: "Leyó un chat", search_messages: "Buscó en los mensajes", catch_up: "Revisó las novedades", list_chats: "Vio la lista de chats", get_context: "Leyó el contexto de un mensaje", transcribe: "Pidió una transcripción", status: "Consultó el estado" };

function ActivitySheet({ onClose }) {
  const [rows, setRows] = useState(null);
  useEffect(() => { call("activity").then((r) => setRows(r ?? [])); }, []);
  return (
    <Sheet title="Actividad de la IA" onClose={onClose} wide>
      {rows?.length === 0 && <p className="lead">Ninguna IA ha leído tus chats todavía. Cuando conectes una, aquí verás cada consulta que haga.</p>}
      {rows?.length > 0 && (
        <table className="activity">
          <tbody>
            {rows.map((r, i) => (
              <tr key={i}>
                <td className="muted">{listTime(r.ts)} {daysAgo(r.ts) > 0 ? fmtTime.format(new Date(r.ts * 1000)) : ""}</td>
                <td><strong>{r.client || "Cliente MCP"}</strong></td>
                <td>{toolLabel[r.tool] ?? r.tool}{r.chat ? `: ${r.chat}` : ""}</td>
                <td className="muted num">{r.n > 0 ? `${r.n} mensajes` : ""}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </Sheet>
  );
}

// ── Bienvenida ────────────────────────────────────────────────────────────

function Welcome({ ov, onLink, onImport }) {
  const waiting = ov.connection === "waiting_scan" && ov.qr_svg;
  const starting = ov.connection === "connecting";
  return (
    <main className="welcome" data-tauri-drag-region>
      <div className="welcome-card">
        <div className="welcome-copy">
          <h1>Tus chats de WhatsApp, al alcance de tu IA</h1>
          <p className="lead">Colibrí guarda tus mensajes en este equipo y convierte las notas de voz en texto, para que la IA que tú elijas pueda leerlos. Solo lee: no envía mensajes ni marca nada como leído.</p>
          <ol className="steps">
            <li>Abre WhatsApp en tu teléfono.</li>
            <li>Entra en Ajustes y luego en Dispositivos vinculados.</li>
            <li>Toca Vincular un dispositivo y apunta al código.</li>
          </ol>
          <p className="hint">Colibrí usa una conexión no oficial, igual que otras apps de terceros. WhatsApp no la autoriza y podría suspender una cuenta por usarla.</p>
          <button className="link" onClick={onImport}>Prefiero importar un chat exportado</button>
          <p className="credit">Colibrí {ov.version}, creado por {ov.author}</p>
        </div>
        <div className="qr-panel">
          {waiting ? (
            <div className="qr" dangerouslySetInnerHTML={{ __html: ov.qr_svg }} />
          ) : (
            <div className="qr placeholder"><Icon name="phone" size={44} /></div>
          )}
          {waiting ? (
            <p className="qr-caption">Esperando a que escanees el código…</p>
          ) : (
            <button className="btn primary large" onClick={onLink} disabled={starting}>{starting ? "Preparando el código…" : "Vincular WhatsApp"}</button>
          )}
        </div>
      </div>
    </main>
  );
}

// ── App ───────────────────────────────────────────────────────────────────

const connLabel = { connected: "Sincronizado con WhatsApp", connecting: "Conectando…", waiting_scan: "Esperando el código", offline: "Sin conexión", needs_link: "WhatsApp sin vincular" };

export default function App() {
  const [ov, setOv] = useState(null);
  const [chats, setChats] = useState([]);
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState([]);
  const [selected, setSelected] = useState(null);
  const [focusPk, setFocusPk] = useState(null);
  const [sheet, setSheet] = useState(null);
  const [version, setVersion] = useState(0);
  const [toast, setToast] = useState(null);
  const queryRef = useRef("");
  queryRef.current = query;

  const refresh = useCallback(async () => {
    const [o, c] = await Promise.all([call("overview"), call("list_chats", { query: queryRef.current || null })]);
    setOv(o);
    setChats(c ?? []);
  }, []);

  useEffect(() => {
    refresh();
    let timer;
    const stop = onEvent(() => {
      clearTimeout(timer);
      timer = setTimeout(() => { refresh(); setVersion((v) => v + 1); }, 250);
    });
    const poll = setInterval(refresh, 8000);
    return () => { clearInterval(poll); clearTimeout(timer); stop.then((off) => off()); };
  }, [refresh]);

  useEffect(() => {
    const t = setTimeout(async () => {
      setChats((await call("list_chats", { query: query || null })) ?? []);
      setHits(query.trim().length >= 3 ? (await call("search_messages", { query })) ?? [] : []);
    }, 140);
    return () => clearTimeout(t);
  }, [query]);

  const say = (text) => { setToast(text); setTimeout(() => setToast(null), 4200); };

  // Sin aviso rápido, un borrador nuevo abre solo la hoja de revisión.
  const seenDrafts = useRef(0);
  useEffect(() => {
    const n = ov?.pending_drafts ?? 0;
    if (n > seenDrafts.current && ov?.send_mode === "window") setSheet("drafts");
    seenDrafts.current = n;
  }, [ov?.pending_drafts, ov?.send_mode]);

  const importChat = async () => {
    const file = await pickChatFile();
    if (!file) return;
    try {
      say(await call("import_chat", { path: file, me: null }));
      refresh();
    } catch (e) {
      say(`No se pudo importar: ${e}`);
    }
  };

  const toggle = async (chat, allowed) => {
    setChats((cur) => cur.map((c) => (c.jid === chat.jid ? { ...c, allowed } : c)));
    await call("set_allowed", { jid: chat.jid, allowed });
  };

  if (!ov) return <div className="boot" data-tauri-drag-region />;

  const current = chats.find((c) => c.jid === selected) ?? null;
  const empty = chats.length === 0 && !query;

  if (empty && (!ov.linked || ov.connection === "waiting_scan")) {
    return (
      <>
        <Welcome ov={ov} onLink={() => call("start_link").then(refresh)} onImport={importChat} />
        {toast && <div className="toast" role="status">{toast}</div>}
      </>
    );
  }

  return (
    <div className={`app${ov.pending_drafts > 0 ? " has-drafts" : ""}`}>
      <aside className="sidebar">
        <header className="sidebar-head" data-tauri-drag-region>
          <button className="icon-btn" title="Importar un chat exportado" aria-label="Importar un chat exportado" onClick={importChat}><Icon name="plus" size={18} /></button>
        </header>
        <div className="search">
          <Icon name="search" size={14} />
          <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Buscar" aria-label="Buscar chats y mensajes" spellCheck={false} />
        </div>
        <nav className="chat-list" aria-label="Chats">
          {chats.map((c) => (
            <button key={c.jid} className={`chat${c.jid === selected ? " selected" : ""}`} onClick={() => { setSelected(c.jid); setFocusPk(null); }}>
              <Avatar name={c.name} group={c.is_group} />
              <span className="chat-main">
                <span className="chat-top">
                  <span className="chat-name">{c.name}</span>
                  <span className="chat-time">{listTime(c.last_ts)}</span>
                </span>
                <span className="chat-bottom">
                  <span className="chat-preview">{previewText(c.preview)}</span>
                  {!c.allowed && <span className="hidden-mark" title="Oculto para la IA"><Icon name="eyeOff" size={14} /></span>}
                  {c.unread > 0 && <span className="badge">{c.unread > 99 ? "99+" : c.unread}</span>}
                </span>
              </span>
            </button>
          ))}
          {hits.length > 0 && <h2 className="list-title">Mensajes</h2>}
          {hits.map((m) => (
            <button key={`h${m.pk}`} className="chat hit" onClick={() => { setSelected(m.chat_jid); setFocusPk(m.pk); }}>
              <span className="chat-main">
                <span className="chat-top">
                  <span className="chat-name">{m.chat_name}</span>
                  <span className="chat-time">{listTime(m.ts)}</span>
                </span>
                <span className="chat-preview two">{previewText(m)}</span>
              </span>
            </button>
          ))}
          {chats.length === 0 && hits.length === 0 && <p className="list-empty">Nada coincide con «{query}».</p>}
          {empty && ov.linked && <p className="list-empty">Sincronizando tu historial. Los chats irán apareciendo en unos minutos.</p>}
        </nav>
        {ov.update && (
          <div className="update" role="status">
            <div className="update-text">
              <strong>{ov.updating ? "Actualizando Colibrí…" : `Colibrí ${ov.update.version} está disponible`}</strong>
              <span>{ov.update_error ? `No se pudo instalar: ${ov.update_error}` : ov.updating ? "Se reiniciará sola al terminar." : "Tus chats y tu vinculación se conservan."}</span>
            </div>
            {!ov.updating && <button className="btn primary" onClick={() => { call("install_update"); setTimeout(refresh, 300); }}>Actualizar</button>}
          </div>
        )}
        <footer className="sidebar-foot">
          <span className={`dot ${ov.connection === "connected" ? "on" : ov.connection === "offline" || ov.connection === "needs_link" ? "off" : "idle"}`} />
          <button className="foot-label foot-btn" onClick={() => setSheet("whatsapp")} title="Ajustes de WhatsApp">{connLabel[ov.connection]}</button>
          {ov.connection === "needs_link" && <button className="link" onClick={() => call("start_link").then(refresh)}>Vincular</button>}
        </footer>
      </aside>

      {current ? (
        <Conversation key={current.jid} chat={current} focusPk={focusPk} version={version} onToggle={toggle} />
      ) : (
        <section className="conversation blank">
          <header className="toolbar" data-tauri-drag-region />
          <div className="blank-body">
            <h1>Elige un chat para leerlo</h1>
            <p>{ov.stats.messages.toLocaleString("es")} mensajes de {ov.stats.chats.toLocaleString("es")} chats guardados en este equipo.</p>
          </div>
        </section>
      )}

      <div className="global-actions">
        {ov.pending_drafts > 0 && (
          <button className="btn attention" onClick={() => setSheet("drafts")}>{ov.pending_drafts === 1 ? "1 mensaje por aprobar" : `${ov.pending_drafts} mensajes por aprobar`}</button>
        )}
        <button className="icon-btn" title="Actividad de la IA" aria-label="Actividad de la IA" onClick={() => setSheet("activity")}><Icon name="clock" size={18} /></button>
        <button className="btn tinted" onClick={() => setSheet("connect")}>
          {ov.connected_apps.length === 0 ? "Conectar una IA" : (
            <><span className="dot on" aria-hidden="true" />{ov.connected_apps.length === 1 ? `Conectada con ${ov.connected_apps[0]}` : `${ov.connected_apps.length} IA conectadas`}</>
          )}
        </button>
      </div>

      {sheet === "connect" && (
        <ConnectSheet
          ov={ov}
          onClose={() => setSheet(null)}
          onDownload={() => call("download_model").then(refresh)}
          onPermission={(what, on) => call("set_permission", { what, on }).then(refresh)}
          onSendMode={(mode) => call("set_send_mode", { mode }).then(refresh)}
          onApps={refresh}
        />
      )}
      {sheet === "drafts" && <DraftsSheet onClose={() => { setSheet(null); refresh(); }} onChanged={(text) => { say(text); refresh(); }} />}
      {sheet === "activity" && <ActivitySheet onClose={() => setSheet(null)} />}
      {sheet === "whatsapp" && (
        <WhatsAppSheet
          ov={ov}
          onClose={() => setSheet(null)}
          onLink={() => { setSheet(null); call("start_link").then(refresh); }}
          onUnlinked={(text) => { setSheet(null); setSelected(null); say(text); refresh(); }}
        />
      )}
      {toast && <div className="toast" role="status">{toast}</div>}
    </div>
  );
}
