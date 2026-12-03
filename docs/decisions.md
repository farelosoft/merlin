# Decisiones

Registro corto de decisiones cerradas. Una línea por decisión, la más reciente arriba. Para el detalle, ver el documento enlazado.

| Fecha | Decisión | Detalle |
| --- | --- | --- |
| 2026-12-03 | Licencia: será abierta, aún sin elegir; repo no público por ahora (`publish = false`). Dependencias solo con licencias permisivas (`deny.toml`) | `deny.toml` |
| 2026-12-03 | CI desde M0: fmt, clippy, tests (Linux y macOS), `cargo deny` y presupuestos (binario musl < 40 MB, arranque p95 < 50 ms) | `.github/workflows/ci.yml`, `scripts/budgets.sh` |
| 2026-12-03 | Manolo es un armadillo mago viejo y sabio: ojos sonrientes, barba y cejas blancas, sombrero de mago errante con piedra de estado (color = estado del harness, llenado = contexto). Sin bastón ni gafas | `crates/manolo-core/README.md` |
| 2026-12-03 | Repo `victorfrl/merlin` como fuente de verdad del proyecto; debe ser privado (al 2026-12-03 GitHub lo muestra público) | este archivo |
| 2026-12-03 | Conectores como puertos por capacidad; servicios: GitHub (v0.1), luego Jira, AWS, Railway. Azure descartado | `mvp-v0.1.md#conectores` |
| 2026-12-03 | Plataformas v0.1: macOS y Linux. Windows se evalúa después | `mvp-v0.1.md` |
| 2026-12-03 | MVP vertical: loop + TUI + Melba v0 + GitHub; web y Bob en v0.2 | `mvp-v0.1.md` |
| 2026-12-03 | Nombre: merlin (reemplaza "forja") | — |
| 2026-12-03 | Manolo: armadillo realista, hoja de sprites + motor `manolo-core` (patrón tipo Neko) | `design/manolo.md` |
| 2026-12-02 | Bob se conserva como módulo configurable; responsabilidades deterministas pasan al harness | `design/bob.md` |
| 2026-12-02 | Melba: contexto aislado, finding con `archivo:línea` + disparador + falla observable | `design/architecture.md#7` |
| 2026-12-02 | Docker opcional (módulo `containers`), nunca requisito | `design/containers.md` |
| 2026-12-02 | Persistencia en un solo SQLite WAL; vectores con sqlite-vec detrás de un puerto | `design/architecture.md#4` |
| 2026-12-02 | Metodología SDD → BDD → TDD con tester ciego | `design/architecture.md#6` |
