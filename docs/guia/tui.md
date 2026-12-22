# La TUI (`merlin`)

`merlin` sin argumentos abre la interfaz de terminal: ves lo que hace el agente
mientras lo hace y le escribes desde ahí.

```sh
cd ~/mi-repo
merlin                      # sesión nueva en este directorio
merlin --model <id>         # sesión nueva con otro modelo
merlin --session <id>       # abre una sesión que ya existe (ver `merlin sessions`)
```

Si el daemon no está corriendo, `merlin` lo levanta (ver [daemon.md](daemon.md)).

## Colores y tema

Cada color quiere decir una sola cosa en toda la TUI:

| Color | Quiere decir |
| --- | --- |
| Violeta | Merlin (el modelo): sus mensajes y su tiempo |
| Turquesa | Herramientas corriendo y su tiempo |
| Ámbar | **Te toca a ti**: un permiso, un mensaje o una decisión |
| Rojo | Peligro: algo destructivo, un error, líneas quitadas |
| Verde | Listo: éxito, líneas nuevas, memoria cómoda |
| Azul | Lecturas y datos |
| Rosa | Archivos y consumo |
| Naranja | Pausa y advertencias |

El color nunca va solo: cada estado lleva su símbolo (`◦ ✎ ⚠ ● ◆ ◇ ⏸ ✓ ✗`),
así que se entiende igual sin colores.

```sh
merlin config set theme auto     # por defecto: según el fondo de tu terminal
merlin config set theme oscuro
merlin config set theme claro
```

- Con `auto`, al abrir, merlin le pregunta a la terminal de qué color es su
  fondo y espera como mucho 100 ms. Si no responde, mira la variable
  `COLORFGBG`; si tampoco está, usa el tema oscuro.
- Si tu terminal dice que tiene color de 24 bits (`COLORTERM=truecolor`), se
  usan los colores exactos; si no, los más parecidos de la paleta de 256.
- Con `NO_COLOR=1` no hay colores: solo negrita, video inverso y símbolos.

## Simple o detallado

Por defecto, merlin cuenta lo que hace con frases en español, sin comandos:
«Leyó 4 archivos», «Creó src/auth.rs (+48 líneas)», «Está corriendo: cargo
test». Las lecturas seguidas van en una sola tarjeta; con `Tab` la eliges y
`Enter` muestra cada archivo.

`ctrl-d` cambia al modo **detallado**, con el nombre de cada tool, sus
argumentos, el diff y el comando, y vuelve al simple. La preferencia queda
guardada (`merlin config set tui-detail simple|detallado`).

## Qué se ve

```text
 ◆ merlin   1 Conversación  2 Actividad  3 Archivos  4 Sesiones  1 te espera     pagos   ⎇ feat/12   gemini-2.5-pro
 ¿Quién tiene el turno?  Merlin  →  Herramienta  →  Tú   ⠹ esperando tu aprobación · shell (y/n) · 5,0 s
 Tú  arregla el test de pagos                                    │ Memoria de trabajo
                                                                 │ ████████░░░░░░░░░░░░░░░░ 34 %
 Merlin                                                          │ 68,0k de 200,0k tokens
  Voy a leer el test primero.                                    │ al 85 % Merlin para y te pregunta
                                                                 │
▌ ✓ fs.read tests/pagos.rs · 3 ms  [◦ read · permitido]          │ Turno en curso
▌   └ use crate::pagos; … (2048 B)                               │ ██████████████████▓▓▓▓
                                                                 │ █ Merlin 29,0 s  ▓ herramientas 3,0 s
▌ ▸ shell $ cargo test pagos  [✎ write · espera aprobación]      │ pasos █▃▅
▌   ¿Permitir? y aprueba · n niega                               │ …
╭ Tu mensaje ───────────────────────────────────────────────────────────────────────────────────╮
│                                                                                               │
╰ y aprueba · n niega · Esc cancela el turno · ? ayuda ─────────────────────────────────────────╯
◆ esperando aprobación · paso 3 · 41,2 s │ turno 27,4k entrada (58 % caché) · 410 salida │ conectado
```

- **Arriba**, el logo, las pestañas y unas etiquetas con el proyecto, la
  rama de git y el modelo. Si otra sesión te espera (un permiso o una pausa),
  la pestaña Sesiones lo dice en ámbar.
- **¿Quién tiene el turno?** La segunda línea muestra el camino
  Merlin → Herramienta → Tú con la etapa activa rellena de su color, y qué
  pasa ahora con su reloj. Si no hay un turno en curso, te toca a ti.
