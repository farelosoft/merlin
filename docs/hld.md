# merlin — HLD (diseño de alto nivel)

- **Fecha:** 2026-12-05
- **Estado:** refleja `main` al cierre de M1 y el protocolo de M2 (#18). Lo que todavía no existe está marcado como *(objetivo)*. Las secciones 6 y 7 describen M4 según los ADR-0021 y ADR-0022 (aceptados).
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
        code["merlin-code<br/>tree-sitter: esqueleto, símbolos, sintaxis"]
        mb["merlin-melba<br/>(M3: revisión aislada)"]
        gi["merlin-git<br/>ChangeSource con git en el sandbox"]
        oa["merlin-model-openai<br/>dialectos"]
        cc["merlin-model-claude-cli<br/>solo pruebas"]
        ghc["merlin-github<br/>CodeHost, CiProvider, IssueTracker (M4)"]
    end
    core["merlin-core<br/>Agent, context pack"]
    proto["merlin-protocol<br/>eventos v1, wire"]
    ports["merlin-ports<br/>ModelPort, ToolPort, EventStore, Clock,<br/>ChangeSource (M3)"]
    dom["merlin-domain<br/>Session, Turn, ToolCall, PermissionPolicy"]
    mc["manolo-core<br/>motor de la mascota, puro"]
    a1 --> mc
    t --> code

    a1 --> core
    a1 --> cl
    cl --> proto
    a2 --> core
    a2 --> proto
    core --> ports
    core --> proto
    g --> ports
    oa --> ports
    cc --> ports
    st --> ports
    t --> ports
    t --> sb
    mb --> ports
    gi --> ports
    ghc --> ports
    a2 --> ghc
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
| `merlin-tools` | `fs.*`, `grep`, `glob`, `shell`, `artifact.read`, `code.outline` (#105) | Sí, dentro del sandbox |
| `merlin-code` | Estructura del código con tree-sitter: esqueleto de un archivo y caché por ruta, tamaño y fecha; una feature de Cargo por lenguaje (Rust, TS/JS, Python, Go) (ADR-0017) | Lee archivos ya resueltos por el sandbox |
| `merlin-model-gemini` | Adaptador de Gemini con streaming | Sí, red |
| `merlin-melba` *(M3)* | Melba v0: paquete de revisión (#128), tools `melba.*` con validación y veredicto por regla (#129), instrucciones y primer mensaje; el daemon la lanza con `StartReview` y la CLI con `merlin melba` (#130). riesgo del cambio y ruteo de modelo por configuración (#131) y lanzamiento solo según el riesgo (#132); en la TUI, `ctrl-r`, tarjeta con el veredicto y `PassFindings` (#133) (ADR-0018) | Solo por puertos |
| `merlin-git` *(M3)* | `ChangeSource`: diff de la rama, base, sin rastrear y `linguist-generated`, con `git` dentro del sandbox en solo lectura. `WorkingTree` (#165): carpeta limpia y rama del issue, sin hooks | Sí, dentro del sandbox |
| `merlin-model-openai` | Chat Completions con dialectos (ADR-0020): genérico, Groq, Cerebras y OpenRouter. Con `model.fallback`, el agente cambia de proveedor al agotarse la cuota y vuelve al preferido (`ModelSwitched`, enmienda 2); la persona cambia el modelo de una sesión abierta entre turnos con `SetSessionModel` (enmienda 4) | Sí, red |
| `merlin-model-claude-cli` | El binario `claude -p` como modelo, solo para probar en local; feature `claude-cli`, apagada por defecto (ADR-0020, enmienda 5) | Sí, un proceso por llamada |
| `merlin-flow` *(M4)* | Tools del flujo issue → PR que ejecuta el harness: `git.commit` (#166) con la plantilla y solo los archivos de la sesión; `pr.open` (#167): validación, `pre-push` sin token, push fijo por HTTPS con el token solo en su entorno, PR sin duplicar; `ci.status` y `ci.rerun` (#168), con la espera del CI en el daemon (`merlind::ci`: backoff 15–60 s, `ETag`, 45 min) y `PassCiFailure`; estado compartido (`Flow`) cuyos eventos guarda el observador (ADR-0021 §3) | Solo por puertos (`WorkingTree`) |
| `merlin-github` *(M4)* | `CodeHost`, `CiProvider` e `IssueTracker::issue` sobre la API REST (#164), `ETag` en los checks, token en el llavero y `merlin github` (#163); el push lo hará `git` con el token solo en su entorno (#167, ADR-0021) | Sí, red |
| `manolo-core` | Motor de Manolo: señales → escena, cuadro, overlays y piedra. La TUI deduce las señales de los eventos y lo dibuja con gráficos Kitty o medios bloques (ADR-0022) | No |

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

**Criterios verificados (ADR-0023).** Una sesión que empieza desde un issue arranca en Definir, en solo lectura: el agente lee la HU, su padre y el código, pregunta contexto y alcance, y propone criterios medibles. Con la aprobación del humano (`CriteriaAgreed`) el harness actualiza el issue y la sesión pasa a construir. Melba responde cada criterio acordado con `melba.criterion` (un `met` necesita `archivo:línea` dentro del cambio, validado por el harness); un `unmet` rechaza y un `unclear` deja observaciones. `pr.open` escribe la sección de criterios del PR desde la última revisión con la huella actual. Sin esa revisión no publica: el daemon lanza a Melba al terminar el turno y le cuenta el resultado al agente; con la revisión rechazada tampoco publica (ADR-0023, enmienda 1).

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

## 6. De un issue a un PR *(objetivo, M4, ADR-0021)*

Es el criterio de salida de la v0.1: un issue real termina en un PR con checks. El modelo redacta (código, mensaje del commit, cuerpo del PR); el harness hace todo lo determinista: leer el issue, crear la rama con la plantilla (ADR-0015), validar, hacer el commit, el push y abrir el PR, y esperar el CI. El token de GitHub solo lo lee el harness y solo llega al proceso `git push`.

```mermaid
flowchart LR
    I["Issue #N<br/>(GitHub)"] -->|"IssueLoaded"| B["Rama<br/>{user}/{type}/{N}-{slug}"]
    B --> W["Agente trabaja<br/>tools en el sandbox"]
    W --> S{"Sensores del perfil<br/>(ADR-0013)"}
    S -->|"fallan"| W
    S -->|"pasan"| M["Melba según riesgo<br/>(ADR-0018)"]
    M -->|"hallazgos que la persona pasa"| W
    M --> C["git.commit<br/>plantilla validada"]
    C --> P["pr.open<br/>push + PR (aprobación la 1.ª vez)"]
    P -->|"sin revisión de esta huella:<br/>lanza a Melba y espera"| M
    P -->|"Melba rechazó: hallazgos al agente"| W
    P --> CI{"Checks<br/>(el daemon espera)"}
    CI -->|"fallan: PassCiFailure"| W
    CI -->|"verdes"| R(["PR listo para revisión humana"])
```

```mermaid
sequenceDiagram
    actor U as Persona
    participant D as merlind
    participant A as Agente (modelo)
    participant G as git (sandbox)
    participant H as merlin-github
    participant S as Store

    U->>D: nueva sesión desde el issue #N
    D->>H: issue(repo, N)
    D->>G: ¿árbol limpio? crear rama
    D->>S: IssueLoaded, BranchCreated
    D->>A: issue como primer mensaje
    loop turnos
        A->>D: tools (fs.*, shell…), luego git.commit
        D->>G: valida plantilla y commit
        D->>S: Committed
    end
    A->>D: pr.open (título y cuerpo)
    D->>U: ¿publico la rama y abro el PR?
    U-->>D: sí
    D->>G: git push (token solo en el entorno de este proceso, sin hooks)
    D->>H: find_pull_request / open_pull_request
    D->>S: Pushed, PullRequestOpened
    loop backoff 15–60 s con ETag, sin modelo
        D->>H: checks(sha)
        D->>S: ChecksUpdated
    end
    opt algún check falló
        U->>D: PassCiFailure
        D->>A: cola del log, redactada
    end
```

Lo que nunca pasa: push forzado, push a la rama base, el token en un comando del agente o en un hook del repo, y el modelo consultando el CI en un bucle.

## 7. Manolo en la TUI *(objetivo, M4, ADR-0022)*

La TUI deduce las señales de Manolo de los eventos que ya recibe; el protocolo y el store no cambian. El motor (`manolo-core`) es puro; la TUI le pasa el tiempo y dibuja lo que devuelve.

```mermaid
flowchart LR
    E["Eventos del daemon<br/>ToolCallProposed, MelbaFinding,<br/>ChecksUpdated, TurnFinished…"] -->|"manolo_signal(evento)<br/>función pura"| SG["Signal"]
    CP["ContextParts<br/>(contexto usado)"] -->|"llenado"| GM
    SG --> EN["manolo-core::Engine<br/>tick ≤ 100 ms"]
    EN --> FR["celda + overlays"]
    EN --> GM["piedra: color y nivel"]
    FR --> DET{"¿qué admite<br/>la terminal?"}
    DET -->|"protocolo Kitty"| KI["Gráficos: hoja subida una vez,<br/>colocación por cuadro"]
    DET -->|"truecolor"| HB["Medios bloques ▀<br/>pre-cuantizados al compilar"]
    DET -->|"ninguno / apagado"| OFF["solo la piedra"]
    GM --> SL["Línea de estado: ◆<br/>(siempre)"]
```

- Manolo entero aparece en el Inicio y en el panel lateral con al menos 100×30; en lo demás, solo la piedra.
- En el replay no se animan eventos viejos: el motor arranca en el estado del último.
- Máximo 10 cuadros por segundo y solo su rectángulo; 2 cuando duerme; nada si no está visible.

## 8. Contexto que ve el modelo

| Hoy (context pack v0, `context.rs`) | Objetivo (ADR-0007) |
| --- | --- |
| tools → instrucciones base → `AGENTS.md` → conversación completa | tools → rol → perfil → artefactos de la HU → registro de la tarea → lecciones → conversación reciente |
| Corte duro al 85 % de la ventana del modelo | Pausa al 85 % de la ventana de trabajo de merlin (global → proyecto → tarea). En M2: ampliar o terminar. Después, con #14 y las tareas: limpiar, compactar y dividir. En modo autónomo: limpiar y, si no alcanza, esperar al humano (ADR-0008) |

## 9. Hacia dónde va *(objetivo)*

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

## 10. Presupuestos de rendimiento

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
| `code.outline` de un archivo de 2.000 líneas | < 5 ms en frío, < 1 ms desde la caché | `cargo run --release -p merlin-code --example bench -- <archivo>` |
| Tiempo propio del harness en `pr.open`, sin red *(M4)* | < 5 ms (medido: 0,05 ms) | `cargo run --release -p merlin-flow --example pr_open` |
| Consulta de checks con `304`, CPU *(M4)* | < 1 ms (medido: 0,02 ms) | `cargo run --release -p merlin-github --example checks_304` |
| Cuadro de Manolo en medios bloques *(M4)* | < 1 ms | bench de la TUI |
| TUI quieta con Manolo dormido *(M4)* | < 1 % de CPU en 5 min | `scripts/budgets.sh` |
