// Puente con el motor en Rust. Fuera de la app (vista previa en el navegador)
// responde con datos de ejemplo para poder diseñar sin WhatsApp.

const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export async function call(cmd, args) {
  if (inTauri) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke(cmd, args);
  }
  return mock(cmd, args ?? {});
}

export async function onEvent(fn) {
  if (!inTauri) return () => {};
  const { listen } = await import("@tauri-apps/api/event");
  return listen("colibri", (e) => fn(e.payload));
}

export async function pickChatFile() {
  if (!inTauri) return null;
  const { open } = await import("@tauri-apps/plugin-dialog");
  return open({ multiple: false, filters: [{ name: "Chat exportado de WhatsApp", extensions: ["zip", "txt"] }] });
}

// ── Datos de ejemplo ────────────────────────────────────────────────────

const now = Math.floor(Date.now() / 1000);
const h = 3600;
const demoState = new URLSearchParams(location.search).get("estado") ?? "connected";

const demoChats = [
  { jid: "a", name: "Andrea Paz", is_group: false, last_ts: now - 0.4 * h, unread: 2, allowed: true, n_messages: 412 },
  { jid: "f", name: "Familia", is_group: true, last_ts: now - 3 * h, unread: 5, allowed: true, n_messages: 2310 },
  { jid: "o", name: "Oficina — Proyecto Kennedy", is_group: true, last_ts: now - 20 * h, unread: 0, allowed: true, n_messages: 987 },
  { jid: "m", name: "Mamá", is_group: false, last_ts: now - 28 * h, unread: 0, allowed: true, n_messages: 1540 },
  { jid: "d", name: "Dr. Ramírez", is_group: false, last_ts: now - 3 * 24 * h, unread: 0, allowed: false, n_messages: 36 },
  { jid: "c", name: "Carlos Vera", is_group: false, last_ts: now - 9 * 24 * h, unread: 0, allowed: true, n_messages: 120 },
];

const msg = (pk, chat, sender, from_me, ago, kind, text, extra = {}) => ({
  pk, chat_jid: chat.jid, chat_name: chat.name, is_group: chat.is_group, sender, from_me,
  ts: now - ago * h, kind, text, duration_s: null, media_state: null, transcript: null,
  edited: false, quoted_pk: null, quoted_kind: null, quoted_text: null, reactions: [], ...extra,
});

const demoMsgs = {
  a: [
    msg(1, demoChats[0], "Andrea Paz", false, 30, "text", "Hola! ¿cómo vas con lo del consultorio?"),
    msg(2, demoChats[0], "", true, 29.9, "text", "Bien, ya casi. Mañana te confirmo"),
    msg(3, demoChats[0], "Andrea Paz", false, 5, "text", "¿mañana a las 9 entonces?"),
    msg(4, demoChats[0], "Andrea Paz", false, 4.9, "audio", null, {
      duration_s: 48, media_state: "transcribed",
      transcript: "Oye, mejor nos vemos a las diez porque tengo que dejar a la niña en la escuela. La dirección del consultorio es avenida Kennedy doscientos quince.",
    }),
    msg(5, demoChats[0], "", true, 4.8, "text", "Dale, a las 10.\nLlevo los papeles", {
      quoted_pk: 4, quoted_kind: "audio", quoted_text: "Oye, mejor nos vemos a las diez porque tengo que dejar a la niña en la escuela.",
      edited: true, reactions: [{ emoji: "👍", who: "Andrea Paz", from_me: false }],
    }),
    msg(6, demoChats[0], "Andrea Paz", false, 0.5, "image", "El plano del segundo piso"),
    msg(7, demoChats[0], "Andrea Paz", false, 0.4, "audio", null, { duration_s: 12, media_state: "downloaded" }),
  ],
  f: [
    msg(20, demoChats[1], "Mamá", false, 6, "text", "Mijo no te olvides del almuerzo del domingo"),
    msg(21, demoChats[1], "Tío Raúl", false, 5.5, "text", "Yo llevo el postre", {
      reactions: [{ emoji: "❤️", who: "Mamá", from_me: false }, { emoji: "❤️", who: "Tú", from_me: true }, { emoji: "😂", who: "Prima Sofi", from_me: false }],
    }),
    msg(24, demoChats[1], "Prima Sofi", false, 5.2, "deleted", null),
    msg(22, demoChats[1], "", true, 5, "text", "Listo, ahí estaré"),
    msg(23, demoChats[1], "Prima Sofi", false, 3, "audio", null, { duration_s: 95, media_state: "pending" }),
  ],
};

