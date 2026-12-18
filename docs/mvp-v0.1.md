# merlin — MVP v0.1

Fuente editable: https://claude.ai/artifact/YXakFeTeaWJbHJgbD39ffX (copia al 2026-12-03).

## Objetivo

La v0.1 está lista cuando Fabio resuelve un issue real de uno de sus repos de punta a punta con merlin en lugar de Claude Code: plan, código, revisión de Melba y PR abierto en GitHub, todo desde la TUI en macOS o Linux.

Es un MVP vertical: pocas piezas, pero cada una de calidad de producción. La web, Bob completo y la memoria semántica llegan después, sobre el mismo núcleo.

## Decisiones cerradas

| Tema | Decisión | Consecuencia |
| --- | --- | --- |
| Plataformas | macOS y Linux. Windows se evalúa después de la v0.1 | Sandbox: landlock + bubblewrap en Linux, Seatbelt (`sandbox-exec`) en macOS. El trait `Sandbox` deja la puerta abierta a Windows |
| Azure | Descartado. Servicios reales: GitHub, Jira, AWS, Railway | Ver Conectores |
| Nombre | merlin, mascota Manolo, adversarial Melba | Crates y binario con prefijo `merlin` |
| Proveedor de modelos | Anthropic + OpenAI-compatible desde el día 1 | El segundo adaptador obliga a que `ModelPort` sea agnóstico de verdad y habilita Ollama local |

## Qué entra en la v0.1

| Pieza | Alcance v0.1 | Deliberadamente simple |
| --- | --- | --- |
| Agent loop | Turnos con streaming, tools en paralelo, cancelación, límite de pasos | Sin subagentes |
| Tools | `fs.read`, `fs.edit`, `fs.write`, `grep`, `glob`, `shell` | Salidas grandes por handle (head + handle) desde el inicio |
| PermissionPolicy | Clases read / write / destructive, aprobación inline, reglas por repo en `merlin.toml` | Sin niveles de autonomía de Bob |
| Sandbox | landlock/bubblewrap (Linux), Seatbelt (macOS): workspace escribible, resto solo lectura, red configurable | Sin backend Docker |
| Store | SQLite WAL en `~/.merlin/merlin.db`: `events`, `config`, `modules`, `approvals`, `artifacts`, `usage_events` | Sin `lessons` ni vectores |
| Context pack v0 | Orden estable para cache (tools, system, guías, conversación), `AGENTS.md` por secciones, compactación por umbral | Sin lecciones inyectadas |
| Modelos | Adaptadores `anthropic` (con prompt caching y thinking) y `openai_compat` | Routing por rol: solo `main` y `melba` |
| Daemon + protocolo v1 | Core como daemon, socket unix, eventos versionados con replay por offset | WebSocket llega con la web |
| TUI | ratatui: conversación, tarjetas de tools, aprobaciones inline, diff, status line (contexto %, cache %, US$) | Un solo layout |
| Melba v0 | Una pasada en contexto aislado, finding = `archivo:línea` + disparador + falla observable, repro opcional | Sin refuter ni lentes paralelas |
| Monitor v0 | `usage_events` por llamada, costo con tabla de precios en DB, `merlin usage` | Sin detectores ni optimizador |
| GitHub | Nativo (no MCP): rama, commit, push, PR, esperar checks | Sin issues ni reviews |
| Manolo | `manolo-core` conectado al bus + renderer de terminal (Kitty/Ghostty, half-blocks de respaldo) | Solo estados existentes |
| Módulos | Trait `Module` + toggles en DB, `merlin modules on/off` | Sin panel generado |

## Qué queda fuera

