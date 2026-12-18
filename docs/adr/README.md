# ADR de merlin

Un ADR por decisión difícil de revertir. Plantilla: [`0000-plantilla.md`](0000-plantilla.md).

**Ciclo de vida:** `Propuesto` (en discusión, con preguntas abiertas) → `Aceptado` (se implementa) → a veces `Reemplazado por ADR-XXXX`. Un ADR aceptado no se edita para cambiar la decisión: se escribe uno nuevo que lo reemplaza, así queda la historia de por qué cambió.

## Índice

| ADR | Decisión | Estado |
| --- | --- | --- |
| [0001](0001-hexagonal-ddd.md) | Arquitectura hexagonal con el dominio en el centro | Aceptado |
| [0002](0002-event-store-sqlite.md) | Event sourcing en un solo SQLite WAL | Aceptado |
| [0003](0003-daemon-fuente-de-verdad.md) | El daemon es la única fuente de verdad | Aceptado |
| [0004](0004-sandbox-y-permisos.md) | Sandbox nativo y permisos definidos por el puerto | Aceptado |
| [0005](0005-agnostico-al-modelo.md) | Agnóstico al proveedor de modelos | Aceptado |
| [0006](0006-conectores-por-capacidad.md) | Servicios externos como puertos por capacidad | Aceptado |
| [0007](0007-context-engineering-como-diferencial.md) | El contexto se ensambla, se mide y se versiona | Aceptado |
| [0008](0008-ventana-de-trabajo-propia.md) | Ventana de trabajo propia y acciones al 85 % | Aceptado |
| [0009](0009-tareas-retomables.md) | La tarea es la unidad de trabajo; se pausa y se retoma | Aceptado |
| [0010](0010-puerta-de-preparacion.md) | Sin artefactos de diseño no se construye | Aceptado |
| [0011](0011-perfil-por-proyecto.md) | Agnóstico al stack: perfil por proyecto | Aceptado |
| [0012](0012-multiproyecto-y-worktrees.md) | Varios proyectos; cada tarea en su worktree | Aceptado |
| [0013](0013-guardrails-deterministas.md) | Lo verificable lo hace cumplir el harness (guardrails) | Aceptado |
| [0014](0014-sala-de-diseno-web.md) | La documentación se navega en la web (sala de diseño); el MD es la fuente | Aceptado |
| [0015](0015-convenciones-git-configurables.md) | Ramas, commits y PR siguen una plantilla configurable; la configuración no se edita a mano | Aceptado |
| [0016](0016-tui-para-todos.md) | La TUI habla en lenguaje simple, con paleta semántica, tema claro u oscuro y teclas según el sistema | Aceptado |
| [0017](0017-tools-que-entienden-codigo.md) | Las tools entienden la estructura del código (tree-sitter) para gastar menos tokens y pasos; LSP opcional tras un Spike | Aceptado |
| [0018](0018-melba-v0.md) | Melba v0 revisa el cambio en una sesión aislada, de solo lectura, y sus hallazgos los valida el harness | Aceptado |
| [0019](0019-monitor-v0.md) | Monitor v0: el consumo se proyecta desde los eventos en la misma transacción; el costo sale de una tabla de precios versionada | Aceptado |
| [0020](0020-adaptador-openai-con-dialectos.md) | Un adaptador Chat Completions con dialectos declarativos para Groq, Cerebras, OpenRouter y compatibles | Aceptado |
| [0021](0021-conector-github.md) | El conector GitHub lleva un issue hasta un PR con checks; el harness hace commit, push y espera, y el modelo solo redacta | Aceptado |
| [0022](0022-manolo-en-la-tui.md) | Manolo en la TUI se calcula con los eventos existentes, se dibuja con gráficos Kitty o medios bloques y su piedra va siempre en la línea de estado | Aceptado |
| [0023](0023-criterios-verificados.md) | Los criterios se refinan con el humano al tomar la HU, Melba verifica cada uno con evidencia en el diff y el harness marca los del PR | Aceptado |

Las decisiones menores siguen en [`../decisions.md`](../decisions.md), una línea cada una.

## Cómo se conectan (0007–0015)

```mermaid
flowchart LR
    A10["0010 Puerta:<br/>criterios, ADR, HLD"] -->|"son la sección 4 del"| A7["0007 Context pack"]
    A11["0011 Perfil del proyecto"] -->|"guías y sensores"| A7
    A11 -->|"qué exige cada tipo de tarea"| A10
    A9["0009 Tarea retomable"] -->|"registro de la tarea"| A7
    A8["0008 Ventana de trabajo"] -->|"pausar / dividir"| A9
    A7 -->|"presupuesto por sección"| A8
    A12["0012 Multiproyecto + worktrees"] -->|"una tarea = un worktree"| A9
    A13["0013 Guardrails"] -->|"phase_gate"| A10
    A11 -->|"reglas del proyecto"| A13
    A13 -->|"pre_finish: obligaciones"| A9
    A14["0014 Sala de diseño web"] -->|"aprobar abre la"| A10
    A15["0015 Convenciones git"] -->|"sección [profile.git]"| A11
    A15 -->|"valida rama, commit y PR"| A13
```

La idea central es que los documentos que exige la puerta (0010) y el registro de la tarea (0009) son el contexto que reciben los agentes (0007). Escribirlos una vez evita reexplicar el proyecto en cada sesión, y eso deja trabajar con una ventana chica y barata (0008). Los guardrails (0013) garantizan que lo decidido se cumpla aunque el modelo lo olvide.
