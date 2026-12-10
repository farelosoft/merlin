# Configuración global

La configuración global vale para todos tus proyectos. La guarda el daemon
(en `~/.merlin/merlin.db`) y se cambia con un comando, sin editar archivos.
Los cambios se aplican en el momento, sin reiniciar nada.

```sh
merlin config                        # muestra cada opción, su valor y para qué sirve
merlin config set max-agents 5       # la cambia
```

Un valor que no es válido se rechaza con un mensaje que dice qué se espera.

## Desde la TUI: el panel de configuración

Sin salir de la TUI, `⌃O` (`ctrl-o` en Linux) abre el panel:

```
╭─ Configuración ──────────────────────────────────────────╮
│ ▸ Agentes a la vez      ◂ 3 ▸                            │
│   Ventana de contexto     200 000                        │
│   Tema                    auto                           │
│   Detalle de la TUI       simple                         │
│                                                          │
│ Agentes trabajando a la vez (1 a 32); los turnos de más  │
│ esperan su lugar                                         │
╰ ↑↓ elige · ←→ cambia · ⏎ escribe · Esc cierra ───────────╯
```

- `↑ ↓` eligen la opción; abajo se explica qué hace y, si la cambiaste, cuál
  es su valor por defecto.
- `← →` recorren los valores: las listas dan la vuelta; los números van de
  uno en uno (`max-agents`) o por valores redondos (`work-window`: 128 000,
  200 000, 256 000…).
- `⏎` en un número deja escribirlo exacto; `⏎` lo guarda y `Esc` lo deja como
  estaba.
- Cada cambio se guarda al momento, igual que con `merlin config set`. El tema
  y el detalle cambian en vivo en la pantalla.
- Si el daemon rechaza un valor, el panel muestra su mensaje en rojo y vuelve
  al valor guardado.
- Si el repo de la sesión fija `work_window` en su `merlin.toml`, el panel lo
  dice: ahí manda el del repo.
- `Esc` o `⌃O` lo cierran. La API key no aparece: sigue en el llavero.

## Opciones

| Opción | Por defecto | Qué hace |
| --- | --- | --- |
| `max-agents` | `3` | Cuántos agentes trabajan a la vez, sumando todas las sesiones y proyectos (de 1 a 32). |
| `work-window` | `200000` | Tokens de contexto que usa merlin como máximo, aunque el modelo acepte más (de 8000 a 10000000). |
| `theme` | `auto` | Colores de la TUI: `auto` (según el fondo de tu terminal), `oscuro` o `claro`. Ver [tui.md](tui.md#colores-y-tema). |
| `tui-detail` | `simple` | Cómo cuenta la TUI lo que hace merlin: `simple` (frases en español) o `detallado` (nombre de la tool, argumentos y comando). |
| `tui.manolo` | `auto` | Cómo se dibuja Manolo entero: `auto` (la TUI le pregunta a la terminal al arrancar), `graficos` (protocolo Kitty: Kitty, Ghostty, WezTerm), `bloques` (medios bloques, cualquier terminal con color) o `apagado` (solo la piedra). Ver [tui.md](tui.md#manolo-el-estado-de-un-vistazo). |

## `max-agents`: cuántos agentes a la vez

Más agentes a la vez no siempre es mejor: cada uno es trabajo que tienes que
revisar, gasta cuota del proveedor y memoria. Por eso hay un tope.

- Si ya trabajan `max-agents` agentes y mandas un mensaje en otra sesión, ese
  turno **queda en espera**: la TUI muestra `⏸ en espera` y
  `en espera de lugar: 3 de 3 agentes trabajando · «tu mensaje» · Esc la saca`.
- Arranca solo cuando otro termina, en orden de llegada.
- `Esc` lo saca de la cola sin correrlo.
- Un agente que espera tu aprobación sigue ocupando su lugar.
- Subir el tope despierta enseguida a los que esperan. Bajarlo no corta a
  nadie: los que sobran terminan su turno y no se reemplazan.

## `work-window`: la ventana de trabajo

Cada llamada al modelo le manda la conversación entera: cuanto más larga,
más cara y, pasado cierto punto, peor responde. La **ventana de trabajo** es
el tope que fija merlin, por debajo del que acepta el modelo.

- Al **85 %** de la ventana de trabajo el turno **se pausa** y te deja
  elegir: ampliar o terminar (ver [tui.md](tui.md#pausa-por-la-ventana-de-trabajo)).
  La línea de estado de la TUI muestra cuánto va: `ventana 34 % de 200,0k`
  (amarilla desde el 70 %, roja desde el 85 %).
- `200000` es un valor provisional: se ajustará cuando tengamos datos reales
  de costo (#28).
- Un repo puede fijar la suya en su `merlin.toml`, y **manda sobre la
  global**:

  ```toml
  [context]
  work_window = 128000
  ```

- Nunca pasa de la ventana del modelo. Si pides más, se usa la del modelo y
  la conversación lo avisa al principio:
  `⚠ la ventana de trabajo pedida (2000000 tokens) supera la del modelo: se usa la del modelo, 1000000 tokens`.
- Un valor fuera de rango en `merlin.toml` impide abrir la sesión y el
  mensaje dice qué se espera.
- El cambio vale para las sesiones nuevas; las abiertas siguen con la suya.
- `merlin run` usa la misma configuración.
