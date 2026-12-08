# merlin — HLD (diseño de alto nivel)

- **Fecha:** 2026-12-05
- **Estado:** refleja `main` al cierre de M1 y el protocolo de M2 (#18). Lo que todavía no existe está marcado como *(objetivo)*.
- Decisiones de fondo: [`adr/`](adr/README.md). Alcance: [`mvp-v0.1.md`](mvp-v0.1.md).

## 1. Contexto (C4 nivel 1)

Quién usa merlin y con qué sistemas habla.

```mermaid
flowchart TB
    dev(["Desarrollador<br/>dirige, aprueba, decide"])
    merlin["merlin<br/>harness de agentes de código"]
    llm["Proveedores de modelos<br/>Gemini · Anthropic · OpenAI-compat"]
    repo[("Repositorios del usuario<br/>en disco")]
    gh["GitHub<br/>CodeHost, CI, issues"]
    other["Jira · AWS · Railway<br/>(objetivo)"]
    kc["Llavero del SO<br/>API keys"]

    dev -->|"HU, prompts, aprobaciones"| merlin
    merlin -->|"peticiones con contexto ensamblado"| llm
    merlin -->|"lee y edita dentro del sandbox"| repo
    merlin -->|"ramas, PR, checks (M4)"| gh
    merlin -.->|"adaptadores por capacidad"| other
    merlin -->|"lee punteros, nunca guarda secretos"| kc
```

## 2. Contenedores (C4 nivel 2)

Procesos y almacenes que corren en la máquina del desarrollador.

```mermaid
flowchart LR
    subgraph clientes["Interfaces (sin estado propio)"]
        cli["merlin run<br/>CLI headless (hoy)"]
        tui["TUI ratatui<br/>(M2, #20)"]
        web["Web<br/>(v0.2)"]
    end
    subgraph daemon["merlind (M2, #19)"]
        core["merlin-core<br/>loop del agente"]
    end
    sock{{"socket unix 0600<br/>protocolo v1"}}
    db[("~/.merlin/merlin.db<br/>SQLite WAL: eventos, artifacts, proyectos, config<br/>usage_events y prices (monitor v0)")]
    sbx["Sandbox<br/>Seatbelt / bubblewrap"]

    tui <--> sock
    web <--> sock
    sock <--> core
    cli --> core
    core -->|"append antes de mostrar"| db
    core -->|"cada comando"| sbx
```

- Hoy `merlin run` lleva el loop dentro de su propio proceso. Con M2 el loop pasa al daemon y todas las interfaces se conectan por el socket (ADR-0003).
- Las interfaces se reconectan pidiendo los eventos desde su último *offset*.
- Fan-out (#47): cada sesión tiene un canal `broadcast` acotado. El agente publica cada evento después de guardarlo y nunca espera a un cliente. Suscribirse = engancharse al canal, reproducir desde el store y seguir en vivo descartando por offset lo repetido. Un cliente que no lee recibe `Lagged { last }` y vuelve con `Subscribe { from: last + 1 }`.
- Un solo `merlind` por usuario: un `flock` sobre `~/.merlin/merlind.lock`. Quien tiene el lock crea el socket (`0600`), así que un socket que ya existe es huérfano y se reemplaza. La CLI conecta y, si nadie escucha, lanza `merlind` y reintenta (#46; guía en [`guia/daemon.md`](guia/daemon.md)).

## 3. Componentes (C4 nivel 3): hexagonal

Las flechas son dependencias de código. Todas apuntan hacia el dominio (ADR-0001).

```mermaid
flowchart TB
    subgraph apps["Apps"]
        a1["apps/merlin"]
        a2["apps/merlind (M2)"]
    end
    cl["merlin-client<br/>conecta o levanta el daemon"]
    subgraph adapters["Adaptadores"]
        g["merlin-model-gemini"]
        st["merlin-store"]
        sb["merlin-sandbox"]
        t["merlin-tools"]
        mb["merlin-melba<br/>(M3: revisión aislada)"]
        gi["merlin-git<br/>ChangeSource con git en el sandbox"]
        oa["merlin-model-openai<br/>dialectos (objetivo)"]
    end
    core["merlin-core<br/>Agent, context pack"]
    proto["merlin-protocol<br/>eventos v1, wire"]
    ports["merlin-ports<br/>ModelPort, ToolPort, EventStore, Clock,<br/>ChangeSource (M3)"]
    dom["merlin-domain<br/>Session, Turn, ToolCall, PermissionPolicy"]

    a1 --> core
    a1 --> cl
    cl --> proto
    a2 --> core
    a2 --> proto
    core --> ports
    core --> proto
    g --> ports
    oa --> ports
    st --> ports
    t --> ports
    t --> sb
    mb --> ports
    gi --> ports
    gi --> sb
    a2 --> mb
    a2 --> gi
    ports --> dom
    proto --> dom
```

| Crate | Responsabilidad | Hace I/O |
| --- | --- | --- |
| `merlin-domain` | Reglas: estados de turno, límite de pasos, política de permisos, redactor de secretos | No |
| `merlin-ports` | Interfaces, fakes y tests de contrato | No |
| `merlin-protocol` | Eventos versionados y formato del socket | No |
| `merlin-client` | Cliente síncrono del socket; levanta `merlind` si no corre | Sí, socket |
| `merlin-core` | Loop del agente, reintentos, ensamblado de contexto | Solo por puertos |
| `merlin-store` | Event store, artifacts, registro de proyectos y configuración global en SQLite | Sí |
| `merlin-sandbox` | Aislamiento de procesos por SO | Sí |
| `merlin-tools` | `fs.*`, `grep`, `glob`, `shell`, `artifact.read` | Sí, dentro del sandbox |
| `merlin-model-gemini` | Adaptador de Gemini con streaming | Sí, red |
| `merlin-melba` *(M3)* | Melba v0: paquete de revisión (#128), tools `melba.*` con validación y veredicto por regla (#129), instrucciones y primer mensaje; el daemon la lanza con `StartReview` y la CLI con `merlin melba` (#130). riesgo del cambio y ruteo de modelo por configuración (#131) y lanzamiento solo según el riesgo (#132); en la TUI, `ctrl-r`, tarjeta con el veredicto y `PassFindings` (#133) (ADR-0018) | Solo por puertos |
| `merlin-git` *(M3)* | `ChangeSource`: diff de la rama, base, sin rastrear y `linguist-generated`, con `git` dentro del sandbox en solo lectura | Sí, dentro del sandbox |
| `merlin-model-openai` *(objetivo)* | Chat Completions con dialectos: Groq, Cerebras, OpenRouter y compatibles (ADR-0020) | Sí, red |

El monitor v0 no es un crate aparte. `merlin-store` proyecta el consumo a `usage_events` en la misma transacción del append y guarda la tabla `prices`; `apps/merlin` suma `merlin usage` y `merlin prices` (ADR-0019, #136–#140). El daemon calcula el costo en vivo con los precios en memoria (`ServerMsg::Spend`) y guarda los avisos de gasto (`SpendWarning`). Ver `docs/guia/monitor.md`.

## 4. Un turno (diagrama de secuencia)

Es el corazón del sistema: `Agent::run_turn` en `crates/merlin-core/src/agent.rs`.

```mermaid
sequenceDiagram
    actor U as Usuario
    participant A as Agent (core)
    participant D as Dominio
    participant S as Store
    participant M as Modelo
    participant T as Tools + Sandbox

    U->>A: prompt
    A->>D: start_turn
    A->>S: TurnStarted
    loop cada paso (máx. max_steps)
        A->>D: begin_step
        A->>M: system + tools + historial completo
        M-->>A: texto y/o pedidos de tools
        A->>S: ModelResponded
        alt no pidió tools
            A->>S: TurnFinished
            A-->>U: respuesta final
        else pidió tools
            A->>D: propose_tool → Allow / Ask / Deny
            Note over A,D: objetivo (ADR-0013): guardrails pre_tool aquí,<br/>post_tool tras ejecutar y pre_finish antes de cerrar
            opt Ask
                A->>U: ¿apruebas?
                U-->>A: sí / no
            end
            A->>T: ejecutar aprobadas (en paralelo)
            T-->>A: head + handle de la salida
            A->>S: ToolCallFinished
            Note over A: resultados al historial y otra vuelta
        end
    end
```

Hay dos invariantes que se cumplen siempre:

1. **Primero se guarda y después se muestra.** Si algo se cae, el store tiene la verdad.
2. **El modelo solo pide; el harness decide y ejecuta.** El permiso lo aplican el dominio y el sandbox, no el prompt.

*(Objetivo, ADR-0013)*: la misma idea se extiende a toda regla verificable. Los guardrails corren en `pre_tool`, `post_tool`, `pre_finish` y `phase_gate`; "terminé" solo cierra el turno si pasan los sensores del perfil.

## 5. Revisión con Melba *(M3, ADR-0018)*

Melba revisa el diff de la rama en una sesión aparte, a pedido o sola cuando el riesgo del cambio (que calcula el harness) lo amerita. El modelo sale de una tabla de ruteo por riesgo y tamaño del diff. Trabaja de solo lectura, sin ver la conversación del agente. El harness arma el diff, valida cada hallazgo contra el disco y calcula el veredicto. El modelo solo opina dónde está el bug y por qué.

Hoy existe el lanzamiento a pedido (`StartReview`, `merlin melba`): la sesión de Melba es una sesión normal del daemon (replay, cancelación, pausa, `max_agents`) con `role: melba`, el sandbox en solo lectura y solo las tools de clase `read` más `melba.*`. Corre un turno y cierra con `ReviewFinished`, que también llega a la sesión de origen. El harness calcula el riesgo (rutas críticas, manifiestos, tamaño, tests borrados) y elige el modelo con la tabla `melba.route.*` y su respaldo; los dos quedan en `ReviewStarted`. Al terminar un turno que escribió archivos, el daemon aplica `melba.auto.<riesgo>` (nada, sugerir con `ReviewSuggested` o lanzar con `auto` en `ReviewStarted`), una vez por huella. La TUI (#133) la lanza con `ctrl-r` y la abre en su propia sesión; en la de origen deja una tarjeta con el veredicto. «Pasarle los hallazgos al agente» es el comando `PassFindings`: el daemon arma el mensaje con los hallazgos guardados y lo manda a la sesión de origen. Tras cada turno que escribe, `ChangeMeasured` deja la huella del cambio y la TUI marca como desactualizada una revisión de otra huella. El ciclo autónomo agente↔Melba (3 rondas) es un punto de extensión en el dominio hasta que exista Bob.

```mermaid
sequenceDiagram
    actor U as Persona
    participant D as merlind
    participant C as ChangeSource (git, solo lectura)
    participant M as Melba (sesión aislada)
    participant V as Validación (harness)
    participant S as Store

    U->>D: StartReview
    D->>C: merge-base, diff, HEAD
    C-->>D: paquete de revisión + huella
    D->>S: SessionStarted { role: melba, parent } + ReviewStarted
    loop hasta melba.done
        D->>M: spec + diff (o lista + handle)
        M-->>D: lecturas y/o melba.report
        D->>V: ¿archivo existe? ¿línea en rango? ¿campos obligatorios?
        V->>S: MelbaFinding (o error al modelo)
    end
    D->>S: ReviewFinished { veredicto por regla, huella, costo }
    opt la persona decide (p en la TUI)
        U->>D: PassFindings
        D->>S: mensaje con los hallazgos en la sesión de origen
    end
```

El costo de cada paso, de Melba o del agente, queda en `usage_events` y se consulta con `merlin usage` (ADR-0019).

## 6. Contexto que ve el modelo

| Hoy (context pack v0, `context.rs`) | Objetivo (ADR-0007) |
| --- | --- |
| tools → instrucciones base → `AGENTS.md` → conversación completa | tools → rol → perfil → artefactos de la HU → registro de la tarea → lecciones → conversación reciente |
| Corte duro al 85 % de la ventana del modelo | Pausa al 85 % de la ventana de trabajo de merlin (global → proyecto → tarea). En M2: ampliar o terminar. Después, con #14 y las tareas: limpiar, compactar y dividir. En modo autónomo: limpiar y, si no alcanza, esperar al humano (ADR-0008) |

## 7. Hacia dónde va *(objetivo)*

Modelo de trabajo que definen los ADR 0009 a 0013. En la planeación no hay HU sueltas: Épica → Feature/Spike → HU, y la Feature o el Spike enlazan los ADR, el HLD y los diagramas (ADR-0010).

```mermaid
flowchart LR
    P["Proyecto<br/>merlin.toml = perfil"] --> H["HU<br/>issue en GitHub / Jira"]
    H --> T["Tarea"]
    T --> F1["Definir"] --> F2["Diseñar"] --> G{"Puerta<br/>¿criterios, ADR, HLD<br/>aprobados?"}
    G -->|"sí"| F3["Construir<br/>en su worktree"] --> F4["Verificar<br/>sensores + Melba"] --> F5["Entregar<br/>PR"]
    G -->|"no"| F2
    T -.->|"registro vivo:<br/>obligaciones, decisiones,<br/>siguiente paso"| R[("Store")]
```

```mermaid
stateDiagram-v2
    [*] --> Borrador
    Borrador --> Lista: pasa la puerta
    Lista --> EnCurso: agente asignado
    EnCurso --> Pausada: cierre, contexto al 85 %, fin del día
    Pausada --> EnCurso: retomar con context pack
    EnCurso --> EnRevision: PR abierto
    EnRevision --> EnCurso: cambios pedidos
    EnRevision --> Hecha: merge
    Borrador --> Descartada
    Hecha --> [*]
```

## 8. Presupuestos de rendimiento

El CI falla si se pasan. Cada pieza se mide contra su referencia (ver `CLAUDE.md`).

| Métrica | Presupuesto | Dónde se mide |
| --- | --- | --- |
| Arranque de la CLI | < 50 ms | `scripts/budgets.sh` |
| Daemon en idle | < 50 MB RSS | #21 |
| Binario | < 40 MB | `scripts/budgets.sh` |
| Overhead del harness por turno | < 5 ms | `--example overhead -p merlin-core` |
| Replay de 10.000 eventos | < 200 ms | #21 |
| Paquete de revisión de Melba (diff de 5.000 líneas) *(M3)* | < 100 ms | `cargo run --release -p merlin-melba --example package` contra `git diff` |
| Append con proyección de uso *(M3)* | < 5 % sobre el append actual | `--example store -p merlin-store` |
| `merlin usage --month` con 1 M de filas *(M3)* | < 50 ms | bench de `merlin-store` |
