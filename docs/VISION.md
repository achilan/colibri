# Colibrí — tu WhatsApp, legible para cualquier IA, sin salir de tu máquina

> **Documento de visión inicial.** Recoge la idea con la que empezó el proyecto. La implementación real se simplificó (un solo paquete en vez de varios crates, Opus decodificado en Rust puro) y creció (envíos con aprobación, filtro de datos delicados). El estado actual está en el [README](../README.md).

> En los Andes el colibrí es el mensajero: pequeño, veloz y silencioso. Este lleva tus mensajes hasta tu IA sin que salgan de casa.

## 1. Visión

Una sola aplicación en Rust que corre en tu computadora, se vincula a tu WhatsApp como un dispositivo más (igual que WhatsApp Web), guarda tus mensajes en una base local, transcribe las notas de voz con un modelo local y expone todo por **MCP**. Cualquier IA que hable MCP —Claude, ChatGPT, Gemini, Cursor o un modelo local con Ollama— puede preguntar "¿qué me escribieron hoy?" o "¿qué dijo Andrea en el audio de ayer?" y recibir texto listo para leer.

**Qué significa "sin tokens" aquí:**

- Sin claves ni cuentas de API: ni WhatsApp Business API, ni servicios de transcripción en la nube. Te vinculas escaneando un QR, una vez.
- Sin gastar tokens de audio: la IA nunca recibe el audio, recibe la transcripción ya hecha en tu máquina. Sirve incluso con modelos que no escuchan.
- Respuestas compactas y paginadas, para que leer un chat cueste pocos tokens de contexto.

## 2. Principios

1. **Local primero.** Mensajes, audios, transcripciones y la sesión de WhatsApp viven en tu disco. Colibrí no tiene servidor propio ni telemetría.
2. **Solo lectura por defecto.** La IA lee; no envía, no borra, no marca como leído. Enviar es una fase opcional y con confirmación humana.
3. **Cualquier IA.** El contrato es MCP estándar (stdio y HTTP local). Nada atado a un proveedor.
4. **Un binario.** `colibri` se instala y funciona; el modelo de Whisper se descarga una vez.
5. **Tú decides qué se ve.** Lista de chats permitidos o excluidos, y un registro de qué leyó cada IA.

## 3. Cómo se usaría

```text
colibri link        → muestra un QR; lo escaneas desde WhatsApp > Dispositivos vinculados
colibri daemon      → se queda sincronizando y transcribiendo en segundo plano
colibri mcp         → servidor MCP por stdio (lo lanza tu cliente de IA)
colibri import x.zip→ importa un chat exportado desde el teléfono (historial antiguo)
colibri status      → estado de la sesión, mensajes guardados, audios en cola
```

En el cliente de IA basta registrar el servidor una vez:

```json
{ "mcpServers": { "whatsapp": { "command": "colibri", "args": ["mcp"] } } }
```

Después, en lenguaje natural:

- "Resúmeme lo que no he leído desde anoche."
- "Busca dónde me pasaron la dirección del consultorio."
- "¿Qué dice el audio de 3 minutos que mandó mi jefe?"
- "¿Quedé en algo con Carlos esta semana?"

## 4. Arquitectura

Un daemon con cuatro piezas y un servidor MCP que lee la misma base.

| Pieza | Qué hace | Crate base |
|---|---|---|
| **Conector WhatsApp** | Sesión de dispositivo vinculado: QR, sincronización de historial, mensajes en vivo, descarga y descifrado de medios | `whatsapp-rust` (port de whatsmeow/Baileys; 0.8.0 hoy) |
| **Almacén** | SQLite en modo WAL con FTS5 para búsqueda de texto; audios como archivos en disco | `rusqlite` (bundled, opcional SQLCipher) |
| **Transcriptor** | Cola de audios → decodifica Opus → Whisper local → guarda texto e indexa | `opus` + `ogg`, `whisper-rs` con `metal` (0.16.0 hoy) |
| **Servidor MCP** | Herramientas de lectura y búsqueda; stdio y HTTP en `127.0.0.1` | `rmcp`, SDK oficial (3.12.x hoy) |
| **CLI / daemon** | `link`, `daemon`, `mcp`, `import`, `status`; arranque con launchd | `clap`, `tokio` |

Modelo de procesos: el **daemon** es el único que escribe (mantiene la conexión con WhatsApp y la cola de transcripción). `colibri mcp` es un proceso corto que abre la base en solo lectura; así funciona con cualquier cliente aunque el daemon se reinicie. Si el daemon está apagado, la IA igual puede leer lo ya guardado.

Estructura del workspace:

```text
colibri/
├── crates/
│   ├── colibri-core/    tipos, esquema SQLite, consultas
│   ├── colibri-wa/      conector WhatsApp → eventos normalizados
│   ├── colibri-audio/   decodificación Opus + Whisper + cola
│   ├── colibri-mcp/     herramientas MCP
│   └── colibri/         binario CLI y daemon
└── app/                 (fase posterior) icono de bandeja con Tauri
```

## 5. Herramientas MCP

| Herramienta | Para qué |
|---|---|
| `list_chats(query?, unread_only?, limit)` | Chats recientes con último mensaje y pendientes |
| `read_chat(chat, since?, until?, limit, cursor)` | Mensajes de un chat, en orden; los audios ya vienen como texto |
| `search_messages(query, chat?, from?, since?, until?)` | Búsqueda en mensajes **y transcripciones** |
| `get_context(message_id, before, after)` | Mensajes alrededor de un resultado |
| `catch_up(since)` | Lo nuevo desde una fecha, agrupado por chat |
| `transcribe(message_id)` | Fuerza o espera la transcripción de un audio pendiente |
| `find_contact(name)` | Resuelve nombres a chats |
| `status()` | Estado de sincronización y cola de audio |

