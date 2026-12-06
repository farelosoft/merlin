# ADR-0016: La TUI habla en lenguaje simple, con una paleta de colores con significado, tema claro u oscuro y teclas según el sistema

- **Estado:** Propuesto
- **Fecha:** 2026-12-06
- **Decide:** Fabio
- **Relacionado:** Feature #91, Feature #77, épica #45, ADR-0003 (la TUI no tiene estado propio), ADR-0004 (permisos), ADR-0008 (ventana de trabajo), ADR-0015 (configuración sin editar archivos)

## Contexto

La TUI de M2 ya muestra quién tiene el turno y en qué se va el tiempo (#77), pero en la revisión del 2026-12-06 Fabio la encontró fea y pensada para expertos. Usa poco color, nombra las tools por su nombre técnico (`fs.read`, `shell`) y muestra teclas como `ctrl-s` sin explicarlas. Merlin quiere que también la usen PM, EM y juniors, que dirigen agentes sin leer comandos.

El diseño de referencia está en el lienzo de la Feature #91: 5 pantallas, cada una en tema oscuro y en tema claro. Para llevarlo a la terminal hay que respetar estas condiciones:

- **Celdas, no píxeles.** Una terminal solo dibuja caracteres de un mismo tamaño. Puede usar colores, negrita, subrayado, video inverso y caracteres de dibujo (`╭─╮`, `▁▂▃`, `█`), pero no letras más grandes.
- **Color variable.** Casi todas las terminales actuales tienen 24 bits de color. Algunas solo tienen 256 colores y algunas personas definen `NO_COLOR` para no ver colores.
- **Fondo desconocido.** La terminal puede tener fondo claro u oscuro. Algunas lo informan si se les pregunta (secuencia OSC 11) y otras no responden.
- **Las teclas del Mac.** La app de terminal se queda con ⌘ para copiar, pegar y abrir pestañas, así que la TUI recibe control (⌃) y opción (⌥), nunca ⌘.
- **Presupuestos de rendimiento.** Un cuadro de 10k eventos tarda menos de 16 ms, abrir una sesión menos de 200 ms y la TUI no gasta CPU cuando no hay un turno en curso.
- **Sin estado propio.** Por ADR-0003, todo lo que se muestra sale de los eventos del daemon.

## Opciones

1. **Solo retocar colores** en `render.rs`. Es barato, pero no resuelve el lenguaje técnico ni el tema claro, y cada color nuevo queda escrito a mano en el código.
2. **Temas configurables por la persona** (archivo de colores, como hacen muchos editores). Es flexible, pero agrega algo que hay que aprender y mantener, y le quita a los colores el significado fijo.
3. **Paleta semántica fija con dos temas incluidos, lenguaje simple por defecto y teclas según el sistema.** Cada color corresponde a un rol, no a un código de color. Merlin trae el tema oscuro y el claro, y la persona solo elige cuál.

## Decisión

Opción 3.

### Paleta semántica

Un módulo `tui/theme.rs` define **roles**, y cada tema le asigna un color a cada rol. El resto de la TUI pide roles y nunca escribe un código de color.

| Rol | Significa | Oscuro | Claro (texto / relleno) |
| --- | --- | --- | --- |
| `merlin` | el modelo, sus mensajes, su tiempo | `#a78bfa` | `#6d28d9` / `#a78bfa` |
| `tool` | herramientas corriendo, su tiempo | `#2dd4bf` | `#0f766e` / `#2dd4bf` |
| `you` | te toca a ti: permiso, mensaje, decisión | `#fbbf24` | `#92400e` / `#fbbf24` |
| `danger` | destructivo, error, líneas quitadas | `#fb7185` | `#be123c` / `#fb7185` |
| `done` | listo, éxito, líneas nuevas, memoria cómoda | `#a3e635` | `#3f6212` / `#a3e635` |
| `read` | lecturas y datos | `#60a5fa` | `#1d4ed8` / `#60a5fa` |
| `files` | archivos y consumo | `#f472b6` | `#be185d` / `#f472b6` |
| `paused` | pausa y advertencias | `#fb923c` | `#c2410c` / `#fb923c` |

- **Cada rol tiene tres variantes:** texto, relleno (etiquetas con texto oscuro encima) y tinte (fondo suave de las tarjetas). El texto cumple un contraste de 4,5:1 sobre el fondo de su tema.
- **El color nunca va solo.** Cada estado lleva también su símbolo (`◦ ✎ ⚠ ● ◆ ◇ ⏸ ✓ ✗`), así que con `NO_COLOR`, o para quien no distingue colores, la pantalla se sigue entendiendo.
- **Profundidad de color:** se usa color de 24 bits si `COLORTERM` dice `truecolor` o `24bit`; si no, se pasa al índice de 256 colores más cercano, calculado una sola vez al abrir la TUI. Con `NO_COLOR` no hay colores: solo negrita, video inverso y símbolos.

### Tema claro u oscuro

- **Configuración:** la clave `theme` en `merlin config` acepta `auto`, `oscuro` o `claro` (por ADR-0015, nunca se edita un archivo a mano). Por defecto vale `auto`.
- **Cómo decide `auto`:** al abrir, la TUI pregunta el color de fondo a la terminal (OSC 11) y espera la respuesta a lo sumo 100 ms. Si no llega respuesta, mira `COLORFGBG`, y si tampoco existe, usa oscuro. Solo pregunta la TUI: `merlin run`, `merlin --version` y los demás comandos no lo hacen, así que el presupuesto de arranque de la CLI no cambia.

### Lenguaje simple y modo detallado

- **Dos modos:** `simple`, que es el modo por defecto, y `detallado`. `⌃D` cambia de uno a otro en vivo, y la clave `tui-detail` de `merlin config` guarda la preferencia.
- **Modo simple:** cada tool tiene una frase en español escrita por merlin, sin modelo de por medio. Por ejemplo, `fs.read` ×4 se muestra como «Leyó 4 archivos», `fs.write` como «Creó src/auth.rs (+48 líneas)» y `shell` como «Está corriendo: cargo test». Las lecturas seguidas se agrupan en una sola tarjeta. Una tool sin frase (por ejemplo, de un conector futuro) muestra su nombre.
- **Modo detallado:** muestra lo de hoy (nombre de la tool, argumentos, diff y comando).
- **Dónde vive:** las frases son presentación, así que viven en la TUI. El daemon y el protocolo no cambian por esto.

### Teclas según el sistema

- **Qué se muestra:** las combinaciones de teclas son las mismas en los dos sistemas; solo cambia el texto.

  | Tecla | macOS | Linux |
  | --- | --- | --- |
  | control | `⌃S` | `ctrl-s` |
  | opción / alt | `⌥⏎` | `alt-Enter` |
  | Enter | `⏎` | `Enter` |
  | mayúscula | `⇧Tab` | `shift-Tab` |

- **Cómo se elige:** al compilar, con `cfg!(target_os = "macos")`. No hay configuración ni costo al arrancar.
- **Nunca ⌘:** no se anuncia una tecla con ⌘ porque no llega a la TUI. La ayuda (`?`) y la primera vez que se abre la TUI dicen «⌃ es la tecla control, no ⌘».
- **Ancho:** `⌃ ⌥ ⏎ ⇧` ocupan una columna, y un test lo comprueba con `unicode-width`.

### Disposición en pantalla y widgets

- **Cabecera:** el logo y las pestañas (`1` Conversación, `2` Actividad, `3` Archivos, `4` Sesiones), más etiquetas de proyecto, rama y modelo.
- **Franja del turno:** muestra «¿Quién tiene el turno?» como Merlin → Herramienta → Tú, con la etapa activa rellena y su reloj.
- **Cuerpo:** la conversación, y a su lado un panel con memoria, tiempo y archivos cuando hay 100 columnas o más. Con menos de 100 columnas, el panel pasa a `⌃P`, como hoy.
- **Permisos y pausa:** se abren en una ventana encima (`Clear` + `Block`), sin tapar la franja del turno.
- **Widgets de ratatui:** `Block` con `BorderType::Rounded` y el título como etiqueta rellena, `Gauge` y `LineGauge` para la memoria, `Sparkline` para los pasos, barras apiladas hechas con `█` para modelo / tools y `Tabs`. No hace falta ningún crate nuevo.

### Datos nuevos

Por ADR-0003, si falta un dato se agrega al protocolo (campos opcionales, v1), no a la TUI.

- `TurnPaused` y `ModelResponded` llevan, opcionalmente, **cuánta memoria ocupa cada parte del contexto**: archivos leídos, conversación, salidas de comandos e instrucciones. Lo calcula el ensamblado del contexto en el núcleo.
- El daemon responde **el consumo del día** (tokens y turnos) junto con la lista de sesiones.
- El **resumen de fin de turno** sale de eventos que ya existen: texto final del modelo, archivos con líneas `+`/`−`, tiempo por paso y memoria usada.

### Fuera de esta decisión

- **«Sí, siempre en este proyecto».** Guardar un permiso cambia el modelo de permisos de ADR-0004, así que se decide en un ADR propio.
- **Crear PR y compactar.** Llegan con M4 y #14.

## Consecuencias

- Una persona que no programa entiende qué pasa y qué se espera de ella, y un dev mantiene todo el detalle con `⌃D`.
- Los colores significan lo mismo en toda la TUI. Cambiar un color se hace en una sola tabla.
- Hay trabajo extra:
  - Mantener la tabla de frases por tool. Cada tool nueva trae su frase, y un test falla si una tool del registro no la tiene.
  - Probar los dos temas y los tres niveles de color (24 bits, 256 colores, `NO_COLOR`).
- Preguntar el fondo a la terminal puede agregar hasta 100 ms al abrir con `auto` en una terminal que no responde. Sigue dentro de los 200 ms del presupuesto de abrir una sesión, y quien fija `theme` no paga esa espera.
- La caché de render (por versión de bloque) también toma en cuenta el tema y el modo, así que cambiarlos vuelve a dibujar una vez y nada más.
- **Cómo se verifica:**
  - Tests de render con `TestBackend` para cada tema y modo.
  - `bench_` y `presupuesto_` siguen por debajo de 16 ms y 200 ms.
  - Test de contraste sobre la tabla de roles.
  - Test de ancho de los símbolos.
  - Prueba manual en Terminal.app, iTerm2, Ghostty y una terminal de Linux.

## Preguntas abiertas

1. **¿El modo simple es el de todos por defecto, también para devs?** Recomendación: sí, porque `⌃D` está a un paso y la preferencia queda guardada.
2. **¿`auto` es el tema por defecto, o mejor oscuro fijo?** Recomendación: `auto`, con respaldo a oscuro.
3. **¿«Explícame más» en la ventana de permiso es parte de esta Feature?** Hoy se resolvería negando el permiso con una nota para el modelo («explica por qué antes de pedirlo otra vez»). Eso agrega un campo opcional `note` a la respuesta de aprobación y a `ApprovalResolved`. Recomendación: sí, dentro de la HU de la ventana de permiso.
