<div align="center">

<img src="docs/img/icono.png" width="112" alt="Icono de Colibrí">

# Colibrí

**Tus chats de WhatsApp, al alcance de tu IA, sin salir de tu equipo.**

Creado por [Anthony Chilán](https://github.com/achilan)

[![Licencia MIT](https://img.shields.io/badge/licencia-MIT-0a8376)](LICENSE)
[![macOS 12+](https://img.shields.io/badge/macOS-12%2B%20Apple%20Silicon-0a8376)](#instalar)
[![Hecho con Rust](https://img.shields.io/badge/hecho%20con-Rust%20%2B%20Tauri-0a8376)](#cómo-funciona)
[![MCP](https://img.shields.io/badge/protocolo-MCP-0a8376)](https://modelcontextprotocol.io)

### [Descargar para Mac](https://github.com/achilan/colibri/releases/latest/download/Colibri-mac-apple-silicon.dmg)

<sub>Apple Silicon (M1 o posterior) · macOS 12 o posterior · [todas las versiones](https://github.com/achilan/colibri/releases)</sub>

<br>

<img src="docs/img/chat.jpg" width="760" alt="Colibrí mostrando un chat con una nota de voz ya transcrita">

</div>

<details>
<summary><b>English</b></summary>

<br>

Colibrí is a local-first desktop app that makes your WhatsApp chats readable by any AI assistant through the [Model Context Protocol](https://modelcontextprotocol.io). It links to your account as a companion device, stores messages in a local SQLite database, transcribes voice notes on-device with Whisper, and exposes everything through an MCP server.

It is read-only by default. The AI can draft a message, but nothing is sent until you approve it. Card numbers, passwords and verification codes are redacted before any text reaches the AI.

Built with Rust, Tauri and React. The interface is currently in Spanish. Colibrí relies on an unofficial WhatsApp library; using it may violate WhatsApp's Terms of Service.

</details>

## Qué hace

Pregúntale a tu IA "¿qué me escribieron hoy?", "¿qué decía el audio de mi jefe?" o "¿dónde me pasaron la dirección del consultorio?" y que responda leyendo tus chats de verdad.

- **Se vincula como WhatsApp Web.** Escaneas un código QR una vez. Sin claves de API ni cuenta Business.
- **Todo se guarda en tu equipo.** Mensajes e historial viven en una base SQLite local. No hay servidor de Colibrí ni telemetría.
- **Las notas de voz se vuelven texto.** Whisper las transcribe en tu equipo, así que la IA las lee y puedes buscarlas por su contenido.
- **Sirve a cualquier IA.** Claude, Cursor, LM Studio o cualquier cliente compatible con MCP. Se conecta con un botón.
- **No deja rastro.** No marca nada como leído y no te muestra "en línea".
- **Sigue al chat real.** Si alguien corrige un mensaje, la IA lee la versión nueva. Si lo elimina, se borra también de tu equipo, con su audio y su transcripción. Las reacciones y las respuestas a otro mensaje se conservan.
- **Tú mandas.** Ocultas chats a la IA, ves cada consulta que hace y apruebas cada mensaje antes de que salga.

## Privacidad

Colibrí está pensado para que la IA vea lo justo.

| Protección | Cómo funciona |
|---|---|
| **Datos locales** | La base de datos, los audios, el modelo de transcripción y la sesión de WhatsApp están en una carpeta privada de tu equipo. |
| **Filtro de datos delicados** | Antes de entregar un mensaje o una transcripción a la IA, los números de tarjeta, códigos de seguridad, contraseñas y códigos de verificación se sustituyen por `[oculto]`. |
| **Chats ocultos** | Con un interruptor, un chat deja de existir para la IA: no lo lee, no lo encuentra y no lo lista. |
| **Envíos bajo tu control** | Apagados por defecto. Al activarlos, Colibrí te muestra un aviso con el mensaje y sale solo cuando pulsas Enviar. Puedes elegir revisarlos en la ventana o, bajo tu responsabilidad, el envío directo. |
| **Fotos a petición** | La IA pide una foto concreta y solo si lo permites. Apagado por defecto. |
| **Registro de actividad** | Cada consulta de cada app de IA queda anotada y la puedes revisar. |
| **Defensa ante instrucciones ocultas** | Todo contenido de chat se entrega marcado como datos de terceros, no como instrucciones. |

Cuatro límites que conviene conocer:

- El **envío directo** quita la revisión de Colibrí: la única confirmación es la de tu app de IA. Si ahí eliges «permitir siempre», un mensaje malicioso que la IA lea podría hacerla escribir a tus contactos. Colibrí solo limita la cantidad (10 envíos cada 10 minutos).

- El filtro reconoce patrones. Una contraseña enviada sola, sin ninguna palabra que la delate, no se detecta. Para conversaciones delicadas, oculta el chat.
- Las fotos no pasan por el filtro: una imagen de una tarjeta se vería completa.
- Lo que una IA en la nube lea de tus chats viaja a su proveedor. Con un modelo local, nada sale de tu equipo.

<div align="center">
<img src="docs/img/conectar.jpg" width="640" alt="Pantalla Conectar una IA, con un botón por aplicación y los permisos de la IA">
</div>

## Instalar

1. [Descarga el DMG](https://github.com/achilan/colibri/releases/latest/download/Colibri-mac-apple-silicon.dmg) y arrastra Colibrí a Aplicaciones.
2. Ábrela. La primera vez macOS la bloquea porque la app no está firmada con una cuenta de desarrollador de Apple: ve a **Ajustes del Sistema > Privacidad y seguridad** y pulsa **Abrir igualmente**.
3. Pulsa **Vincular WhatsApp** y escanea el código desde tu teléfono: WhatsApp > Ajustes > Dispositivos vinculados.
4. En **Conectar una IA**, pulsa **Conectar** junto a tu app de IA y reiníciala. Desde ahí también descargas el modelo de transcripción (unos 570 MB, una sola vez).

Colibrí no pide permisos de micrófono, cámara, contactos ni pantalla. Al cerrar la ventana sigue sincronizando desde la barra de menús.

Para desvincular tu WhatsApp, pulsa el estado de conexión al pie de la barra lateral y elige **Desvincular WhatsApp**. Ahí mismo puedes borrar los chats guardados en el equipo.

Colibrí comprueba sola si hay una versión nueva y la instala cuando pulsas **Actualizar**. Cada versión va firmada y la app rechaza cualquier paquete que no lo esté. Tus chats y tu vinculación se conservan.

## Cómo funciona

```mermaid
flowchart LR
    WA[WhatsApp] -->|dispositivo vinculado| C[Conector]
    subgraph Tu equipo
        C --> DB[(SQLite + búsqueda)]
        DB <--> W[Whisper local]
        DB --> F[Filtro de datos delicados]
        F --> MCP[Servidor MCP]
    end
    MCP --> IA[Tu IA]
    IA -.->|borrador| A{Tú apruebas}
    A -.-> C
```

Un solo ejecutable hace de app de escritorio y, lanzado con el argumento `mcp`, de servidor MCP.

| Pieza | Tecnología |
|---|---|
| Conexión con WhatsApp | [`whatsapp-rust`](https://github.com/oxidezap/whatsapp-rust) |
| Almacén y búsqueda | SQLite con FTS5 (`rusqlite`) |
| Transcripción | [whisper.cpp](https://github.com/ggml-org/whisper.cpp) vía `whisper-rs`, con GPU en Mac |
| Decodificación de audio | [`opus-pure`](https://github.com/stephenberry/opus-pure), en Rust puro |
| Servidor MCP | [`rmcp`](https://github.com/modelcontextprotocol/rust-sdk), el SDK oficial |
| App de escritorio | [Tauri 2](https://tauri.app) + React |

### Herramientas MCP

| Herramienta | Qué hace |
|---|---|
| `list_chats` | Chats recientes, con mensajes sin leer |
| `read_chat` | Mensajes de un chat, con los audios ya transcritos |
| `search_messages` | Búsqueda en mensajes y transcripciones, sin distinguir tildes ni plurales; si nada coincide del todo, devuelve lo más parecido |
| `get_context` | Un mensaje con los que lo rodean |
| `catch_up` | Lo nuevo desde una fecha, agrupado por chat |
| `transcribe` | La transcripción de una nota de voz |
| `send_message` | Deja un borrador para que lo apruebes (requiere permiso) |
| `outbox_status` | Si un borrador se envió, se descartó o sigue esperando |
| `view_image` | Una foto concreta de un chat (requiere permiso) |
| `status` | Estado de la sincronización y de la cola de audios |

Cada herramienta declara si solo lee o si actúa. Todas son de solo lectura menos `send_message`, para que tu app de IA pueda leer sin interrumpirte y preguntarte siempre antes de enviar.

Para un cliente que Colibrí no conecte con un botón:

```json
{ "mcpServers": { "colibri": { "command": "/Applications/Colibrí.app/Contents/MacOS/colibri-app", "args": ["mcp"] } } }
```

## Compilar desde el código

Necesitas [Rust](https://rustup.rs), [Node.js](https://nodejs.org) y, para la transcripción, `cmake`.

```bash
git clone https://github.com/achilan/colibri.git
cd colibri/app
npm install
npm run tauri build -- --features whisper
```

El resultado queda en `target/release/bundle/`. Para desarrollar con recarga en vivo, `npm run tauri dev`.

### Línea de comandos

El motor también funciona sin interfaz (`cargo build --release --features whisper`):

| Comando | Qué hace |
|---|---|
| `colibri link` | Muestra el QR en la terminal y empieza a sincronizar |
| `colibri daemon` | Mantiene la sincronización y transcribe lo que llega |
| `colibri mcp` | Servidor MCP por stdio |
| `colibri import chat.zip --me "Tu Nombre"` | Importa un chat exportado desde el teléfono |
| `colibri connect [app]` | Conecta una app de IA; sin nombre, las lista |
| `colibri status` · `chats` · `read <chat>` · `search <texto>` | Consultas rápidas |
| `colibri block <chat>` · `allow <chat>` | Oculta o muestra un chat a la IA |
| `colibri unlink [--delete-data]` | Desvincula este equipo de WhatsApp y, si quieres, borra los chats guardados |
| `colibri outbox` · `approve <id>` · `reject <id>` | Borradores de la IA y tu decisión |
| `colibri permit send\|images on\|off` | Permisos de la IA |
| `colibri send-mode direct\|quick\|window` | Cómo se aprueban los envíos |
| `colibri model` · `transcribe` · `log` | Modelo de Whisper, cola de audios y registro de actividad |

Los datos viven en `~/Library/Application Support/colibri` (o donde indique `COLIBRI_HOME`).

## Estado del proyecto

Colibrí es joven. Esto es lo que está probado y lo que no:

| | Estado |
|---|---|
| macOS con Apple Silicon | Probado: vinculación, historial, mensajes en vivo, audios, envíos con aprobación |
| Mac con Intel | Sin compilar ni probar |
| Windows | El código es el mismo, pero aún no se ha compilado ni probado |
| Fotos por MCP | Implementado; falta probarlo con fotos reales |
| Aprobar envíos con un aviso del sistema | Probado en macOS; en Windows usa un diálogo nativo aún sin probar |
| Confirmación de envío dentro del chat de la IA | Solo si tu app de IA admite *elicitation*; Claude hoy no la declara y se usa el aviso |

Límites conocidos:

- Videos, documentos y stickers se registran sin su contenido.
- De un mensaje corregido se guarda solo la versión vigente. Vaciar o eliminar un chat entero en el teléfono no lo borra de Colibrí; eliminar mensajes sueltos sí.
- WhatsApp entrega un historial parcial al vincular. Lo más antiguo se completa importando chats exportados.
- Los audios del historial se descargan si son de los últimos 30 días.
- La base de datos no está cifrada por Colibrí: depende del cifrado de disco del sistema.
- La app no está firmada ni notarizada por Apple, de ahí el aviso al abrirla por primera vez.

## Aviso

Colibrí es un proyecto independiente. No está afiliado, respaldado ni autorizado por WhatsApp ni por Meta.

Se conecta mediante una librería no oficial. WhatsApp no permite este tipo de conexión en sus condiciones de uso y podría suspender una cuenta por usarla. Úsalo bajo tu propia responsabilidad y solo con tu propia cuenta. Si prefieres no asumir ese riesgo, puedes usar Colibrí únicamente con chats exportados.

Tus chats contienen mensajes de otras personas. Trátalos con el mismo cuidado con el que querrías que trataran los tuyos.

## Contribuir

Las contribuciones son bienvenidas. Lee la [guía para contribuir](CONTRIBUTING.md) y, si encuentras un fallo de seguridad o privacidad, avisa en privado como indica [SECURITY.md](SECURITY.md). Lo que más ayudaría ahora mismo:

- Compilar y probar en Windows y en Mac con Intel.
- Traducir la interfaz a otros idiomas.
- Cifrado de la base de datos en reposo.

La idea original del proyecto está en [docs/VISION.md](docs/VISION.md).

## Licencia

[MIT](LICENSE) © 2026 [Anthony Chilán](https://github.com/achilan).

Colibrí se apoya en el trabajo de [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust), [whisper.cpp](https://github.com/ggml-org/whisper.cpp), [Tauri](https://tauri.app), [opus-pure](https://github.com/stephenberry/opus-pure) y el [SDK de MCP para Rust](https://github.com/modelcontextprotocol/rust-sdk).
