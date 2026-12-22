# ADR-0012: Varios proyectos a la vez, cada tarea aislada en su git worktree

- **Estado:** Aceptado (2026-12-05)
- **Fecha:** 2026-12-05
- **Decide:** Fabio
- **Relacionado:** ADR-0003, ADR-0009, ADR-0011, #19, #20, `design/ui-and-trends.md`

## Contexto

La visión de merlin es que el desarrollador dirija agentes como un director de orquesta. Eso implica varios proyectos, cada uno con varias HU, y agentes trabajando a la vez sin pisarse. Si dos agentes editan la misma carpeta, uno rompe lo que hace el otro (archivos a medio escribir, tests que fallan por cambios ajenos).

## Opciones

1. **Un agente por repo, en serie**: es seguro pero lento, y no hay orquesta.
2. **Clonar el repo por tarea**: aísla, pero duplica todo el historial de git y el disco.
3. **Un `git worktree` por tarea**: cada tarea tiene su propia carpeta y su propia rama, y comparte el `.git` del repo. Crearlo es barato.
4. **Contenedor por tarea**: es lo que más aísla, pero exige Docker (ADR-0004 lo deja opcional).

## Decisión

Opción 3, con la 4 como módulo opcional después.

- **Modelo**: `Proyecto 1─N Tarea 1─N Sesión/Agente`. El daemon (ADR-0003) es uno solo para todos los proyectos.
- **Aislamiento**: al pasar a *Construir*, la tarea recibe un worktree (`~/.merlin/worktrees/<proyecto>/<tarea>`) en su rama. El workspace del sandbox **es** ese worktree, así que un agente no puede escribir en el de otro.
- **Integración**: la tarea termina en un PR desde su rama (`CodeHost`). Los conflictos se ven en el PR, no en disco.
- **Límites**: un tope de agentes concurrentes y un presupuesto de costo por proyecto (monitor), para que la orquesta no se desboque.
- **Interfaz**: un panel lateral con proyectos → tareas (con estado de ADR-0009) → agentes (Manolo muestra el estado). Al seleccionar una tarea se ve su conversación en vivo. En M2 la TUI (#20) trae un selector lateral simple; el panel completo llega con la web (v0.2). Las dos usan el mismo protocolo.

## Consecuencias

- Las tareas en paralelo no se estorban. Revisar es mirar el PR de cada una.
- Cada worktree necesita sus dependencias (`node_modules`, `.venv`) y usa disco. El perfil (ADR-0011) puede declarar un comando de preparación del worktree.
- Si dos tareas levantan servidores, chocan los puertos. El perfil puede asignar puertos por tarea.
- Impacto inmediato: `NewSession` hoy recibe un `workspace`. Debería poder recibir `project` y `task` (opcionales) **antes** de #19, para que el daemon nazca multiproyecto.
- Verificación: dos tareas del mismo repo en paralelo, cada una con su PR verde y sin interferencias.

## Decisiones de la revisión

Respuestas a las preguntas abiertas (#41, 2026-12-05). Mandan sobre el resto del documento si algo choca.

- **Agentes concurrentes:** 3 por defecto, configurable. El límite real es la capacidad de revisión humana; además cuida los límites del proveedor y la RAM.
- **Registro de proyectos:** automático al abrir merlin dentro de un repo, y manual con `merlin project add <ruta>` y `merlin project rm`.
- **Interfaz por versión:** en M2 el daemon ya es multiproyecto y la TUI trae un selector lateral simple (proyectos → sesiones, con su estado). El panel completo (tareas, agentes en paralelo, Manolo por agente) llega con la web en v0.2.

## Enmienda 1 (2026-12-22): dónde viven los worktrees y quién escribe en git (#272)

- **Decide:** Fabio.
- **Carpeta:** `~/.merlin-worktrees/<proyecto>/<tarea>`, no `~/.merlin/worktrees`. El sandbox bloquea la lectura de `~/.merlin` porque ahí está la base de datos, y no se abren excepciones.
- **Git:** un worktree guarda su índice y sus refs en el `.git` del repo principal, fuera de lo que el agente puede escribir. Solo las tools de git del harness (`git.commit`, `pr.open`) escriben ahí; los comandos del agente no. Así un agente tampoco toca la rama de otro.
- **Cuándo:** siempre que se empieza desde un issue. Una sesión sin issue sigue en la carpeta de la persona.
- **Comprobado:** con solo el worktree escribible, `git add` falla al crear `index.lock` en el `.git` común.
- **Orden:** la tarea y retomarla (#273, #274) salen antes; hasta #276, la tarea trabaja en la carpeta de la persona.
