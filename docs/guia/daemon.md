# El daemon (`merlind`)

merlin trabaja con un proceso de fondo, `merlind`, que guarda las sesiones y
(desde M2) corre los agentes. Las interfaces (`merlin`, la TUI y luego la web)
se conectan a él. Así puedes cerrar una ventana sin perder el trabajo.

## No tienes que lanzarlo

Cualquier comando de `merlin` que lo necesite lo levanta si no está corriendo:

```sh
merlin sessions     # lista las sesiones; la primera vez arranca el daemon
merlin project list # lista los proyectos (ver proyectos.md)
merlin config       # configuración global (ver configuracion.md)
```

Hay **un solo daemon por usuario**. Si se lanza otro, termina enseguida con un
mensaje y el que ya corría sigue igual:

```text
merlind: ya hay un daemon corriendo (pid 4242) en /Users/tu/.merlin; este termina y el otro sigue
```

## Varias ventanas a la vez

Puedes seguir la misma sesión desde varias interfaces (por ejemplo, la TUI y
otra terminal): todas ven los mismos eventos, en el mismo orden. Si una se
queda atrás (una terminal pausada, una conexión lenta), solo esa se atrasa:
el agente y las demás siguen a su ritmo. Cuando vuelve, se pone al día desde
la base de datos sin perder ni repetir nada. El texto que el modelo va
escribiendo en vivo se ve mientras llega; al reconectar aparece ya completo.

## Aprobar desde cualquier ventana

Cuando el agente quiere usar una tool que pide permiso (escribir archivos,
correr comandos), la pregunta aparece en **todas** las interfaces conectadas a
esa sesión. Basta con que una responda aprobar o negar: el turno sigue y todas
ven la respuesta.

- Si nadie está conectado, el agente **espera**: no aprueba ni niega por su
  cuenta. Cuando abres una interfaz, ves la pregunta pendiente y la respondes.
- Solo cuenta la primera respuesta. Si otra ventana responde después, recibe
  un error y no cambia nada.
- Si niegas, la tool no se ejecuta y el agente busca otro camino.

## Cancelar un turno

Si el agente va por un camino equivocado (o caro), puedes **cancelar** el turno
desde cualquier interfaz conectada, en cualquier momento:

- Si el modelo está respondiendo, se corta la respuesta.
- Si hay comandos corriendo, mueren al instante, con todos los procesos que
  hayan lanzado (por ejemplo, un `cargo test` y sus hijos).
- Si había una pregunta de permiso esperando, se cierra sin respuesta.

El turno queda como **cancelado** en el historial y todas las ventanas lo ven.
La sesión sigue: escribe el siguiente mensaje y el agente continúa con lo que
ya sabe (verá que el turno anterior se canceló). Lo que ya escribió en disco
antes de cancelar se queda como está.

Si no hay ningún turno en curso, cancelar responde con un error y no cambia
nada.

## Dónde vive

Todo está en `~/.merlin` (o en `$MERLIN_HOME`), una carpeta que solo tu
usuario puede leer (`0700`):

| Archivo | Qué es |
| --- | --- |
| `merlind.sock` | Socket por donde hablan las interfaces. Permisos `0600`: solo tu usuario. |
| `merlind.lock` | Garantiza un solo daemon; guarda su pid. |
| `merlind.log` | Mensajes del daemon cuando lo levanta `merlin`. |
| `merlin.db` | Sesiones y eventos (SQLite). |

Si el daemon muere de golpe, deja el socket; el siguiente lo reemplaza solo.
Si en esa ruta hay un archivo que no es un socket, el daemon no lo borra y te
pide moverlo.

## Detenerlo

```sh
kill "$(cat ~/.merlin/merlind.lock)"
```

Termina limpio: borra el socket y suelta el lock. El próximo comando de
`merlin` lo vuelve a levantar.

## Variables

- `MERLIN_HOME`: carpeta de merlin (por defecto `~/.merlin`).
- `MERLIN_DAEMON`: ruta del binario `merlind` (por defecto, el que está junto a
  `merlin` o el del `PATH`).
