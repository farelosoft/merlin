# ADR-0008: merlin trabaja con una ventana propia, más chica que la del modelo

- **Estado:** Propuesto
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

## Decisión (propuesta)

Opción 2.

- `ventana_de_trabajo = min(ventana del modelo, presupuesto del proyecto o de la tarea)`. El valor por defecto sale de medir con #28.
- Al **85 % de la ventana de trabajo**, el turno no falla: queda **en pausa** (un estado nuevo del turno, guardado como evento) y merlin ofrece las acciones que apliquen, cada una con su costo estimado:

| Acción | Qué hace | Cuándo conviene |
| --- | --- | --- |
| **Limpiar** | Saca salidas viejas de tools (ya están en `artifacts`, recuperables por handle) | Mucho ruido de `grep`/`shell` |
| **Compactar** | Resume las etapas cerradas y conserva obligaciones y decisiones (#14) | Conversación larga pero sigue la misma tarea |
| **Dividir** | Cierra un trozo de la tarea con su paquete de traspaso y abre una subtarea con contexto limpio (ADR-0009) | La tarea creció más de lo previsto |
| **Ampliar** | Sube la ventana de trabajo hasta el tope del modelo, mostrando el costo extra | Excepción consciente |

- En modo autónomo (sin humano mirando), la política del proyecto elige la acción por defecto (por ejemplo, limpiar y luego compactar).
- El límite duro del modelo se mantiene como red de seguridad.

## Consecuencias

- El costo por paso tiene techo y es visible antes de pasarlo.
- Pausar ya no es perder: se combina con la reanudación de tareas (ADR-0009).
- Cambia el dominio: `TurnState` gana un estado de pausa por presupuesto, y el protocolo, un evento para ofrecer y resolver la acción (campos opcionales; v1 sigue siendo compatible).
- Verificación: en #28, para las mismas tareas, comparar costo y éxito con ventana del modelo vs. ventana de trabajo.

## Preguntas abiertas

1. ¿La ventana de trabajo se define por proyecto, por tarea o por ambos (el de la tarea manda)?
2. En modo autónomo, ¿qué acción es la segura por defecto?
3. ¿Esto entra en M2 (el daemon ya tiene que saber pausar) o se deja el corte actual y se hace junto con #14?
