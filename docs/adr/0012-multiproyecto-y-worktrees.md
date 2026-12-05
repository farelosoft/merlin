# ADR-0012: Varios proyectos a la vez, cada tarea aislada en su git worktree

- **Estado:** Propuesto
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

## Decisión (propuesta)

Opción 3, con la 4 como módulo opcional después.

- **Modelo**: `Proyecto 1─N Tarea 1─N Sesión/Agente`. El daemon (ADR-0003) es uno solo para todos los proyectos.
- **Aislamiento**: al pasar a *Construir*, la tarea recibe un worktree (`~/.merlin/worktrees/<proyecto>/<tarea>`) en su rama. El workspace del sandbox **es** ese worktree, así que un agente no puede escribir en el de otro.
- **Integración**: la tarea termina en un PR desde su rama (`CodeHost`). Los conflictos se ven en el PR, no en disco.
- **Límites**: un tope de agentes concurrentes y un presupuesto de costo por proyecto (monitor), para que la orquesta no se desboque.
- **Interfaz**: un panel lateral con proyectos → tareas (con estado de ADR-0009) → agentes (Manolo muestra el estado). Al seleccionar una tarea se ve su conversación en vivo. Aplica igual en la TUI (#20) y en la web (v0.2), que usan el mismo protocolo.

## Consecuencias

- Las tareas en paralelo no se estorban. Revisar es mirar el PR de cada una.
- Cada worktree necesita sus dependencias (`node_modules`, `.venv`) y usa disco. El perfil (ADR-0011) puede declarar un comando de preparación del worktree.
- Si dos tareas levantan servidores, chocan los puertos. El perfil puede asignar puertos por tarea.
- Impacto inmediato: `NewSession` hoy recibe un `workspace`. Debería poder recibir `project` y `task` (opcionales) **antes** de #19, para que el daemon nazca multiproyecto.
- Verificación: dos tareas del mismo repo en paralelo, cada una con su PR verde y sin interferencias.

## Preguntas abiertas

1. ¿Cuántos agentes concurrentes por defecto? (RAM: el presupuesto del daemon idle es < 50 MB, pero los agentes activos consumen más.)
2. ¿Los proyectos se registran a mano (`merlin project add <ruta>`) o se descubren al abrir merlin dentro de un repo?
3. ¿El panel multiproyecto entra en M2 (TUI) o en v0.2 con la web?
