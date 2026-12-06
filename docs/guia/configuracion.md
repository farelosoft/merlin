# Configuración global

La configuración global vale para todos tus proyectos. La guarda el daemon
(en `~/.merlin/merlin.db`) y se cambia con un comando, sin editar archivos.
Los cambios se aplican en el momento, sin reiniciar nada.

```sh
merlin config                        # muestra cada opción, su valor y para qué sirve
merlin config set max-agents 5       # la cambia
```

Un valor que no es válido se rechaza con un mensaje que dice qué se espera.

## Opciones

| Opción | Por defecto | Qué hace |
| --- | --- | --- |
| `max-agents` | `3` | Cuántos agentes trabajan a la vez, sumando todas las sesiones y proyectos (de 1 a 32). |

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
