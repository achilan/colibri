# Seguridad

Colibrí guarda conversaciones privadas. Si encuentras un fallo de seguridad o de privacidad, **no abras un issue público**.

## Cómo avisar

Usa el aviso privado de GitHub: pestaña **Security** del repositorio > **Report a vulnerability**. Solo lo ve quien mantiene el proyecto.

Incluye, si puedes:

- Qué ocurre y qué podría conseguir alguien con ello.
- Pasos para reproducirlo, con datos inventados.
- Versión de Colibrí y sistema operativo.

Intentaremos responder en unos días. Te pedimos no publicar los detalles hasta que haya una corrección disponible.

## Qué nos interesa especialmente

- Formas de que una IA lea un chat oculto, o envíe un mensaje sin la aprobación del usuario.
- Datos delicados (tarjetas, contraseñas, códigos) que el filtro deje pasar de forma sistemática.
- Mensajes recibidos que consigan que la IA actúe siguiendo sus instrucciones.
- Cualquier dato que salga del equipo sin que el usuario lo haya pedido.

## Qué queda fuera

- El riesgo de que WhatsApp suspenda una cuenta por usar una conexión no oficial: está documentado en el README.
- Lo que una IA en la nube haga con los mensajes que el usuario decide mostrarle.
- Acceso de alguien que ya controla el equipo o la cuenta del usuario. La base de datos no está cifrada por Colibrí; depende del cifrado de disco del sistema.