- **Con 100 columnas o más**, a la derecha va un panel con la memoria de
  trabajo (al 85 % Merlin se detiene y te pregunta), el tiempo de Merlin
  contra el de las herramientas, los pasos y los archivos que tocó la sesión.
  Con menos ancho, el panel se abre con `ctrl-p`; con ancho, `ctrl-p` lo
  cierra.
- **Abajo**, la caja donde escribes. Su borde dice qué teclas sirven ahora, con
  el color de lo que hacen. La última línea resume el turno: la fase, los
  tokens, la ventana y la conexión.
- **Tu mensaje** lleva la etiqueta `Tú` y **el de Merlin**, la etiqueta `Merlin`.
- **El texto del modelo** aparece a medida que llega.
- **Cada tarjeta de tool** lleva una franja `▌` y un fondo suave del color de lo que pasa: turquesa mientras corre, ámbar si te pide permiso, rojo si falló o se negó, y al terminar el de su clase (azul si leyó, rosa si escribió).
- **El pensamiento** del modelo va atenuado y plegado en una línea. `ctrl-t`
  lo despliega o lo vuelve a plegar.
- **Cada tool** muestra su nombre, a qué archivos o comando apunta y qué dijo
  la política: `permitido`, `espera aprobación`, `aprobado`, `negado` o
  `bloqueado por la política`. La marca del principio dice cómo terminó:
  `▸` mientras espera o corre, `✓` bien, `✗` error, `⊘` negada. Al lado del
  nombre va **cuánto tardó la tool en sí** (sin contar lo que esperó tu
  aprobación): gris si fue menos de un segundo, amarillo hasta 10 s, rojo si
  pasó de eso. Debajo, con `└`, las primeras líneas del resultado y su tamaño.
- **Quién tiene el turno:** mientras el turno corre, la línea animada justo
  encima de la caja dice quién trabaja y desde cuándo:
  `el modelo está pensando · 12,4 s`, `corriendo fs.read src/main.rs · 40 ms`
  o `esperando tu aprobación · shell (y/n) · 5,0 s`. Si una tool ya terminó y
  la espera sigue, es el modelo, no la tool.
- **Al terminar el turno**, un resumen cuenta cómo terminó y en cuánto,
  con cifras grandes (archivos cambiados, pasos y memoria usada), qué hizo
  Merlin (su último mensaje), qué cambió (cada archivo con sus líneas `+` y
  `−`) y el tiempo por paso:

  ```text
   ✓ Listo en 52,7 s
  │ 2 archivos cambiados   4 pasos   34 % de memoria
  │
  │ Qué hizo Merlin
  │ Arreglé el test de pagos: faltaba redondear el monto.
  │
  │ Qué cambió
  │ ✎ src/pagos.rs  +12 −3
  │ ✎ tests/pagos.rs  +4 −0
  │
  │ Tiempo por paso  █ Merlin  ▓ herramientas
  │   paso 1  █████████████████▓▓▓ 23,0 s · tools 3,0 s
  │   paso 2  ████████             9,0 s
  ```

  Un turno cancelado dice `⊘ Cancelado` y uno con error `✗ Falló`, con el
  motivo. El paso más largo ocupa la barra entera y los demás, en proporción:
  de un vistazo se ve si el tiempo se fue en Merlin o en las herramientas.
  En el modo detallado (`ctrl-d`), el cierre es la línea técnica de siempre:
  `— terminado en 52,7 s · modelo 44,1 s · tools 8,1 s · 4 pasos`, con las
  barras y los tokens.
- **La clase de permiso** de cada tool va con ícono y color: `◦ read` en azul,
  `✎ write` en amarillo y `⚠ destructive` en rojo. Si la tool falló, su
  nombre también va en rojo.
- Si el daemon responde con un error, el aviso aparece en rojo en el borde de
  la caja de texto.

## Manolo, el estado de un vistazo

Manolo, el armadillo mago de merlin, muestra con lo que hace qué está pasando
(ADR-0022): duerme hecho bola cuando no hay nada (con sus «z»), escarba mientras corren
tools, se para atento cuando te espera, se come los bugs que encuentra Melba,
salta cuando los checks pasan y se enrolla si el turno falla.

