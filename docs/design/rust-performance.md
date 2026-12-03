# merlin — Cómo explotar Rust (paralelismo, ownership, memoria)

Principio: la latencia del LLM domina el turno; Rust se usa para que **todo lo demás sea ~0** y para **paralelizar sin miedo** (tools, subagentes, breakers de Melba, indexación). Medir antes de optimizar: presupuestos verificados en CI.

## 1. Modelo de concurrencia
| Trabajo | Ejecutor | Primitivas |
|---|---|---|
| I/O (HTTP/SSE, WebSocket, MCP, procesos, git) | `tokio` multi-thread | `JoinSet`, `select!`, timeouts |
| CPU (embeddings, tree-sitter, diff, búsqueda, tokenización estimada) | `rayon` | puente con `tokio::sync::oneshot`; nunca bloquear el runtime |
| Escrituras SQLite | **actor único** (task dueña de la conexión) | `mpsc` acotado, transacciones por lote |
| Lecturas SQLite | pool (WAL) | statements preparados en caché |

- **Concurrencia estructurada**: cada turno/fase es un árbol de tareas con `CancellationToken` (tokio-util). Cancelar desde la UI corta subagentes, procesos (`kill_on_drop`) y streams.
- **Límites explícitos**: `Semaphore` por proveedor (rate limits), por clase de tool (shell, red) y por CPU.
- **Backpressure**: `mpsc` acotado para eventos; `broadcast` para fan-out a TUI/web; `watch` para estado instantáneo (ContextBudget, ánimo de Manolo).
- Tools independientes de un mismo turno → en paralelo; breakers de Melba → en paralelo con **prefijo compartido** (cache hits).

## 2. Ownership y cero copias
- `bytes::Bytes` para chunks SSE y salidas de procesos (refcount, slicing sin copiar).
- Deserialización **prestada**: `#[serde(borrow)] &'a str` / `Cow<'a, str>` en deltas de stream; solo se posee lo que se persiste.
- Requests serializados **desde referencias**: `struct Request<'a> { system: &'a [Block], tools: &'a [Arc<RawValue>], messages: &'a [Message] }` → cero clones por turno.
- **Prefijo inmutable compartido**: system, reglas por rol y schemas de tools como `Arc<str>` / `Arc<RawValue>` pre-serializados y hasheados; los subagentes comparten el mismo `Arc` (y el mismo hash → prefijo de cache estable).
- Contexto como **lista de segmentos** (`Vec<Arc<Segment>>`), no `String` concatenado: compactar o editar = reemplazar segmentos.
- IDs y nombres cortos con `compact_str`/`SmolStr`; rutas y símbolos repetidos con un interner.

## 3. Memoria y asignaciones
- `mimalloc` como allocator global (crítico en binario musl, cuyo malloc es lento).
- Arena (`bumpalo`) por turno para parseos efímeros; buffers reutilizados para salidas de procesos.
- Salidas grandes: ring buffer (head + tail) en memoria, completo a disco/DB → el modelo recibe resumen + handle.
- JSON grande (outputs de tools/MCP): `sonic-rs` o `simd-json`; tipado normal con serde.

## 4. El sistema de tipos al servicio del dominio
- **Type-state** para las fases de Bob: `Item<Planned> → Item<Red> → Item<Green> → …`; transiciones inválidas no compilan.
- **Newtypes**: `TestPath`, `ProdPath`, `Authorization`, `TokenCount`, `Usd` → imposible mezclar unidades o pasar una ruta de test al implementer por error (el sandbox lo repite en runtime).
- `enum` + `match` exhaustivo para eventos, bloqueos (H1-H5/B1-B8) y hallazgos; `#[non_exhaustive]` en lo que expone a proveedores.
- **Dispatch**: estático/genérico o `enum_dispatch` para el conjunto cerrado de proveedores (inlining, sin vtable); `dyn Module` solo en el registro de módulos (límite de plugin). `async fn` en traits nativo; boxing solo donde haga falta `dyn`.
- Errores: `thiserror` en dominio, `anyhow` solo en bordes; nada de `panic!` en el loop.
- `#![forbid(unsafe_code)]` en `domain`, `app` y módulos; `unsafe` solo en dependencias auditadas.

## 5. Piezas de alto rendimiento reutilizadas
- Búsqueda: crates de ripgrep (`ignore` con walker paralelo, `grep-searcher`).
- Mapa de impacto: `tree-sitter` en paralelo con `rayon` + parseo incremental cacheado por hash de archivo.
- Embeddings: model2vec (estático, CPU); producto punto con SIMD vía autovectorización + `multiversion` (dispatch por CPU en runtime, sin compilar con `target-cpu=native`).
- TUI: render solo con *dirty flag* y tope de cuadros (p. ej. 60 fps); los deltas de texto se agrupan por cuadro.

## 6. Workspace y build
```
crates/
  domain/      # puro, sync, sin tokio ni serde_json → tests instantáneos
  app/         # casos de uso, puertos (traits)
  adapters/*   # anthropic, openai_compat, sqlite, git, github, mcp, sandbox
  modules/*    # bob, melba, lessons, monitor, manolo
  tui/  web/  cli/
```
```toml
[profile.release]
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true
opt-level = 3
```
Opcional: PGO (`cargo-pgo`) con trazas reales de sesiones.

## 7. Medir (y fallar el CI si se rompe)
- `divan`/`criterion`: armado de contexto, parseo SSE, búsqueda vectorial, render TUI.
- `tracing` + `tokio-console` en debug; `dhat` para asignaciones.
- Presupuestos en CI: overhead del harness < 5 ms/turno, RSS en reposo < 50 MB, arranque < 50 ms, 0 asignaciones por delta SSE en el camino caliente (medido con dhat).