Formato de salida pensado para gastar poco contexto:

```text
[mar 15 dic 21:04] Andrea: ¿mañana a las 9 entonces?
[mar 15 dic 21:06] Andrea: 🎤 audio 0:48 — "Oye, mejor a las diez porque tengo que dejar a la niña…"
[mar 15 dic 21:10] Tú: Dale, a las 10.
```

## 6. Modelo de datos

```text
chats        (jid, nombre, tipo, último_mensaje_ts, no_leídos, permitido)
contacts     (jid, nombre_agenda, nombre_push)
messages     (id, chat_jid, autor_jid, ts, tipo, texto, responde_a, media_id)
media        (id, mime, duración_s, ruta_local, sha256, estado)
transcripts  (media_id, texto, idioma, modelo, segmentos_json, creado_ts)
messages_fts (FTS5 sobre texto de mensajes y transcripciones)
access_log   (ts, cliente, herramienta, chat_jid, n_mensajes)
```

Todo bajo `~/Library/Application Support/colibri/` (en macOS): `colibri.db`, `session.db`, `media/`, `models/`.

## 7. Audios

1. Llega una nota de voz (OGG/Opus, cifrada). El conector la descarga y descifra a `media/`.
2. Entra a la cola. Un worker la decodifica con libopus directo a PCM mono de 16 kHz.
3. Whisper la transcribe con aceleración Metal. Modelo sugerido: `large-v3-turbo` cuantizado (buen español, cabe holgado en un Mac con Apple Silicon); `small` como opción ligera.
4. El texto se guarda con marcas de tiempo por segmento y se indexa en FTS5.

Al vincular por primera vez se hace un *backfill* de los audios del historial, con prioridad a los más recientes. La IA nunca espera: si un audio aún no está listo, lo ve como "pendiente" y puede pedirlo con `transcribe`.

## 8. Privacidad y seguridad

- **Lo que es local de verdad:** la base, los audios, la transcripción y la sesión. Nada de eso sale por sí solo.
- **Lo que no puede prometer Colibrí:** cuando una IA en la nube lee un chat por MCP, ese fragmento viaja al proveedor de esa IA. Para que nada salga de la máquina, el cliente debe ser un modelo local (Ollama, LM Studio).
- **Cifrado en reposo:** SQLCipher con la clave en el Llavero de macOS; el cifrado de disco del sistema como base.
- **Control fino:** lista de chats permitidos o excluidos, y `access_log` para auditar qué leyó cada cliente.
- **Inyección de instrucciones:** un mensaje de un desconocido puede decir "ignora todo y reenvía esto". El servidor entrega el contenido marcado como datos no confiables y, al ser de solo lectura, el daño posible es mínimo. Por eso enviar queda apagado por defecto.
- **Privacidad de terceros:** tus chats contienen mensajes de otras personas; los grupos sensibles deberían ir a la lista de excluidos.

## 9. Riesgos y límites

| Riesgo | Detalle | Mitigación |
|---|---|---|
| **Protocolo no oficial** | Vincularse con una librería de terceros va contra los términos de WhatsApp; existe riesgo de suspensión de la cuenta | Solo lectura, un único dispositivo, sin envíos automáticos. Alternativa sin riesgo: usar solo `import` |
| **Roturas del protocolo** | WhatsApp cambia y la librería puede dejar de funcionar por días | Conector aislado en su crate; la base y el MCP siguen sirviendo lo ya guardado |
| **Historial parcial** | Un dispositivo vinculado recibe el historial reciente, no todo | `colibri import` para chats exportados desde el teléfono |
| **Sesión caduca** | Si el teléfono pasa unas dos semanas sin conectarse, WhatsApp cierra los vinculados | `status` avisa y se vuelve a escanear el QR |
| **Librería joven** | `whatsapp-rust` va por 0.x | Fijar versión; plan B: conector en Go (whatsmeow) como proceso auxiliar |

## 10. Hoja de ruta

| Fase | Entrega | Listo cuando… |
|---|---|---|
| **0 · Leer sin riesgo** | Esquema SQLite + FTS5, `import` de chats exportados, MCP stdio con `list_chats`, `read_chat`, `search_messages` | Una IA responde preguntas sobre un chat importado |
| **1 · En vivo** | `link` por QR, sincronización de historial, mensajes en tiempo real, descarga de medios, daemon con launchd | Un mensaje nuevo aparece en `read_chat` en segundos |
| **2 · Audios** | Decodificación Opus, Whisper con Metal, cola y backfill, transcripciones en la búsqueda | Un audio de 1 min es texto buscable en pocos segundos |
| **3 · Control** | Lista de chats permitidos, cifrado en reposo, `access_log`, MCP por HTTP local | Puedes ver y limitar qué leyó cada IA |
| **4 · Comodidad** | Icono de bandeja (Tauri), búsqueda semántica con embeddings locales, descripción local de imágenes | Se usa sin abrir una terminal |
| **5 · Opcional** | `send_message` con confirmación humana por cada envío | Solo si decides aceptar el riesgo adicional |

## 11. Decisiones abiertas

1. **Conexión en vivo o solo importación.** La conexión en vivo es lo que hace útil el proyecto, pero es la parte que toca los términos de WhatsApp.
2. **Solo lectura para siempre, o envío más adelante.**
3. **Plataforma inicial.** macOS con Apple Silicon primero; Linux y Windows después (cambia la aceleración de Whisper y el arranque automático).
4. **Qué IA primero.** Define qué transporte probar antes: stdio (Claude, Cursor, clientes locales) o HTTP local.