- **Entero** aparece arriba del panel lateral y a la derecha del Inicio, si la
  terminal tiene al menos 100 columnas y 30 filas. Se dibuja de una de dos
  formas:
  - **Gráficos**: el arte real, en Kitty, Ghostty o WezTerm (protocolo
    gráfico Kitty). La imagen se manda una vez y cada cuadro solo dice qué
    parte mostrar; al salir de la TUI se borra.
  - **Medios bloques** (`▀`, dos píxeles por carácter): en cualquier terminal
    con color, como Terminal.app o dentro de tmux. Las partes sin dibujo
    llevan el fondo del tema.

  Con `auto` (el valor por defecto) la TUI le pregunta a la terminal al
  arrancar, esperando como mucho 50 ms, y mira `TERM`, `TERM_PROGRAM` y
  `TMUX`: dentro de tmux usa medios bloques, porque tmux no deja pasar las
  imágenes. Si se equivoca, fíjalo con
  `merlin config set tui.manolo graficos` (o `bloques`, o `apagado` para ver
  solo la piedra); también desde el panel de configuración, y se aplica en
  vivo.
- **Probarlo sin modelo:** `merlin manolo` lo abre solo, en tu terminal, sin
  daemon ni tokens. Cada tecla le manda una señal (`t` trabaja, `a` pide
  aprobación, `b` Melba encuentra un bug, `c` checks en verde, `x` falla el
  turno…) y arriba dice con qué nivel se dibuja. `merlin manolo bloques` o
  `merlin manolo graficos` fuerzan uno.
- **Solo la piedra** de su sombrero, en la línea de estado, con menos lugar o
  sin color. Va siempre, también en el modo simple.
- **Lo que cuesta:** se redibuja a 10 cuadros por segundo despierto y a 2
  dormido, y solo mientras se ve; con el panel cerrado y fuera del Inicio no
  hay temporizador. Con Manolo dormido la TUI usa menos del 1 % de CPU.

## La línea de estado

La última línea siempre dice qué pasa y cuánto cuesta. Se arma solo con los
eventos de la sesión, así que al reabrir una sesión se ve igual.

| Parte | Qué dice |
| --- | --- |
| Piedra de Manolo | El primer carácter: la piedra del sombrero de Manolo (ADR-0022). Su color dice el estado de un vistazo: ámbar tenue quieto, ámbar fuerte trabajando, azul esperándote (aprobación o pausa), verde cuando una revisión de Melba sale limpia o los checks pasan, y rojo si el turno falló (se apaga al empezar otro). Se llena con la ventana usada: `◇` menos de un tercio, `◈` hasta dos tercios, `◆` más. Sin color (`NO_COLOR`) el estado va en palabras: `◇ esperándote`. Al abrir una sesión vieja muestra cómo quedó, sin repetir lo que ya pasó. |
| Estado | `● pensando` (esperando al modelo), `◆ esperando aprobación`, `● corriendo tools`, `⏸ en espera` (ya trabajan todos los agentes permitidos, ver [configuracion.md](configuracion.md)), `○ listo`, `○ cancelado` o `✗ falló`. |
| Paso y tiempo | En qué llamada al modelo va el turno, cuánto lleva y cuánto tardó la última respuesta del modelo. |
| Gasto | Lo gastado en la sesión en US$ (`US$ —` hasta la primera respuesta; `+ N sin precio` si hay llamadas sin precio). Ver [monitor.md](monitor.md). |
| Tokens | Del turno y de toda la sesión: entrada (con el % que salió de la caché, más barato) y salida. |
| Ventana | Cuánto de la ventana de trabajo ocupa el contexto (`ventana 34 % de 200,0k`); al 85 % el turno se detiene. Ver [configuracion.md](configuracion.md). |
| Conexión | `conectado`, `atrasado, poniéndose al día` (la TUI se quedó atrás y está recuperando eventos) o `desconectado`. |
| Sesión | Los últimos 8 caracteres del id. El modelo, el proyecto, la rama y la tarea van en la cabecera. |

## Aprobar, negar y cancelar

Cuando Merlin quiere hacer algo que pide permiso (escribir archivos, correr
comandos), se abre una ventana encima de la conversación. La franja del turno
sigue a la vista.

```text
╭ Merlin te pide permiso ──────────────────────────────────────╮
│ Quiere correr: cargo test                                    │
│                                                              │
│  ✎ cambia archivos   solo dentro del proyecto                │
│                                                              │
│ Por qué                                                      │
│ Voy a correr los tests para ver si el arreglo funciona.      │
│                                                              │
│ Lo técnico                                                   │
│ shell $ cargo test                                           │
│                                                              │
│  s  Sí, esta vez    n  No    e  Explícame más                │
╰──────────────────────────────────────────────────────────────╯
```

- **Qué quiere hacer**, en una frase.
- **El riesgo:** si solo lee, si cambia archivos o si es **peligroso** (en
  rojo), y hasta dónde llega: solo dentro del proyecto o con internet.
