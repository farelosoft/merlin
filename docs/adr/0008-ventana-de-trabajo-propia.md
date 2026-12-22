# ADR-0008: merlin trabaja con una ventana propia, más chica que la del modelo

- **Estado:** Aceptado (2026-12-05)
- **Fecha:** 2026-12-05
- **Decide:** Fabio
- **Relacionado:** ADR-0007, ADR-0009, #14 (compactación), #28 (simulador de costo)

## Contexto

Hoy el turno se corta al 85 % de la ventana **del modelo** (`AgentConfig::context_limit`). Si el modelo acepta 1M de tokens, merlin deja crecer la conversación hasta ~850k. Eso tiene tres problemas:

1. **Costo**: cada paso reenvía todo el historial. Un paso con 800k de entrada cuesta muchísimas veces más que uno con 80k. El caché ayuda, pero la lectura cacheada también se cobra.
2. **Calidad**: con contextos muy largos los modelos atienden peor lo del medio (*context rot*). Más contexto no es mejor contexto.
3. **Pereza humana**: como reexplicarle todo al agente cuesta, uno deja crecer la conversación en vez de limpiarla. El dolor real es reanudar, no la falta de espacio.

## Opciones

1. **Usar la ventana del modelo** (como hoy): sin trabajo extra, pero caro y la calidad se degrada.
2. **Ventana de trabajo de merlin** configurable (por ejemplo 200k aunque el modelo acepte 1M) y, al llegar al umbral, **ofrecer acciones** en vez de cortar.
3. **Compactar siempre en automático** sin preguntar: cómodo, pero el resumen puede perder justo lo importante sin que nadie lo note.

## Decisión

Opción 2.

- `ventana_de_trabajo = min(ventana del modelo, valor de la tarea, del proyecto o global)`: manda el más específico. El valor global por defecto sale de medir con #28.
- Al **85 % de la ventana de trabajo**, el turno no falla: queda **en pausa** (un estado nuevo del turno, guardado como evento) y merlin ofrece las acciones que apliquen, cada una con su costo estimado:

| Acción | Qué hace | Cuándo conviene |
| --- | --- | --- |
| **Limpiar** | Saca salidas viejas de tools (ya están en `artifacts`, recuperables por handle) | Mucho ruido de `grep`/`shell` |
| **Compactar** | Resume las etapas cerradas y conserva obligaciones y decisiones (#14) | Conversación larga pero sigue la misma tarea |
| **Dividir** | Cierra un trozo de la tarea con su paquete de traspaso y abre una subtarea con contexto limpio (ADR-0009) | La tarea creció más de lo previsto |
| **Ampliar** | Sube la ventana de trabajo hasta el tope del modelo, mostrando el costo extra | Excepción consciente |

- En modo autónomo (sin humano mirando): limpiar y, si no alcanza, pausar y esperar al humano.
- El límite duro del modelo se mantiene como red de seguridad.

## Consecuencias

- El costo por paso tiene techo y es visible antes de pasarlo.
- Pausar ya no es perder: se combina con la reanudación de tareas (ADR-0009).
- Cambia el dominio: `TurnState` gana un estado de pausa por presupuesto, y el protocolo, un evento para ofrecer y resolver la acción (campos opcionales; v1 sigue siendo compatible).
- Verificación: en #28, para las mismas tareas, comparar costo y éxito con ventana del modelo vs. ventana de trabajo.

## Decisiones de la revisión

Respuestas a las preguntas abiertas (#33, 2026-12-05). Mandan sobre el resto del documento si algo choca.

- **Dónde se configura:** tres niveles, global por defecto, `merlin.toml` del proyecto y la tarea. Manda el más específico, y nunca supera la ventana del modelo.
- **Modo autónomo:** primero limpiar (sin pérdida: las salidas siguen en `artifacts`). Si no alcanza, la tarea se pausa con su registro al día y espera al humano. Nunca se compacta sin que alguien lo vea.
- **Alcance en M2:** pausa mínima. El turno gana el estado de pausa y el protocolo, el evento para ofrecer y resolver la acción, con solo **Ampliar** y **Terminar** (abrir una sesión nueva). Limpiar, compactar y dividir llegan después con #14 y las tareas, sin volver a tocar el protocolo.

## Enmienda 1 (2026-12-22): limpiar el contexto sin perder la tarea (#270)

- **Decide:** Fabio. **Contexto:** la conversación acumulada encarece cada paso y contamina al modelo; abrir otra sesión pierde el issue y los criterios.
- **Qué cambia.** «Limpiar» ya no saca solo salidas viejas de tools: suelta toda la conversación y sigue con un resumen de la tarea. Está en la pausa del 85 % y, cuando la persona quiera, entre turnos (`/clear`).
- **El resumen lo arma el harness, sin modelo:** issue, criterios acordados y PR desde los eventos; rama y archivos cambiados desde git. En la pausa se suman lo que la persona pidió en el turno y lo último que dijo el agente. Un modelo que resuma sigue siendo #14.
- **Protocolo (aditivo en v1).** Comando `ClearContext { session, all }` y evento `ContextCleared { turn, before, after, kept_task }`. En una pausa, el evento es también la decisión: no hay `PauseResolved`. Los tokens de después son una estimación en proporción al tamaño.
- **`/clear todo`** olvida además el issue y sus criterios, también para Melba y `pr.open`, y sale de Definir. La rama se queda.
- **No se borra nada** del store. Una revisión de Melba no se limpia: su contexto es el paquete.
- **Se paga:** la llamada siguiente no aprovecha la caché de la conversación, y lo acordado de palabra se pierde si no quedó en el issue, los criterios o los archivos.
- **Autónomo:** sin cambios; nadie limpia sin una persona hasta tener las tareas (ADR-0009).
