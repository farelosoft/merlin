# merlin

Harness propio para agentes de código, en Rust. Agnóstico al LLM, autocontenido, modular, rápido.
Mascota: **Manolo** (armadillo). Agente adversarial: **Melba**. Flujo multiagente: **Bob**.

## Estado actual
- Versión objetivo: **v0.1 (MVP)**. Alcance, hitos y criterios de salida: `docs/mvp-v0.1.md`.
- M0 · Esqueleto: cerrado (PR #2 fusionado con CI verde).
- M1 · Loop headless: completo con el PR de #7 (`merlin run` resolvió una tarea real; la sesión queda en `merlin.db`). Pendientes que no bloquean: Anthropic (#12), landlock + seccomp (#9), compactación (#14).
- M2 · Daemon + TUI: implementado (#19 merlind, #20 TUI, #21 presupuestos, #53 multiproyecto, #50 pausa al 85 %, #77 TUI clara, #91 TUI para todos: tema, teclas por sistema, modo simple, ventanas de permiso y pausa, inicio, resumen, pestañas). Probado con Gemini real en pty. Falta la revisión de Fabio para cerrar las Features y la épica #45.
- Plataformas: macOS y Linux. Windows fuera de v0.1.
- Ya existen: `crates/manolo-core` (mascota), `crates/merlin-domain` (tipos y reglas puras; `redact` para secretos), `crates/merlin-ports` (traits + fakes y contratos con la feature `test-support`), `crates/merlin-store` (event store en SQLite WAL: un hilo escritor, lectores aparte, sin tokio), `crates/merlin-sandbox` (Seatbelt en macOS, bubblewrap en Linux; lista negra de secretos, rutas protegidas y modo `read_only`), `crates/merlin-tools` (fs.read/write/edit, grep, glob, shell, shell.net, artifact.read, code.outline; salidas grandes por handle), `crates/merlin-code` (tree-sitter: esqueleto de archivos con caché; una feature por lenguaje; ADR-0017), `crates/merlin-model-gemini` (adaptador de Gemini; key en el llavero, servicio `merlin-gemini`), `crates/merlin-model-openai` (Chat Completions con dialectos, ADR-0020: genérico, groq, cerebras, openrouter; nombres de tools `fs.read`→`fs_read`, `QuotaExhausted`), `crates/merlin-model-claude-cli` (`claude -p` como proveedor solo para probar en local; feature `claude-cli`, apagada por defecto; ADR-0020 enmienda 5; `--example pasos`), `crates/merlin-models` (registro de adaptadores: `AnyModel` por `proveedor/modelo`, catálogo en la tabla `models`; `merlin model` y `⌃O m` en la TUI; guía `docs/guia/modelos.md`), `crates/merlin-protocol` (eventos v1, JSON en el store), `crates/merlin-git` (`ChangeSource`: git dentro del sandbox en solo lectura; `github_repo` desde `origin`; `GitTree`: carpeta limpia y rama de un issue), `crates/merlin-flow` (tools del flujo issue→PR: `git.commit`, `pr.open`, `ci.status`, `ci.rerun`; ADR-0021 §3; el daemon espera el CI sin modelo en `merlind::ci` y `ctrl-g` pasa el fallo al agente), limpiar el contexto sin perder la tarea (`/clear`, `/clear todo` y `l` en la pausa: `Agent::clear_context` y `merlind::brief`; ADR-0008 enmienda 1), sesión desde un issue en `merlin_core::start_from_issue` (`merlin run --issue N`, `#N n` en el Inicio), `crates/merlin-github` (`CodeHost`, `CiProvider` e `IssueTracker` sobre la API REST; token en el llavero, servicio `merlin-github`, con `merlin github connect`; ADR-0021), `crates/merlin-melba` (Melba v0: paquete de revisión, `melba.report`/`melba.done`, veredicto por regla e instrucciones; el daemon la lanza con `StartReview` y la CLI con `merlin melba`; ADR-0018), `crates/merlin-core` (loop del agente, contexto v0, reintentos), `crates/merlin-client` (cliente síncrono del socket, autoarranque), `apps/merlind` (daemon: lock, socket `0600`, sesiones vivas con el `Agent`, fan-out por `broadcast` con replay y `Lagged`), `apps/merlin` (TUI con `merlin` / `merlin --session <id>`, `merlin run`, `merlin sessions`, `merlin project`, `merlin config`, `merlin melba`, `merlin usage`, `merlin prices`, `merlin github`, `merlin model`). Monitor v0 (ADR-0019): `usage_events` y `prices` en `merlin-store`, costo en vivo en el daemon. Configuración global en `merlin.db` (`merlin config`), nunca editando archivos a mano.
- Rendimiento de tools: `cargo run --release -p merlin-tools --example bench -- <dir grande>` (comparar contra `rg`); store: `--example store -p merlin-store` (append con proyección de consumo) y `--example usage -p merlin-store` (`merlin usage --month` con 1 M de filas < 50 ms); daemon: `scripts/budgets.sh target/release/merlin target/release/merlind` y `cargo test --release -p merlind --test fan_out bench_ -- --ignored --nocapture`; sandbox: `--example exec -p merlin-sandbox` (contra el proceso sin sandbox); loop: `--example overhead -p merlin-core`; adaptadores de modelo: `cargo test --release -p merlin-model-openai bench_ -- --ignored --nocapture` (contra el mismo bench de `merlin-model-gemini`); code.outline: `--example bench -p merlin-code -- <archivo>` (2.000 líneas < 5 ms en frío); checks con `304`: `--example checks_304 -p merlin-github` (< 1 ms); paquete de Melba: `--example package -p merlin-melba` (< 100 ms, contra `git diff`) y `cargo test --release -p merlin-melba bench_ -- --ignored` (validar un hallazgo < 1 ms); TUI: `cargo test --release -p merlin bench_ -- --ignored --nocapture` (cuadro con 10k eventos < 16 ms) y `presupuesto_` (abrir una sesión de 10k eventos < 200 ms, también en el CI). El rendimiento es la bandera del proyecto: toda pieza se mide contra su referencia.
- Presupuestos en local: `scripts/budgets.sh target/release/merlin target/release/merlind` (requiere `hyperfine` y `jq`; `IDLE_SECS=300` para el idle de 5 min del CI de `main`); licencias y advisories: `cargo deny check`.

## Dónde está cada cosa
| Tema | Documento |
| --- | --- |
| Alcance MVP, workspace, protocolo daemon, conectores, hitos | `docs/mvp-v0.1.md` |
| Mapa de la documentación y glosario | `docs/README.md` |
| Decisiones de arquitectura (ADR) | `docs/adr/` (índice en `docs/adr/README.md`) |
| Diseño de alto nivel con diagramas | `docs/hld.md` |
| Bitácora corta de decisiones | `docs/decisions.md` |
| Arquitectura completa (memoria, Melba, context packs) | `docs/design/architecture.md` |
| Bob configurable, separación harness/modelo | `docs/design/bob.md`, `docs/design/bob-melba-analysis.md` |
| Monitor de consumo | `docs/design/monitor.md` |
| Economía de tokens (costo por tarea, caché, pasos) | `docs/design/economia-de-tokens.md` |
| Módulo Docker (v0.4) | `docs/design/containers.md` |
| Rust: concurrencia, ownership, memoria | `docs/design/rust-performance.md` |
| UI y tendencias de harness engineering | `docs/design/ui-and-trends.md` |
| Manolo | `docs/design/manolo.md`, `crates/manolo-core/README.md` |

Toda decisión difícil de revertir pasa por un ADR antes de implementarse; si cambia la forma del sistema, el mismo PR actualiza `docs/hld.md`. Lee solo el documento del tema que vas a tocar. Los de `docs/design/` describen la visión completa; si contradicen a `docs/mvp-v0.1.md`, manda el MVP.

## Reglas de arquitectura
- Hexagonal + DDD. Las dependencias apuntan a `merlin-domain`, que no tiene I/O ni conoce SQLite, HTTP ni ratatui.
- Servicios externos (GitHub, Jira, AWS, Railway) entran como **adaptadores de puertos por capacidad** (`CodeHost`, `CiProvider`, `IssueTracker`, `Deployer`, `RuntimeObserver`). Nunca un `if github` en el núcleo.
- Cada adaptador es un `Module`: feature de Cargo + toggle en DB.
- Lo determinista y verificable lo hace el harness; el juicio lo hace el modelo.
- La clase de permiso (read / write / destructive) la define el puerto, y la aplica el sandbox, no el prompt.

## Reglas de código
- Rust estable, edición 2024. `async fn` en traits nativo; `enum_dispatch` para conjuntos cerrados; `dyn` solo en el registro de módulos.
- `cargo fmt`, `cargo clippy --all-targets -- -D warnings` y `cargo test --workspace` deben pasar antes de cada commit.
- Validación local: `scripts/check.sh` (lo mismo que el job de Linux). Hook pre-push, una vez por clon: `git config core.hooksPath .githooks`.
- CI por riesgo: un PR corre solo lo que su diff puede romper (solo docs → nada). macOS no corre en los PR ni en `main`: solo cada lunes, a mano (`workflow_dispatch`) o con la etiqueta `ci:full`; en el día a día lo cubre el hook pre-push en el Mac. Todo lo demás corre en `main`, cada lunes o con `ci:full`.
- Sin `unwrap()`/`expect()` fuera de tests. Errores con `thiserror` en librerías y `anyhow` solo en `apps/`.
- Nada de secretos en DB ni en logs: punteros al keychain y redactor en salidas.
- Presupuestos de rendimiento (el CI falla si se pasan): arranque CLI < 50 ms, daemon idle < 50 MB RSS, binario < 40 MB, overhead por turno < 5 ms.

## Nombres
El nombre provisional anterior era "forja"; si aparece en algún texto, es merlin.