- **Por qué:** lo último que dijo Merlin antes de pedirlo.
- **Lo técnico**, aparte: la tool y el comando o los archivos.

| Tecla | Hace |
| --- | --- |
| `s` (o `y`) | Sí, esta vez. |
| `n` | No. Merlin sigue sin hacerlo. |
| `e` | Explícame más: niega y le pide a Merlin que explique en palabras simples qué quiere hacer y por qué, antes de pedirlo otra vez. |

- Las teclas solo cuentan con la caja vacía. Si empiezas a escribir, la
  ventana se aparta y las letras escriben; la pregunta sigue en la tarjeta.
- **Criterios de una HU** (fase Definir, [github.md](github.md)): la ventana
  «Acordemos los criterios» muestra la propuesta del agente. `s` aprueba;
  `c` corrige (escribes qué cambiar y `Enter`: le llega al agente); `x` salta
  el refinamiento (escribes el motivo y `Enter`). `Esc` suelta lo que
  estabas por responder.
- Si otra ventana responde antes, la pregunta se cierra sola con esa
  respuesta. Si cierras la TUI y vuelves, la ventana aparece igual.
- `Esc` cancela el turno en curso: se corta el modelo, mueren los comandos que
  estuvieran corriendo y el turno queda como `cancelado`. Sin turno en curso,
  `Esc` no hace nada.
- Si el daemon rechaza algo (por ejemplo, responder una pregunta que ya se
  respondió), el aviso aparece arriba de la caja y la TUI sigue igual.
- «Sí, siempre en este proyecto» todavía no existe: guardar un permiso cambia
  el modelo de permisos y tendrá su propio ADR.

## Pausa por la ventana de trabajo

Cuando el contexto llega al 85 % de la ventana de trabajo
([configuracion.md](configuracion.md)), el turno **se pausa** antes de
seguir y te pregunta en una ventana encima de la conversación:

```text
╭ ⏸ Pausa: decide cómo seguir ─────────────────────────────────╮
│ La memoria de trabajo llegó al 90 %: Merlin se detuvo para   │
│ preguntarte.                                                 │
│                                                              │
│ ████████████████████████████████████████████████████░░░░░░░  │
│ 180,0k de 200,0k tokens                                      │
│ ■ archivos 80,0k  ■ conversación 52,0k                       │
│ ■ comandos 38,0k  ■ instrucciones 10,0k                      │
│                                                              │
│  l  Limpiar y seguir                                         │
│ Olvida lo hablado y las salidas viejas; sigue con la tarea,  │
│ la rama y los cambios.                                       │
│                                                              │
│  a  Ampliar                                                  │
│ Sigue con una ventana de 400,0k. Cada paso más reenvía       │
│ 180,0k tokens o más: cuesta más.                             │
│                                                              │
│  t  Terminar                                                 │
│ Los cambios quedan. Para seguir, abre una sesión nueva.      │
╰──────────────────────────────────────────────────────────────╯
```

La barra está partida por lo que ocupa la memoria: **archivos** que leyó,
**conversación** (tus mensajes y los de Merlin), salidas de **comandos** e
**instrucciones** (las de merlin, la guía del repo y las tools). El panel
lateral muestra lo mismo mientras trabaja. En sesiones viejas, sin ese dato,
la barra va entera.

