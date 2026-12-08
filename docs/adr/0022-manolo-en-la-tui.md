# ADR-0022: Manolo en la TUI se calcula con los eventos que ya existen, se dibuja con gráficos Kitty o con medios bloques y su piedra va siempre en la línea de estado

- **Estado:** Propuesto
- **Fecha:** 2026-12-08
- **Decide:** Fabio
- **Relacionado:** `docs/design/manolo.md`, `crates/manolo-core/README.md`, ADR-0016 (TUI para todos), ADR-0018 (Melba), ADR-0021 (GitHub: `ChecksUpdated`), `docs/mvp-v0.1.md` (M4: «`manolo-core` conectado al bus + renderer de terminal, Kitty/Ghostty con half-blocks de respaldo»)

## Contexto

Manolo, el armadillo mago, ya tiene motor: `manolo-core` es puro y determinista, tiene 17 tests, recibe `Signal`s, avanza con `tick(dt)` y devuelve la celda de la hoja, los overlays y la piedra del sombrero (`Gem`: color por estado y llenado según el contexto usado). Le falta todo lo de afuera:

- **Quién le manda las señales.** El MVP habla de un evento `MascotSignal` en el protocolo, pero casi todas las señales ya se pueden deducir de eventos existentes: `ToolCallProposed` con `Ask` → `ApprovalRequested`, `MelbaFinding` → `BugCaught`, `ChecksUpdated` en verde → `Success`, etc.
- **Cómo se dibuja en una terminal.** La hoja de sprites mide 655×462 px por celda (874 KB en WebP y 2,9 MB en PNG), pensada para la web. Una terminal muestra imágenes solo con protocolos gráficos (Kitty, también en Ghostty y WezTerm); en el resto hay que aproximarla con caracteres.
- **Dónde va.** La TUI ya tiene cabecera, conversación, panel lateral (`ctrl-p`, al lado con ≥ 100 columnas), Inicio (`ctrl-s`), modo simple y tema claro u oscuro (ADR-0016).

Fuerzas:

- **Rendimiento:** binario < 40 MB (hoy 6,3 MB), cuadro de la TUI con 10k eventos < 16 ms y presupuesto `presupuesto_` en el CI. Una animación no puede subir el uso de CPU de una TUI quieta.
- **Sin dependencias pesadas:** decodificar WebP o PNG en el binario agrega un decodificador de imágenes que no hace falta.
- **Para todos (ADR-0016):** Manolo comunica el estado sin leer; pero en una terminal chica o por SSH tiene que poder achicarse o apagarse.

## Opciones

### Señales

1. **Evento `MascotSignal` en el protocolo**, emitido por el daemon. Cualquier cliente lo recibe igual, pero duplica en el store información que ya está en otros eventos y obliga a migrar el protocolo.
2. **La TUI deduce las señales de los eventos** con una función pura `señal(evento) -> Option<Signal>`. No cambia el protocolo ni el store; la web la reutiliza en la v0.2 si la función vive en un lugar compartido.

### Dibujo

1. **Solo gráficos Kitty.** Se ve como en la web, pero en Terminal.app, iTerm2 sin el protocolo, tmux sin passthrough o una consola Linux no aparece nada.
2. **Solo medios bloques** (`▀` con color de frente y de fondo en truecolor: 2 píxeles por carácter). Funciona en casi todas partes, pero a 24×12 caracteres el armadillo pierde detalle.
3. **Las dos, con detección y respaldo**, y una opción para apagarlo.

## Decisión

**Señales: opción 2. Dibujo: opción 3.**

### 1. Señales sin cambiar el protocolo

Una función pura, `manolo_signal(&Event) -> Option<Signal>`, en un módulo nuevo del adaptador de la TUI (`apps/merlin/src/tui/manolo.rs`). Si la web la necesita en la v0.2, pasa a un crate compartido sin cambiar su forma.

| Evento | Señal |
| --- | --- |
| `ToolCallProposed` con `Allow` o `ApprovalResolved` aprobado | `ToolsStarted` |
| `ToolCallFinished` y no queda ninguna tool corriendo | `ToolsFinished` |
| `ToolCallProposed` con `Ask` | `ApprovalRequested` |
| `ApprovalResolved` | `ApprovalResolved` |
| `MelbaFinding` | `BugCaught` |
| `ReviewFinished` sin hallazgos, `ChecksUpdated` con todo en verde (ADR-0021) | `Success` |
| `TurnFinished` con estado `Failed` (incluye cuota agotada sin respaldo) | `HardBlock` |
| Nuevo turno después de un bloqueo | `Unblocked` |
| `TurnPaused` (85 % de la ventana de trabajo) | `ApprovalRequested` (espera una decisión) |

- El llenado de la piedra es la fracción de contexto que ya muestra la línea de estado (`ContextParts`). La piedra no necesita eventos nuevos.
- Al hacer replay de una sesión, las señales de eventos viejos no se animan: el motor arranca en el estado que dejó el último evento. Así abrir una sesión de 10k eventos no reproduce 10k animaciones.
- Los bloqueos duros H1–H5 llegan con los guardrails (ADR-0013); la tabla los suma cuando existan.

### 2. Dibujo: tres niveles

