# Spike: dolores de los desarrolladores con agentes de código

- **Fecha:** 2026-12-05
- **Pregunta:** ¿qué duele hoy al trabajar con agentes de código (Claude Code, Cursor, Copilot y similares) que merlin pueda resolver mejor por diseño?
- **Resultado:** seis oportunidades (A–F). Las decisiones que salen de aquí están en los ADR 0007 a 0012.

## Dolores observados

1. **Contexto que se pierde.** Al hacer `/clear` o al llenarse la ventana, el agente olvida en qué iba. Reexplicar cuesta tanto que uno deja crecer la conversación, y eso sube el costo y baja la calidad.
2. **Instrucciones que se olvidan.** Lo que el usuario pidió al principio ("no toques la API pública") desaparece tras una compactación, y nadie se da cuenta.
3. **"Listo" sin pruebas.** El agente dice que terminó sin haber corrido los tests, o con tests que no prueban lo pedido.
4. **Costo invisible.** No se sabe cuánto cuesta una tarea hasta que llega la factura, ni qué parte del contexto se lleva el gasto.
5. **Revisar es el cuello de botella.** El agente produce más rápido de lo que el humano revisa, y los agentes en paralelo multiplican el problema.
6. **Reglas que no se cumplen.** Las convenciones en un `.md` largo se ignoran a medida que crece el contexto, y los errores se repiten entre sesiones.

## Oportunidades

| Id | Idea | Dolor | Decisión |
| --- | --- | --- | --- |
| A | **Tareas como hilos de contexto**: la unidad es la tarea, no la conversación; se pausa y se retoma sin reexplicar | 1 | ADR-0009, ADR-0008 |
| B | **Registro de obligaciones con procedencia**: lo pedido vive fuera de la conversación y sobrevive a la compactación | 2 | ADR-0009 |
| C | **"Listo" con evidencia**: una tarea solo se cierra con sensores en verde y criterios de aceptación verificados | 3 | ADR-0010, ADR-0011 (sensores del perfil), ADR-0013 (`pre_finish`) |
| D | **Costo visible y acotado**: costo por sección del contexto, ventana de trabajo propia, simulador | 4 | ADR-0007, ADR-0008, #14, #28 |
| E | **Paquete de revisión + agentes en paralelo**: cada tarea llega como un PR con resumen, decisiones y evidencia, aislada en su worktree | 5 | ADR-0012 |
| F | **Reglas ejecutables + lecciones**: las convenciones que se pueden verificar pasan a sensores; el resto, a lecciones con evidencia | 6 | ADR-0013 (guardrails); lecciones en v0.3 (`design/architecture.md#5`) |

## Lo que falta validar

- Medir con sesiones reales (#28) cuánto ahorra una ventana de trabajo chica sin bajar la tasa de éxito.
- Probar la puerta de preparación en un repo real y ver si reduce el retrabajo o solo agrega fricción.
