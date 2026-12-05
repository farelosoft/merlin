# ADR-0014: La documentación se navega en la web de merlin (sala de diseño), con el Markdown como fuente de verdad

- **Estado:** Aceptado (2026-12-05)
- **Fecha:** 2026-12-05
- **Decide:** Fabio
- **Relacionado:** ADR-0003, ADR-0007, ADR-0010, ADR-0012, `mvp-v0.1.md` (web en v0.2)

## Contexto

La documentación de merlin (y la que la puerta de ADR-0010 va a exigir en cada proyecto) vive en archivos Markdown. Leerla así es incómodo: no hay búsqueda, ni vista por estado, ni relación visible entre ADR, diagramas y tareas, y aprobar un ADR obliga a salir de merlin.

Al mismo tiempo, esos archivos cumplen dos funciones que no se pueden perder:

1. **Son contexto para los agentes** (sección 4 del context pack, ADR-0007). Los agentes leen archivos, no páginas web.
2. **Se revisan en el PR junto al código.** Una decisión y su implementación quedan versionadas juntas.

## Opciones

1. **Solo archivos MD** (como hoy): no cuesta nada, pero la experiencia de lectura y de aprobación es pobre.
2. **Documentación en la base de datos o en un CMS, editada desde la web**: es interactiva, pero los agentes ya no la ven como archivo y sale del flujo de PR.
3. **Servidor HTTP permanente dentro del daemon**: siempre disponible, pero gasta memoria contra el presupuesto de idle (< 50 MB) y abre una superficie de red que hoy no existe (todo va por un socket unix `0600`).
4. **El Markdown sigue siendo la fuente y la web de v0.2 lo muestra**, levantada bajo demanda, solo en localhost, y ampliada a los documentos de cada proyecto.

## Decisión

Opción 4.

- **Fuente de verdad:** los `.md` del repo de cada proyecto. La web solo los lee. Lo que se edita desde la web (por ejemplo, la respuesta a una pregunta abierta) se escribe de vuelta al `.md` en la rama de la tarea y llega por PR, nunca directo a `main`.
- **Dónde vive:** una sección **Ayuda / Diseño** de la web de v0.2 (axum + WebSocket sobre el mismo protocolo). No es un servidor aparte.
- **Cómo se levanta:** `merlin web` (o un toggle en la configuración), escuchando solo en `127.0.0.1`, con un token de un solo uso en la URL, como Jupyter. Sin `merlin web`, el daemon no abre ningún puerto.
- **Qué muestra:**
  - **Por proyecto:** ADR por estado con su grafo de relaciones; preguntas abiertas pendientes; HLD con diagramas, donde cada componente enlaza a su ADR; tareas con su estado y lo que les falta para pasar la puerta (ADR-0009, ADR-0010).
  - **Aprobar desde la web:** aprobar un ADR, o los criterios de una HU, emite el evento de aprobación que abre la puerta de ADR-0010. Queda en el store con autor y fecha.
  - **Documentación de merlin:** guía de uso incluida en el binario y la documentación técnica (este repo) como un proyecto más.
  - **Búsqueda** de texto sobre todos los documentos del proyecto.
- **Cómo se dibuja:** el Markdown se convierte a HTML en Rust con `pulldown-cmark`. Mermaid (~3 MB de JS) va comprimido dentro del binario y se carga solo en las páginas que tienen diagramas.
- **Mientras llega v0.2:** GitHub muestra los `.md` con los diagramas Mermaid dibujados, así que no hace falta nada adicional.

## Consecuencias

- Los agentes y los humanos ven la misma fuente: no hay documentación duplicada que se desincronice.
- Aprobar un diseño queda dentro de merlin y registrado como evento, y la puerta se vuelve cómoda de usar.
- Sin `merlin web` no hay ni puerto ni memoria extra, y el daemon sigue dentro de su presupuesto en idle.
- El binario crece por los assets (Mermaid, CSS, JS). Hay que medirlo contra el presupuesto de 40 MB en `scripts/budgets.sh`.
- Escribir desde la web a un `.md` exige resolver conflictos si el archivo cambió en disco. Se usa el mismo mecanismo que un commit en la rama de la tarea.
- Verificación: aprobar un ADR desde la web genera el evento, el commit en la rama y el cambio de estado en el `.md`; el daemon idle con `merlin web` apagado sigue < 50 MB.

## Decisiones de la revisión

Respuestas a las preguntas abiertas (#43, 2026-12-05). Mandan sobre el resto del documento si algo choca.

- **Edición desde la web:** responder preguntas abiertas, comentar y aprobar o rechazar. Los documentos completos se redactan en el repo y se revisan en PR. Cada acción web se escribe como commit en la rama de la tarea.
- **Guía de uso:** empieza con M2. Desde el daemon y la TUI, cada PR que agregue algo que use una persona trae su página en `docs/guia/`, como parte de la definición de listo.
- **Acceso:** solo localhost (con token) en v0.2. La red local se evalúa después, con TLS y autenticación real.
