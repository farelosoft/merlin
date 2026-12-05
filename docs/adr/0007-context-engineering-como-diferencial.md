# ADR-0007: El contexto se ensambla, se mide y se versiona (context engineering como diferencial)

- **Estado:** Aceptado (2026-12-05)
- **Fecha:** 2026-12-05
- **Decide:** Fabio
- **Relacionado:** ADR-0008, ADR-0009, ADR-0010, #14, #28, `design/architecture.md#8`, `crates/merlin-core/src/context.rs`

## Contexto

Un agente es un loop que, en cada paso, le reenvía al modelo todo lo que debe saber (ver el HLD, "Un turno"). Lo único que el modelo sabe de tu proyecto es lo que entra en esa petición. Por eso la calidad del resultado y el costo dependen sobre todo de **qué** se le manda, en **qué orden** y **cuánto**, y no del modelo. Los harness comerciales tratan el contexto como una conversación que crece hasta que se llena. Ahí está la ventaja que puede tomar merlin.

Hoy (`context.rs`, "context pack v0") el contexto es: instrucciones base, luego `AGENTS.md` y luego la conversación completa, sin presupuesto por sección.

## Opciones

1. **Conversación que crece y se resume al llenarse** (lo habitual): simple, pero la calidad cae a medida que crece y el costo sube en cada paso.
2. **Contexto ensamblado por secciones con presupuesto**: el harness arma cada petición a partir de piezas con dueño y tope de tokens, y los prompts se tratan como código (versionados y medidos).

## Decisión

Opción 2. Un **context pack** es la receta de lo que ve un agente según su rol. Sus secciones, en orden estable para aprovechar el caché del proveedor:

| # | Sección | Fuente | Estabilidad |
| --- | --- | --- | --- |
| 1 | Tools (allowlist del rol) | registro de tools | fija en la sesión |
| 2 | Instrucciones del rol | prompts versionados en el repo de merlin | fija |
| 3 | Perfil del proyecto | `merlin.toml` + guías (ADR-0011) | fija |
| 4 | **Artefactos de la HU**: criterios, ADR, HLD/diagrama | documentos exigidos por la puerta (ADR-0010) | fija en la tarea |
| 5 | Estado de la tarea: obligaciones, decisiones, archivos tocados, siguiente paso | registro de la tarea (ADR-0009) | cambia poco |
| 6 | Lecciones (v0.3) | memoria | cambia poco |
| 7 | Conversación reciente | eventos | volátil |

Reglas:

- **Cada sección tiene presupuesto** (objeto de dominio `ContextBudget`). El harness lo hace cumplir y la status line muestra cuánto usa cada una.
- **Los documentos son contexto, no burocracia.** Los artefactos que la puerta exige (ADR-0010) son justamente lo que entra en la sección 4: escribirlos una vez evita volver a explicarle el proyecto al agente en cada sesión.
- **Las salidas grandes no entran**: va un resumen y un handle (esto ya existe).
- **Los prompts se versionan y se miden**: un cambio de prompt es un PR con evals (v0.2) que comparan calidad, tokens y costo contra la versión anterior.

## Consecuencias

- Retomar una tarea no depende de la conversación vieja: se rearma con las secciones 1 a 5 (ADR-0009).
- El costo por paso queda acotado y es predecible (ADR-0008).
- Hay trabajo nuevo: el ensamblador de secciones, la medición por sección y la infraestructura de evals.
- Verificación: con el simulador (#28) sobre sesiones reales, el context pack debe usar menos tokens por tarea resuelta que la conversación lineal, sin bajar la tasa de éxito.

## Decisiones de la revisión

Respuestas a las preguntas abiertas (#33, 2026-12-05). Mandan sobre el resto del documento si algo choca.

- **Prompts:** archivos `.md` en el repo de merlin, revisados en PR y medidos con evals, compilados en el binario. Un proyecto puede sobrescribir uno con su propio archivo, y cada sesión registra qué versión de cada prompt usó.
- **Presupuesto por sección:** sale de correr el simulador (#28) sobre sesiones reales. Hasta entonces se usan valores provisionales.
