# Colibrí

Tu WhatsApp, legible para cualquier IA por MCP, sin salir de tu equipo.

Colibrí se vincula a tu WhatsApp como un dispositivo más, guarda los mensajes en una base SQLite local, convierte las notas de voz en texto con Whisper y lo expone por MCP en modo de solo lectura. No envía mensajes, no marca nada como leído y no te muestra "en línea".

> Colibrí usa una librería no oficial (`whatsapp-rust`). WhatsApp no autoriza este tipo de conexión y podría suspender una cuenta por usarla. Si prefieres no asumir ese riesgo, usa solo la importación de chats exportados.

## Qué hay aquí

| Carpeta | Qué es |
|---|---|
| `src/` | El motor: almacén, importador, conector de WhatsApp, audios y servidor MCP. También la línea de comandos `colibri`. |
| `app/` | La app de escritorio (Tauri + React) para Mac y Windows. |

## La app de escritorio

```bash
cd app && npm install && npm run tauri build
```

El resultado queda en `target/release/bundle/` (`Colibrí.app` y `.dmg` en Mac; instalador `.exe` en Windows). Para desarrollar con recarga en vivo: `npm run tauri dev`.

Al abrirla por primera vez muestra un código QR: escanéalo desde WhatsApp > Dispositivos vinculados. Desde la app puedes leer tus chats, buscar, ocultar chats a la IA, ver qué ha leído cada IA y copiar la configuración para conectarla.

## La línea de comandos

```bash
cargo build --release
```

| Comando | Qué hace |
|---|---|
| `colibri link` | Muestra el QR en la terminal y empieza a sincronizar |
| `colibri daemon` | Mantiene la sincronización y transcribe los audios que llegan |
| `colibri mcp` | Servidor MCP por stdio (lo lanza tu cliente de IA) |
| `colibri import chat.zip --me "Tu Nombre"` | Importa un chat exportado desde el teléfono |
| `colibri status` | Qué hay guardado y qué falta |
| `colibri chats` · `read <chat>` · `search <texto>` | Consultas rápidas |
| `colibri block <chat>` · `allow <chat>` | Oculta o muestra un chat a la IA |
| `colibri model` · `colibri transcribe` | Descarga el modelo de Whisper y transcribe lo pendiente |
| `colibri log` | Qué ha leído cada cliente de IA |
| `colibri mcp-config` | Imprime la configuración para tu cliente de IA |

## Conectar una IA

Pega esto en la configuración MCP de tu cliente (la app lo muestra con la ruta correcta en "Conectar una IA"):

```json
{ "mcpServers": { "whatsapp": { "command": "/ruta/a/colibri", "args": ["mcp"] } } }
```

Herramientas disponibles: `list_chats`, `read_chat`, `search_messages`, `get_context`, `catch_up`, `transcribe` y `status`.

Lo que una IA en la nube lea de tus chats viaja a su proveedor. Con un modelo local (Ollama, LM Studio), nada sale del equipo.

## Notas de voz

La transcripción es opcional y se compila aparte porque necesita `cmake`:

```bash
cargo build --release --features whisper
```

Para la app de escritorio: `npm run tauri build -- --features whisper`.

Después descarga el modelo una vez con `colibri model` o desde "Conectar una IA" en la app (unos 570 MB) y asegúrate de tener `ffmpeg` instalado. En Mac usa la GPU (Metal).

## Dónde están tus datos

En una sola carpeta privada: `~/Library/Application Support/colibri` en Mac, `%APPDATA%\colibri` en Windows (o la que indiques con `COLIBRI_HOME`). Contiene `colibri.db` (mensajes), `session.db` (la sesión de WhatsApp), `media/` (audios) y `models/`. Para desvincular del todo, elimina el dispositivo desde tu teléfono y borra esa carpeta.

## Límites conocidos

- No se guardan reacciones, ediciones ni mensajes borrados; las fotos y videos se registran sin su contenido.
- El historial que entrega WhatsApp al vincular es parcial; lo más antiguo se completa importando chats exportados.
- Los audios del historial se descargan solo si son de los últimos 30 días (`--audio-days`).
- La versión para Windows comparte todo el código pero todavía no se ha probado en un equipo con Windows.
