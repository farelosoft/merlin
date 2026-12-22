# ADR-0009: La tarea es la unidad de trabajo, y se puede pausar y retomar

- **Estado:** Aceptado (2026-12-05)
- **Fecha:** 2026-12-05
- **Decide:** Fabio
- **Relacionado:** ADR-0003, ADR-0007, ADR-0008, ADR-0012, #19, `design/pains-and-opportunities.md` (ideas A y B)

## Contexto

Hoy la unidad es la **sesión**: una conversación con el modelo. Si se llena o la cierras, lo hecho queda en el store, pero el agente nuevo no sabe en qué ibas y hay que contextualizarlo otra vez. Ese costo es el que lleva a dejar crecer el contexto (ADR-0008) o a hacer `/clear` y perder el hilo.

Lo que importa al humano no es la conversación, es la **tarea**: "implementar la HU-12". Una tarea puede necesitar varias sesiones, varios agentes y varios días.

## Opciones

1. **Seguir con sesiones sueltas**: el usuario guarda el hilo en su cabeza o en notas.
2. **Tarea como entidad de dominio** que agrupa sesiones y lleva un **registro vivo** que sobrevive a cualquier corte.

## Decisión

Opción 2. Una `Task` tiene:

- **Identidad y vínculo**: proyecto, HU de origen (issue de GitHub o Jira), rama y worktree (ADR-0012).
- **Estado**: `Borrador → Lista → En curso ⇄ Pausada → En revisión → Hecha` (o `Descartada`). Solo pasa a `Lista` si cumple la puerta (ADR-0010).
- **Registro de la tarea** (el "paquete de traspaso"), actualizado por el harness en cada cierre de turno y no por la memoria del modelo:
  - objetivo y criterios de aceptación,
  - **obligaciones** abiertas (lo que el usuario pidió y falta cumplir) y su procedencia (de qué mensaje salió),
  - decisiones tomadas (con enlace a ADR si aplica),
  - archivos tocados y estado de los sensores (build, tests),
  - siguiente paso.
- **Sesiones**: una lista de las conversaciones que trabajaron en ella. Todas siguen en el store.

**Pausar** es posible en cualquier momento (cerrar la TUI, contexto lleno, fin del día) y siempre deja el registro al día. **Retomar** abre una sesión nueva con el context pack (ADR-0007) armado desde el registro y los artefactos, no desde la conversación vieja. Así se arranca liviano y sin reexplicar.

## Consecuencias

- Retomar cuesta un context pack (decenas de miles de tokens), no el historial entero.
- El usuario puede ver qué falta de cada tarea sin leer la conversación.
- Impacto inmediato: el protocolo y los eventos necesitan un campo opcional `task` **antes** de construir el daemon (#19), para no rehacerlo. Es compatible con v1 porque los campos nuevos son opcionales.
- Hay un riesgo: si el registro se desactualiza, retomar arranca mal. Por eso se actualiza en cada cierre de turno, y los turnos reconstruyen el estado desde eventos, no desde lo que el modelo "recuerda".
- Verificación: el criterio de M2 se amplía a "cerrar a mitad de una tarea, volver al día siguiente y que el agente siga sin reexplicar nada".

## Decisiones de la revisión

Respuestas a las preguntas abiertas (#35, 2026-12-05). Mandan sobre el resto del documento si algo choca.

- **Quién escribe el registro:** los dos. El harness llena lo determinista desde los eventos (archivos tocados, sensores, aprobaciones). Un modelo barato propone lo que requiere juicio (resumen, siguiente paso, obligaciones) con un esquema fijo, y el harness lo valida: por ejemplo, que cada obligación cite el mensaje de origen.
- **Dónde vive la HU:** el tracker (GitHub Issues o Jira) es la fuente de verdad. merlin guarda una copia en el store para trabajar sin red y como contexto, y sincroniza estado y enlaces a PR de vuelta.
- **Campo `task` en el protocolo:** entró antes de #19 (PR #30), junto con `project`.

## Enmienda 1 (2026-12-22): primera entrega (#273, #274)

- **Identidad:** `dueño/repo#issue`. Abrir el mismo issue sigue la misma tarea. Una sesión sin issue no tiene tarea.
- **Estado guardado:** abierta, en revisión, hecha o descartada (tabla `tasks`). «En curso» y «pausada» se calculan según haya un agente vivo, así un daemon que se cae no deja tareas «en curso» para siempre. No hay «Borrador» ni «Lista»: eso lo lleva el tracker.
- **Retomar** (`OpenTask`) abre una sesión nueva: copia issue, rama, criterios y PR de la anterior, y le da al modelo un resumen sin modelo (el mismo de `/clear`, más la última corrida de tests), guardado en `TaskResumed`. No corre ningún turno hasta que la persona escribe.
- **Queda para #275:** obligaciones y siguiente paso.
