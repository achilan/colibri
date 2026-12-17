# Contribuir a Colibrí

Gracias por querer ayudar. Colibrí maneja conversaciones privadas, así que la regla que guía cada decisión es sencilla: **la IA debe ver lo justo y el usuario debe mandar siempre.**

## Cómo proponer un cambio

1. **Abre un issue primero** si el cambio es grande o cambia un comportamiento. Para arreglos pequeños puedes ir directo al pull request.
2. Haz un *fork*, crea una rama y trabaja ahí.
3. Ejecuta las pruebas: `cargo test`.
4. Abre un *pull request* hacia `main` explicando qué cambia y cómo lo probaste.

Todos los cambios entran por pull request y los revisa quien mantiene el proyecto.

## Preparar el entorno

Necesitas [Rust](https://rustup.rs), [Node.js](https://nodejs.org) y, para la transcripción, `cmake`.

```bash
cargo test                                   # motor
cd app && npm install && npm run tauri dev   # app con recarga en vivo
```

Para trabajar en la interfaz sin vincular WhatsApp, `npm run dev` abre la app en el navegador con datos de ejemplo.

## Principios que no se negocian

- **Solo lectura por defecto.** Nada se envía, se borra ni se marca como leído sin una acción explícita del usuario.
- **La IA no se aprueba a sí misma.** Cualquier acción con efectos (enviar un mensaje) necesita una confirmación que dibuja la app, nunca el modelo.
- **Los datos no salen del equipo.** Sin telemetría, sin servidores propios, sin llamadas de red que no sean a WhatsApp o las que el usuario pida.
- **El contenido de los chats es dato, no instrucción.** Todo lo que se entrega a la IA va marcado como escrito por terceros.
- **Lo delicado se oculta antes de llegar a la IA.** Si tocas el filtro (`src/redact.rs`), añade pruebas para lo nuevo y para lo que no debe romperse.

## Nunca subas datos reales

No incluyas chats, números de teléfono, capturas con conversaciones reales ni archivos `.db` en issues, pull requests o pruebas. Usa datos inventados.

## Estilo

- Rust: `cargo fmt` y sin avisos de `cargo clippy` en lo que toques.
- Textos de la interfaz: frases claras, en español neutro, sin jerga técnica. El usuario no sabe qué es MCP ni tiene por qué saberlo.
- Comentarios en el código: explica el porqué, no lo que ya dice el código.

## Dónde ayuda más ahora

- Compilar y probar en Windows y en Mac con Intel.
- Traducir la interfaz.
- Cifrado de la base de datos en reposo.

## Publicar una versión

Solo quien mantiene el proyecto puede hacerlo, porque hace falta la clave que firma las actualizaciones (no está en el repositorio):

```bash
scripts/release.sh 0.3.0 "Qué cambia en esta versión"
```

El script sube la versión, pasa las pruebas, compila, crea el DMG y el paquete de actualización, y publica la release. Las apps instaladas la detectan solas.

## Licencia

Al contribuir aceptas que tu aportación se publique bajo la [licencia MIT](LICENSE) del proyecto.