| Versión | Entra | Por qué en ese orden |
| --- | --- | --- |
| v0.2 | Web (axum + WebSocket sobre el mismo protocolo), Bob como máquina de estados con autonomía `plan`, evals del harness | Bob necesita el event store y Melba estables. Las evals miden si Bob mejora algo |
| v0.3 | `lessons` (FTS5 + sqlite-vec + model2vec), detectores del monitor, conectores AWS y Railway | La memoria necesita trayectorias reales acumuladas en v0.1 y v0.2 |
| v0.4 | Módulo `containers` (Docker), Melba completa (refuter, lentes paralelas, load tester), mutation testing | Dependen del sandbox y de Bob maduros |
| Después | Windows, plugins de terceros (WASM), autonomía `total`, panel de configuración generado | Se deciden con uso real |

## Workspace Cargo

Las dependencias apuntan siempre hacia `merlin-domain`. El dominio no conoce SQLite, HTTP ni ratatui.

```
merlin/
  crates/
    merlin-domain/      Session, Turn, ToolCall, PermissionPolicy, ContextBudget, Finding (sin I/O)
    merlin-ports/       ModelPort, ToolPort, Sandbox, EventStore, Clock, CodeHost, CiProvider (traits)
    merlin-protocol/    eventos v1 (serde), compartido por daemon, TUI y luego web
    merlin-client/      cliente síncrono del socket; levanta el daemon si no corre
    merlin-core/        AgentLoop, ContextBuilder, bus de eventos, registro de módulos
    merlin-store/       SQLite WAL (rusqlite), migraciones, event store, artifacts
    merlin-sandbox/     landlock + bubblewrap | seatbelt
    merlin-model-anthropic/
    merlin-model-openai/
    merlin-github/      git2 + API REST
    merlin-melba/
    merlin-monitor/
    manolo-core/        (ya existe)
  apps/
    merlind/            daemon
    merlin/             CLI + TUI (un solo binario que arranca el daemon si no corre)
```

- Toolchain estable, edición 2024, `async fn` en traits nativo, `enum_dispatch` para el conjunto cerrado de proveedores.
- Perfil release: LTO `fat`, `codegen-units = 1`, `panic = "abort"`, binario musl estático en Linux.
- CI desde el commit 1: `fmt`, `clippy -D warnings`, tests, `cargo deny`, tamaño del binario y benchmark de arranque que fallan si se pasan del presupuesto.

## Conectores

El dominio nunca habla con "GitHub" o "Jira": habla con capacidades. Cada servicio es un adaptador que implementa uno o más puertos, y se agrega cuando aparece el caso, sin tocar el núcleo.

| Puerto (capacidad) | Qué hace | Adaptadores | Cuándo |
| --- | --- | --- | --- |
| `CodeHost` | Ramas, push, PR, reviews, comentarios | GitHub | v0.1 |
| `CiProvider` | Estado de checks, logs de un job fallido, re-ejecutar | GitHub Actions | v0.1 |
| `IssueTracker` | Leer y crear issues, mover estado, enlazar PR | GitHub Issues (v0.2), Jira (cuando haga falta) | v0.2+ |
| `Deployer` | Desplegar a un entorno, estado del deploy, rollback | Railway, AWS (CDK) | v0.3 |
| `RuntimeObserver` | Logs y métricas del servicio desplegado | CloudWatch, Railway logs | v0.3 |

- **Un servicio, varios puertos.** GitHub implementa `CodeHost`, `CiProvider` e `IssueTracker`; Railway implementa `Deployer` y `RuntimeObserver`. El destino lo resuelve `merlin.toml` del repo.
- **Cada adaptador es un `Module`.** Feature de Cargo para compilarlo o no, toggle en DB, `config_schema` propio y secretos en el keychain.
- **La clase de permiso la define el puerto.** Un `Deployer::deploy` a producción es siempre destructive con gate humano, venga de AWS o de Railway.
- **Adaptador MCP genérico como vía rápida.** Un servicio nuevo entra primero por su servidor MCP; si se vuelve crítico, se promueve a adaptador nativo, tipado y más barato en tokens.
- **Tests de contrato por puerto.** Un adaptador nuevo está listo cuando pasa la suite del puerto.

## Contrato daemon ↔ frontends v1