| Nivel | Cuándo | Cómo |
| --- | --- | --- |
| **Gráficos** | La terminal responde a la consulta del protocolo Kitty (Kitty, Ghostty, WezTerm) y no hay tmux sin passthrough | La hoja se sube **una vez** por sesión de la TUI con un id fijo; cada cuadro es solo una colocación con el rectángulo de la celda (`a=p` con `x,y,w,h`). Por cuadro viajan unas decenas de bytes, no la imagen |
| **Bloques** | Cualquier terminal con truecolor | Cada celda se dibuja con `▀`; el color de arriba va en el frente y el de abajo en el fondo. Píxeles transparentes = fondo del tema |
| **Apagado** | La persona lo elige, o la terminal no tiene ni gráficos ni truecolor | Solo la piedra en la línea de estado |

- **Detección:** `merlin` pregunta a la terminal al arrancar (consulta `a=q` del protocolo Kitty, con un tiempo máximo de 50 ms) y mira `TERM`, `TERM_PROGRAM` y `TMUX`. El resultado se puede fijar con `merlin config set tui.manolo auto|graficos|bloques|apagado`.
- **Arte pre-escalado al compilar, sin decodificador en el binario:** `crates/manolo-core/tools/sprites.py` genera dos recursos más, que se embeben con `include_bytes!`:
  - una hoja PNG chica para la terminal (celdas de 160×113 px). El protocolo Kitty recibe PNG tal cual (`f=100`), así que merlin solo la envía y no la decodifica;
  - una versión en medios bloques ya cuantizada (celdas de 24×24 px = 24 columnas × 12 filas), en RGBA crudo con transparencia.
  
  Las dos juntas pesan menos de 300 KB; la hoja grande de la web no entra en el binario de la TUI.
- La respiración y los fundidos que calcula el motor se aplican en el nivel gráficos; en bloques se omiten (no se notan a esa resolución y ahorran CPU).

### 3. Dónde aparece

- **La piedra va siempre** en la línea de estado: un `◆` del color de `GemState` y un nivel de llenado. Vale en todos los niveles, incluido el apagado, y en el modo simple.
- **Manolo entero** aparece en el Inicio (`ctrl-s`) y arriba del panel lateral (`ctrl-p`) cuando hay al menos 100 columnas y 30 filas. En la conversación no aparece entero: le quitaría espacio al trabajo.
- En terminales más chicas solo se ve la piedra.

### 4. Costo de la animación

- Manolo se redibuja a 10 cuadros por segundo como máximo (el `dt` del motor ya está limitado a 100 ms), y solo su rectángulo; el resto de la pantalla sigue con la caché por versión de la TUI.
- Cuando duerme (20 s sin actividad) baja a 2 cuadros por segundo. Si no está visible (panel cerrado, Inicio cerrado), no hay temporizador.
- Clic y caricia quedan fuera de la v0.1: la TUI no captura el mouse.

## Consecuencias

- Manolo cumple el MVP sin tocar el protocolo ni el store, y la web de la v0.2 reutiliza el motor y la tabla de señales.
- La piedra en la línea de estado da el estado de un vistazo en cualquier terminal, incluso por SSH o en una ventana angosta.
- Se paga: dos recursos generados más (hay que regenerarlos si cambia el arte), un caso de detección de terminal que puede equivocarse (por eso existe la opción fija), y medios bloques con poco detalle.
- Queda fuera: el evento `MascotSignal`, clic y caricia, Manolo por agente en el panel multiproyecto (llega con la web), y Sixel o el protocolo de iTerm2.
- **Verificación:**
  - Test por fila de la tabla de señales con eventos reales del protocolo, y un test de que el replay no anima eventos viejos.
  - Bench: dibujar un cuadro de Manolo en bloques < 1 ms; el cuadro de la TUI con 10k eventos sigue < 16 ms con Manolo visible.
  - CPU de la TUI quieta con Manolo dormido < 1 % durante 5 min (`scripts/budgets.sh`).
  - Binario: el aumento de `merlin` < 500 KB.
  - Prueba manual en Ghostty (gráficos), Terminal.app (bloques) y tmux sin passthrough (bloques).

## Preguntas abiertas

Cada una trae la respuesta recomendada.

1. **Señales:** ¿se deducen de los eventos existentes en la TUI, sin evento `MascotSignal`? *Recomendado: sí.* El evento duplicaría lo que ya está en el store.
2. **Terminales de referencia:** ¿Ghostty para gráficos y Terminal.app para bloques? *Recomendado: sí,* más tmux para el respaldo. Si usas otra terminal a diario, entra a la lista.
3. **Dónde aparece:** ¿piedra siempre en la línea de estado y Manolo entero solo en el Inicio y en el panel lateral? *Recomendado: sí.* La alternativa, Manolo en una esquina de la conversación, tapa trabajo en pantallas de 80 columnas.
4. **Modo simple:** ¿Manolo sigue visible en el modo simple? *Recomendado: sí;* el modo simple es justo para quien no lee la línea de estado técnica.
5. **Por defecto:** ¿`auto` (detecta y elige el nivel) o apagado hasta que la persona lo active? *Recomendado: `auto`.*