const demoPerms = { send: true, images: false, mode: "quick" };
let demoDrafts = demoState === "borrador"
  ? [{ id: 7, chat_jid: "a", chat_name: "Andrea Paz", text: "Hola Andrea, confirmo: nos vemos mañana a las 10 en el consultorio. Llevo los papeles.", client: "Claude", state: "draft", created_ts: now - 20, error: null }]
  : [];

const demoApps = [
  { id: "claude", name: "Claude", after: "Cierra Claude por completo y vuelve a abrirlo.", installed: true, connected: false },
  { id: "cursor", name: "Cursor", after: "Cierra Cursor y vuelve a abrirlo.", installed: true, connected: true },
  { id: "lmstudio", name: "LM Studio", after: "Cierra LM Studio y vuelve a abrirlo. Con un modelo local, nada sale de tu equipo.", installed: false, connected: false },
];

function mock(cmd, args) {
  switch (cmd) {
    case "overview":
      return {
        version: "0.2.0", author: "Anthony Chilán",
        connection: demoState,
        linked: demoState !== "needs_link" && demoState !== "waiting_scan",
        qr_svg: demoState === "waiting_scan" ? demoQr() : null,
        stats: { chats: 6, messages: 5405, audios: 214, transcribed: 190, to_download: 3, to_transcribe: 21, failed: 0 },
        whisper_compiled: true, ffmpeg: true, model: "large-v3-turbo-q5_0", model_present: demoState !== "sin_modelo",
        downloading_model: false, model_error: null,
        mcp_config: JSON.stringify({ mcpServers: { colibri: { command: "/Applications/Colibrí.app/Contents/MacOS/colibri-app", args: ["mcp"] } } }, null, 2),
        data_dir: "~/Library/Application Support/colibri",
        allow_send: demoPerms.send, allow_images: demoPerms.images, send_mode: demoPerms.mode, connected_apps: demoApps.filter((a) => a.connected).map((a) => a.name),
        update: demoState === "actualizacion" ? { version: "0.3.0", notes: null } : null, updating: false, update_error: null, pending_drafts: demoDrafts.length,
      };
    case "list_chats": {
      if (demoState === "needs_link" || demoState === "waiting_scan") return [];
      const q = (args.query ?? "").toLowerCase();
      return demoChats
        .filter((c) => c.name.toLowerCase().includes(q))
        .map((c) => ({ ...c, preview: (demoMsgs[c.jid] ?? []).at(-1) ?? msg(99, c, c.name, false, 30, "text", "Nos vemos el jueves entonces") }));
    }
    case "read_messages":
      return demoMsgs[args.jid] ?? [];
    case "search_messages": {
      const q = args.query.toLowerCase();
      return Object.values(demoMsgs).flat().filter((m) => ((m.text ?? "") + (m.transcript ?? "")).toLowerCase().includes(q));
    }
    case "drafts":
      return demoDrafts;
    case "decide_draft":
      demoDrafts = demoDrafts.filter((d) => d.id !== args.id);
      return true;
    case "set_send_mode":
      demoPerms.mode = args.mode;
      return null;
    case "set_permission":
      demoPerms[args.what] = args.on;
      return null;
    case "unlink_whatsapp":
      return "Equipo desvinculado de WhatsApp.";
    case "ai_apps":
      return demoApps;
    case "connect_ai":
    case "disconnect_ai": {
      const app = demoApps.find((a) => a.id === args.id);
      app.connected = cmd === "connect_ai";
      return { ...app };
    }
    case "activity":
      return [
        { ts: now - 120, client: "claude-desktop", tool: "read_chat", chat: "Andrea Paz", n: 50 },
        { ts: now - 130, client: "claude-desktop", tool: "catch_up", chat: null, n: 37 },
        { ts: now - 2 * h, client: "cursor", tool: "search_messages", chat: null, n: 4 },
      ];
    default:
      return null;
  }
}

function demoQr() {
  let cells = "";
  for (let y = 0; y < 29; y++) for (let x = 0; x < 29; x++) if ((x * 7 + y * 13 + ((x * y) % 5)) % 3 === 0) cells += `<rect x="${x}" y="${y}" width="1" height="1"/>`;
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-2 -2 33 33"><rect x="-2" y="-2" width="33" height="33" fill="#fff"/><g fill="#111">${cells}</g></svg>`;
}