El daemon es la única fuente de verdad. Los frontends son suscriptores sin estado propio que pueden caerse y reconectarse sin perder nada, como un cliente de tmux.

- **Transporte:** socket unix en `~/.merlin/merlind.sock` con permisos `0600`, frames con prefijo de longitud (u32 big-endian, tope 64 MiB) y MessagePack (`rmp-serde`). JSON para depurar: el daemon detecta el codec en el primer frame.
- **Handshake:** `Hello { protocol: 1, client }` → `Welcome` o, si la versión mayor no coincide, `Incompatible` y cierre. El offset de reanudación va en `Subscribe`.
- **Sobre:** `EventFrame { session, offset: u64, ts, kind, payload }`. `offset` monotónico por sesión, clave del event store; `payload` son los mismos bytes JSON del store, así el replay no recodifica.
- **Eventos:** los de `merlin-protocol` (`SessionStarted`, `TurnStarted`, `ModelResponded`, `ModelRetry`, `ToolCallProposed`, `ApprovalResolved`, `ToolCallFinished`, `TurnFinished`). El texto en streaming va como `Delta`, solo en vivo. Una aprobación pendiente es un `ToolCallProposed` con `Ask` sin su `ApprovalResolved`. Llegan después: `MelbaFinding`, `PhaseChanged`, `MascotSignal`.
- **Comandos:** `NewSession`, `SendMessage`, `Approve`, `Deny` (con `note` opcional para el modelo), `Cancel`, `Subscribe { session, from }`, `Unsubscribe`, `ListSessions`.
- **Replay:** desde `from`. Los deltas se compactan al persistir (`ModelResponded`).
- **Backpressure:** cola acotada por cliente; si se atrasa recibe `Lagged { last }` (último offset entregado) y vuelve a suscribirse con `from: last + 1`, que sale del store.
- **Evolución:** enums `#[non_exhaustive]`, campos nuevos opcionales. La web de v0.2 usa el mismo `merlin-protocol` sobre WebSocket.

## Hitos

1. **M0 · Esqueleto.** Workspace, CI con presupuestos, `merlin-domain` y `merlin-ports` con tests. Sale: `cargo build` verde y benchmark de arranque corriendo.
2. **M1 · Loop headless.** Adaptador Anthropic, tools de archivos y shell, sandbox, event store. Sale: `merlin run "..."` resuelve una tarea chica y la sesión queda en `merlin.db`.
3. **M2 · Daemon + TUI.** Protocolo v1, aprobaciones inline, status line, reconexión con replay. Sale: cerrar la TUI a mitad de un turno y volver sin perder nada.
4. **M3 · Melba v0 + monitor v0.** Sale: Melba encuentra un bug sembrado con su `archivo:línea`.
5. **M4 · GitHub + Manolo + OpenAI-compat.** Sale: el criterio de éxito de la v0.1.

## Criterios de salida

| Criterio | Presupuesto | Cómo se mide |
| --- | --- | --- |
| Arranque de la CLI | < 50 ms | `hyperfine` sobre `merlin --version` y conexión a daemon vivo |
| RAM del daemon en idle | < 50 MB | RSS tras 5 min sin actividad |
| Tamaño del binario | < 40 MB | Release musl, sin símbolos |
| Overhead del harness por turno | < 5 ms | Tiempo propio del turno sin red ni modelo (tracing) |
| Replay de 10.000 eventos | < 200 ms | `criterion` |
| Seguridad del sandbox | 0 escapes | Tests que intentan escribir fuera del workspace y leer `~/.ssh` |
| Flujo completo | 1 issue real a PR | Fabio lo usa en un repo propio |

## Pendiente

- Orden de conectores después de GitHub.
- Licencia: abierta, a elegir antes de hacer público el repo.
- Repo de prueba e issue para el criterio final: [farelosoft/merlin-prueba](https://github.com/farelosoft/merlin-prueba) (CLI `conteo` en Rust, privado), issue #1 «contar líneas con `--lineas`» → PR #2 con checks verdes (2026-12-18, #169).
