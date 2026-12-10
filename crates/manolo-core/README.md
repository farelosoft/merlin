# manolo-core

Motor de animación de **Manolo**, el armadillo mago de merlin. Puro y determinista: no hace I/O ni conoce el reloj ni el renderizador.

## Contrato con el arte
- `assets/manolo-sheet.webp` (+ `.png`): hoja de sprites, grilla de 5 columnas, celdas de 655×462 px (margen arriba para el sombrero).
- `assets/box.json`: por celda, posición en la hoja, `cx` (centro horizontal), `foot` (fila de las patas) y `gem` (centro, giro y radio de la piedra del sombrero). El renderizador ancla en `foot` para que Manolo no "baile" entre cuadros.
- `assets/scenes.json`: escenas como secuencias `[celda, ms]` + overlays por escena.

Cambiar el arte (ilustración, renders 3D) = reemplazar la hoja respetando celdas y `box.json`. El código no cambia.

### Recursos para la terminal (ADR-0022)
La hoja grande es para la web y no entra en el binario. La TUI embebe dos recursos derivados de ella, con las mismas celdas (módulo `term`):
- `assets/manolo-term.png`: hoja chica, celdas de 160×113 px, PNG con paleta y alfa. Va tal cual al protocolo gráfico Kitty; merlin no la decodifica.
- `assets/manolo-blocks.rgba`: por celda, 24×24 px en RGBA crudo (24 columnas × 12 filas con `▀`). Todas las celdas usan el mismo recorte, apoyado abajo, para que Manolo no baile; el alfa es 0 (fondo del tema) o 255.

Juntos pesan ~110 KB (límite 300 KB, con test). `sprites.py` los genera al final; para regenerarlos solos desde la hoja ya hecha:
```sh
uv run --no-project --with pillow python crates/manolo-core/tools/terminal.py
```

## Uso
```rust
use manolo_core::{Engine, Library, Signal};

let mut m = Engine::new(Library::embedded()?);
m.signal(Signal::ToolsStarted);   // evento del harness
m.tick(16);                        // ms desde el último cuadro (se limita a 100)
let pick = m.frame();              // celda, fundido, respiración
let extras = m.overlays();         // zzz, tierra, hormigas, destellos, corazones, pregunta, alerta
let gem = m.gem(0.45);             // piedra: color por estado + llenado = contexto usado
```

## Escenas y señales
| Señal del harness | Escena |
|---|---|
| sin actividad 20 s | `enrolla` → `duerme` |
| `ToolsStarted` | (`despierta` →) `escarba` |
| `BugCaught` | `come` (una pasada) → vuelve a lo anterior |
| `ApprovalRequested` | `atento` |
| `Success` | `celebra` → `reposo` |
| `HardBlock` | `enrolla` → `bloqueo` |
| `Click` / mantener 0,5 s | despierta / `caricia` |

Reglas del motor: `dt` limitado a 100 ms, fundido de 90 ms al final de cada cuadro en escenas en bucle, respiración como escala sutil calculada (no va en la hoja).

## Disfraz de mago y piedra de estado
Manolo es un armadillo viejo y sabio: ojos sonrientes en media luna (abiertos solo en `atento`), cejas y barba blancas, bigotes largos y sombrero de mago errante con un engaste en la banda. El disfraz va pintado en la hoja; la piedra no: la dibuja el host encima con `Engine::gem`.

| `GemState` | Cuándo | Color |
|---|---|---|
| `Idle` | sin actividad (pulsa lento) | ámbar tenue |
| `Working` | tools corriendo o comiendo un bug | ámbar |
| `Waiting` | espera aprobación | azul |
| `Success` | CI verde / merge | verde |
| `Blocked` | bloqueo duro | rojo |

El llenado de la piedra es la fracción de contexto usado que pasa el host. Cuando Manolo está hecho bola, el sombrero queda encima y la piedra sigue visible.

Regenerar el arte: `cd tools && python3 sprites.py` (necesita `numpy`, `Pillow` y Node con Playwright para renderizar los SVG).

## Tests
`cargo test` → 20 tests (transiciones, dt, fundido, validación de JSON, piedra, reloj de fase continuo, recursos de terminal con las celdas de `box.json`).