- `l` **limpia y sigue**: lo mismo que [`/clear`](#limpiar-el-contexto-clear),
  a mitad del turno. Lo que el agente acababa de pedir no corre: lo decide de
  nuevo, con lo que pediste en este turno y lo último que él dijo.
- `a` **amplía**: la ventana se duplica (sin pasar la del modelo) y el turno
  sigue desde donde estaba. Cada paso de ahí en adelante reenvía al menos
  esos tokens: es una excepción consciente, no la regla.
- `t` **termina** el turno sin error. Lo que el agente había pedido hacer no
  corre. Para seguir con la tarea, abre una sesión nueva (`merlin`).
- `Esc` cancela el turno, como siempre.
- `l`, `a` y `t` solo deciden con la caja de texto vacía; escribiendo, son letras
  y la ventana se aparta (la pregunta sigue en la conversación).
- Si la ventana ya es la del modelo, no hay a dónde ampliar: quedan `l` y `t`.
- Nadie amplía solo: si cierras la TUI, la pausa espera. Al volver (o desde
  otra terminal) la ves igual y la puedes resolver. En el selector de
  sesiones aparece como `◇ pausada`.
- La línea de estado dice `◇ pausado: decide`.

## Limpiar el contexto (`/clear`)

Cada paso le reenvía al modelo toda la conversación: cuesta más y lo viejo
lo confunde. Escribe `/clear` y `Enter` para soltarla sin perder la tarea.
El modelo sigue con:

- las instrucciones y tu `AGENTS.md` (se vuelve a leer),
- el issue y los criterios acordados, si la sesión tiene uno,
- la rama y la lista de archivos cambiados.

No se borra nada: la conversación sigue a la vista, con la marca «Contexto
limpiado: de 84,0k a 6,0k tokens» (aproximado). El modelo, los permisos, la
rama y la revisión de Melba no cambian.

- `/clear todo` olvida también el issue, para empezar otro tema en la misma
  carpeta. La rama sigue siendo la misma, pero los commits y el PR ya no
  nombran el issue.
- Solo entre turnos: con un turno en curso o una tool esperando tu permiso,
  merlin no limpia y dice por qué. En la pausa por la ventana, `/clear` o `l`
  limpian y el turno sigue.
- Lo que decidiste de palabra y no está en el issue, los criterios o los
  archivos se olvida: repítelo en el mensaje siguiente si importa.

## Pestañas: Conversación, Actividad y Archivos

Con la caja de texto vacía, `1`–`4` cambian de pestaña; cada una recuerda
dónde la dejaste. (Para empezar un mensaje con un número, escribe antes un
espacio: no se envía.)

- **1 Conversación:** lo de siempre.
- **2 Actividad:** la sesión paso a paso, una fila por cosa que pasó: cuándo
  (minutos desde que empezó la sesión), quién (Tú, Merlin o una
  herramienta), qué, cuánto duró en una barra y si salió bien (`✓` / `✗`).
  `↑` / `↓` y `PgUp` / `PgDn` la recorren.

  ```text
   a los  quién        qué                                 dura
   00:00  Tú           pidió: arregla el test de pagos
   00:00  Merlin       pensó (paso 1)            ████     4,1 s
   00:04  Herramienta  Leyó tests/pagos.rs       ▏         3 ms ✓
   00:05  Tú           le diste permiso para correr: cargo test
   00:09  Herramienta  Corrió: cargo test        ██████   8,1 s ✗
  ```

- **3 Archivos:** cada archivo que la sesión leyó o cambió, con sus líneas
  `+` / `−` y cuántas veces. `↑` / `↓` eligen y `Enter` muestra (o esconde)
  su diff.

  ```text
   ✎ src/pagos.rs  +12 −3  cambiado 2 veces · leído 1 vez
   ◦ tests/pagos.rs  leído 1 vez
  ```

- **4 Sesiones:** el Inicio (abajo).

## Inicio: proyectos, agentes y lo que te espera (`ctrl-s`)

`ctrl-s` abre el **Inicio** en lugar de la conversación (en la cabecera se
marca la pestaña 4 Sesiones). Sirve para ver de un vistazo qué pasa en todos
tus proyectos y atender lo urgente sin entrar sesión por sesión. Con al
menos 100×30, Manolo acompaña arriba a la derecha:

```text
╭ Inicio ─────────────────────────────────────────────────────────────────╮
│ Agentes trabajando  ● ● ○  2 de 3 · 1 en fila                           │
│ Te esperan   1                                                          │
│   ◆ pagos · arregla el test de pagos — pide permiso                     │
│ Últimas 24 h  12 turnos · 1,2M entrada · 40,0k salida                   │
│                                                                         │
│  api   /repos/api  ⎇ main                                               │
│ › agrega el endpoint de reembolsos           quieta  lista para un mensaje │
│   refactor del cliente http              trabajando  Merlin está en ello │
│                                                                         │
│  pagos   /repos/pagos  ⎇ feat/12                                        │
│   arregla el test de pagos                te espera  pide permiso       │
│   sube la cobertura                         en fila  espera un lugar libre │
╰ ↑↓ elige · Enter abre · n sesión nueva · Esc vuelve ────────────────────╯
```

- **Agentes trabajando:** cuántos lugares están ocupados de los que permite
  `max-agents` ([configuracion.md](configuracion.md)) y cuántos turnos esperan
  en fila.
- **Te esperan:** las sesiones con un permiso o una pausa sin responder, en
  ámbar. La cabecera también lo avisa («4 Sesiones 1 te espera») aunque
  estés en otra sesión.
- **Últimas 24 h:** turnos terminados y tokens en todas tus sesiones. Son las
  últimas 24 horas, no el día del calendario.
- **Cada proyecto** con su carpeta y su rama de git, y sus sesiones (la más
  reciente arriba) con una etiqueta: `trabajando`, `te espera`, `pausada`,
  `en fila` o `quieta`. Una sesión de antes de reiniciar el daemon queda
  `quieta` y atenuada, con «solo lectura»: se puede ver, no continuar (las
  de un issue se retoman desde su tarea).
- `›` marca la sesión que estás viendo.
- `↑` / `↓` eligen y `Enter` abre esa sesión: ves su historia y lo que llega
  en vivo, y puedes aprobar, cancelar o escribirle. Lo que tenías escrito en
  la caja se queda.
- **Tareas:** lo que empezaste desde un issue (`#12 n`) aparece como tarea,
  primero en su proyecto, con su estado: `en curso`, `pausada` (sin agente,
  por ejemplo tras apagar el computador) o `en revisión` (con su PR). Si su
  agente trabaja o te espera, la etiqueta dice eso. Las sesiones de una tarea
  no se listan aparte.
  - `Enter` en una tarea pausada la **retoma** en una sesión nueva. Merlin ya
    sabe el issue, los criterios acordados, la rama, los archivos cambiados,
    cómo terminaron los últimos tests y el PR; no recibe la conversación
    vieja. Espera tu mensaje: hasta entonces no gasta.
  - Si la carpeta está en otra rama con cambios sin commit, no la retoma y te
    dice cuáles son.
  - `h` la marca **hecha** y `d` la **descarta** (con la caja vacía): sale de
    la lista. No borra nada; `#12 n` la reabre.
- `n` (con la caja vacía) abre una **sesión nueva** en el proyecto de la
  sesión elegida y pasa a ella.
- `#243 #244` en la caja y `r` abre una **sesión de refinamiento** de esas
  HU; `hijas #242` y `r`, de las hijas sin refinar de #242
  ([github.md](github.md#refinar-un-lote-de-hu-merlin-refine)).
- `Esc` o `ctrl-s` vuelven a la conversación.
- Se actualiza sola cuando una sesión empieza, termina, pregunta o entra en
  espera, sin gastar CPU mientras nada cambia. Aparecen también los
  proyectos registrados que aún no tienen sesiones ([proyectos.md](proyectos.md)).

## El panel (`ctrl-p`)

Con 100 columnas o más el panel está abierto a la derecha; `ctrl-p` lo cierra
y lo vuelve a abrir. Con 30 filas o más, Manolo va arriba del panel (ver
[Manolo](#manolo-el-estado-de-un-vistazo)). Con menos ancho, `ctrl-p` lo abre encima, a la derecha,
sin reacomodar el texto de debajo.

```text
 Memoria de trabajo
 ████████░░░░░░░░░░░░░░░░ 34 %
 68,0k de 200,0k tokens
 al 85 % Merlin para y te pregunta

 Último turno
 ██████████████████████▓▓
 █ Merlin 29,0 s  ▓ herramientas 3,0 s
 pasos █▃
 3,0k entrada (60 % caché) · 30 salida

 Sesión
 1 turno · 2 pasos
 Merlin 29,0 s · herramientas 3,0 s

 Escritos (1)
 ✎ src/pagos/cobro.rs

 Leídos (1)
 ◦ src/main.rs
```

- **Memoria de trabajo:** cuánto de la ventana de trabajo ocupa la
  conversación. Verde si va cómoda, naranja desde el 70 % y rojo desde el
  85 %, donde Merlin se detiene y te pregunta.
- **El turno** en curso (o el último): cómo se repartió el tiempo entre Merlin
  y las herramientas, una barrita por paso (más alta, más larga) y los tokens.
- **La sesión:** turnos, pasos y el tiempo total.
- **Archivos** que escribieron y leyeron las tools `fs.*` que salieron bien;
  `×3` dice que se tocó tres veces.

## Recorrer la conversación

- `Tab` pone un cursor sobre la última tarjeta de tool; `Tab` y `shift-Tab`
  lo mueven a la siguiente o la anterior, y la vista sube sola hasta ella.
  Pasada la última, `Tab` vuelve a la caja de texto. `Esc` suelta el cursor.
- `Enter` (con la caja vacía) despliega o pliega la tarjeta con el cursor:
  - `fs.edit` muestra el cambio, en rojo lo que quita (`-`) y en verde lo que
    pone (`+`).
  - `fs.write` muestra en verde lo que escribió.
  - `shell` muestra el comando entero; las demás, sus argumentos.
  - Debajo va el resultado completo, no solo las primeras 4 líneas. Si la
    tool devolvió más de lo que se guardó en la sesión, lo dice.
- `?` (con la caja vacía) abre la ayuda con todas las teclas; cualquier
  tecla la cierra.
- El borde inferior de la caja muestra las 2–3 teclas que sirven en ese
  momento: con una pregunta pendiente, `y aprueba · n niega`; con una
  tarjeta elegida, cómo desplegarla; escribiendo, cómo hacer otra línea.

## Lo que dice contra lo que hizo

Al cerrar un turno, merlin compara lo que el agente afirma en su texto final
con las tools que de verdad terminaron bien en la sesión, sin modelo:

| Si dice que… | hace falta |
| --- | --- |
| hizo un commit | un `git.commit` (o `git commit` por `shell`) que terminó bien |
| corrió los tests / pasan | un comando de tests por `shell` |
| formateó el código | un comando fmt por `shell` |
| agregó un test | una escritura en un archivo de tests |
| abrió el PR | un `pr.open` que terminó bien |

Si algo no cuadra, aparece un aviso antes del resumen: «⚠ Lo que dice no
cuadra con lo que hizo: dice que hizo un commit; ningún git.commit terminó
bien». Queda en la sesión (`ClaimsUnbacked`). merlin no corrige nada: te
avisa para que no confíes en un «listo» sin evidencia. Las oraciones que
niegan o dejan algo para después («el commit no se completó aún») no
cuentan.

## Revisar con Melba (`ctrl-r`)

Melba es la revisora adversarial: lee el cambio de la rama sin ver la
conversación del agente y busca cómo romperlo ([ADR-0018](../adr/0018-melba-v0.md)).

- **`ctrl-r`** pide una revisión del cambio de la carpeta de la sesión. La
  revisión se abre en **su propia sesión** (la cabecera dice `Melba ·
  revisión`): ves qué revisa, el riesgo, el modelo y cuántos hallazgos lleva.
  Al terminar, los hallazgos quedan **agrupados por severidad** (críticos,
  altos, medios, bajos) y los de fuera del cambio, aparte, como
  **sugerencias**. En el modo detallado se ve también el repro y cuántos
  reportes rechazó o descartó el harness.
- Si la sesión salió de un issue con **criterios de aceptación**, Melba
  responde cada uno ([ADR-0023](../adr/0023-criterios-verificados.md)): la
  tarjeta los lista como `✓ cumple`, `✗ no cumple` o `? sin aclarar`. Uno que
  no se cumple muestra el porqué; uno que se cumple, el `archivo:línea` del
  cambio que lo prueba (en el modo detallado). Un `no cumple` rechaza el
  cambio aunque no haya hallazgos, y un `sin aclarar` lo deja con
  observaciones. `merlin melba` imprime lo mismo, una línea por criterio
  antes de los hallazgos.
- En la sesión de Melba, **`ctrl-r` vuelve** a la sesión que hizo el cambio.
- En la sesión del cambio queda una **tarjeta con el veredicto**: rechaza,
  con observaciones, sin hallazgos o revisión superficial; cuántos hallazgos
  y sugerencias, cuántos archivos leyó y el costo (en tokens hasta que el
  monitor ponga los US$).
- Con `Tab` eliges la tarjeta. **`Enter`** abre la revisión y **`p`** le
  pasa los hallazgos al agente como un mensaje tuyo: lo decides tú, Melba no
  lo hace sola. El mensaje le pide comprobar cada uno y corregir los reales.
- Si el cambio siguió después de la revisión (otra huella), la tarjeta dice
  **desactualizada**. Pasar esos hallazgos pide confirmar con otra `p`.
- Cuando el cambio es de riesgo medio, merlin **sugiere** la revisión con una
  tarjeta (`Enter` o `ctrl-r` la lanzan); con riesgo alto la lanza solo. Se
  configura en `ctrl-o` (`melba.auto.*`).

## Teclas

La TUI nombra las teclas como tu sistema. En esta guía van como en Linux;
en macOS se ven con los símbolos del Mac:

| Tecla | macOS | Linux |
| --- | --- | --- |
| control | `⌃S` | `ctrl-s` |
| opción / alt | `⌥⏎` | `alt-Enter` |
| Enter | `⏎` | `Enter` |
| mayúscula | `⇧Tab` | `shift-Tab` |

En el Mac, **⌃ es la tecla control, no ⌘**: la app de terminal se queda con ⌘
(copiar, pegar, pestañas) y no se la pasa a merlin. La primera vez que abres
la TUI te lo recuerda, y la ayuda (`?`) también.

| Tecla | Hace |
| --- | --- |
| `Enter` | Envía el mensaje. Si el agente está trabajando, queda en cola y corre al terminar el turno. Con la caja vacía y una tarjeta elegida, la despliega o pliega. |
| `alt-Enter` · `ctrl-j` | Nueva línea sin enviar. |
| `←` `→` · `Home` `End` | Mueven el cursor en la caja (`ctrl-a` / `ctrl-e` también). |
| `ctrl-u` · `ctrl-w` · `alt-Backspace` | Borran hasta el principio de la línea · la palabra anterior. |
| `↑` / `↓` | Con la caja vacía, recorren los mensajes que enviaste en la sesión. Con varias líneas, mueven el cursor entre ellas. |
| `Tab` / `shift-Tab` | Recorren las tarjetas de tools y de Melba. |
| `ctrl-r` | Revisa el cambio con Melba; en la sesión de Melba, vuelve a la del cambio. |
| `p` | Con una tarjeta de Melba elegida, le pasa los hallazgos al agente. |
| `s` / `n` / `e` | Sí, no o «explícame más» a la tool que espera permiso (con la caja de texto vacía). |
| `s` / `c` / `x` | Aprobar, corregir o saltar los criterios que propone el agente (fase Definir). |
| `a` / `t` | En una pausa por la ventana de trabajo, amplía o termina (con la caja vacía). |
| `Esc` | Suelta la tarjeta elegida; si no hay, cancela el turno en curso o saca de la cola el que espera lugar. |
| `?` | Ayuda con todas las teclas (con la caja vacía). |
| `ctrl-t` | Despliega o pliega el pensamiento. |
| `ctrl-p` | Abre o cierra el panel de tiempos, tokens y archivos. |
| `ctrl-o` | Abre o cierra la configuración: agentes, contexto, tema, detalle, el modelo por defecto con `m` ([modelos.md](modelos.md)) y la cuenta de GitHub con `g` (ver [configuracion.md](configuracion.md#desde-la-tui-el-panel-de-configuración)). |
| `1`–`4` | Cambian de pestaña (con la caja vacía): conversación, actividad, archivos, sesiones. |
| `ctrl-s` | Abre o cierra el Inicio; con él abierto, `↑`/`↓` eligen, `Enter` cambia de sesión y `n` abre una nueva. |
| `PgUp` / `PgDn`, `shift-↑` / `shift-↓` | Sube o baja por la conversación. |
| `End` | Con la caja vacía, vuelve al final y sigue lo que va llegando. |
| `ctrl-d` | Cambia entre frases simples y detalle técnico; queda guardado. |
| `ctrl-c` dos veces | Sale de la TUI. El agente **no** se detiene: sigue en el daemon. |

Las letras siempre escriben: `y`, `n` y `?` solo hacen otra cosa con la caja
vacía. Pegar texto con saltos de línea no lo envía: el texto queda en la caja,
con sus líneas, y decides tú cuándo pulsar `Enter`. La caja crece hasta 6
líneas; con más, se desplaza siguiendo el cursor.

El historial sale de la sesión, no de la TUI: al reabrir una sesión (o desde
otra terminal), `↑` trae los mismos mensajes.

## Cerrar y volver

La TUI no guarda nada propio: todo lo que ves viene del daemon. Puedes cerrarla
a mitad de un turno (`ctrl-c` dos veces) y el agente sigue trabajando. Vuelve
con `merlin --session <id>` y verás todo lo que pasó mientras tanto, con el
turno siguiendo en vivo. Si te habías ido con una pregunta de permiso
pendiente, sigue ahí esperando tu `y` o `n`. Abrir la misma sesión en dos
terminales muestra lo mismo en las dos.

Lo que el modelo estaba escribiendo cuando volviste aparece completo al
terminar ese paso (el texto a medias no se guarda).

## Si la conexión se corta

- **Si la TUI se queda atrás** (por ejemplo, la terminal estuvo pausada), la
  línea de estado dice `atrasado, poniéndose al día` y la TUI recupera sola lo
  que se perdió, sin huecos ni repetidos.
- **Si el daemon se cae**, la línea de estado dice `desconectado,
  reconectando…` y la TUI lo vuelve a levantar sola, reintentando cada vez
  más espaciado (hasta cada 5 s). Al volver, rehace la sesión desde la base
  de datos.
- **Un turno que estaba en curso cuando el daemon se cayó** no puede seguir:
  el agente murió con el daemon. Se ve como `⚠ interrumpido`; su pregunta
  de permiso, si tenía, ya no se puede responder, y `Esc` no hace nada.

## Límites de esta versión

- Una sesión de antes de reiniciar el daemon se puede **ver**, pero no
  continuar: al enviar, la TUI muestra «sesión sin agente vivo en este daemon».
  Para seguir, abre una sesión nueva (`merlin`).
