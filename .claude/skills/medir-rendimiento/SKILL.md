---
name: medir-rendimiento
description: Comandos de benchmark y presupuestos de rendimiento de merlin por pieza (tools, store, daemon, sandbox, loop, modelos, Melba, TUI). Usar al medir o cambiar algo que afecte el rendimiento.
---

# Medir el rendimiento de merlin

- Rendimiento de tools: `cargo run --release -p merlin-tools --example bench -- <dir grande>` (comparar contra `rg`); store: `--example store -p merlin-store` (append con proyección de consumo) y `--example usage -p merlin-store` (`merlin usage --month` con 1 M de filas < 50 ms); daemon: `scripts/budgets.sh target/release/merlin target/release/merlind` y `cargo test --release -p merlind --test fan_out bench_ -- --ignored --nocapture`; sandbox: `--example exec -p merlin-sandbox` (contra el proceso sin sandbox); loop: `--example overhead -p merlin-core`; adaptadores de modelo: `cargo test --release -p merlin-model-openai bench_ -- --ignored --nocapture` (contra el mismo bench de `merlin-model-gemini`); code.outline: `--example bench -p merlin-code -- <archivo>` (2.000 líneas < 5 ms en frío); checks con `304`: `--example checks_304 -p merlin-github` (< 1 ms); paquete de Melba: `--example package -p merlin-melba` (< 100 ms, contra `git diff`) y `cargo test --release -p merlin-melba bench_ -- --ignored` (validar un hallazgo < 1 ms); TUI: `cargo test --release -p merlin bench_ -- --ignored --nocapture` (cuadro con 10k eventos < 16 ms) y `presupuesto_` (abrir una sesión de 10k eventos < 200 ms, también en el CI). El rendimiento es la bandera del proyecto: toda pieza se mide contra su referencia.
- Presupuestos en local: `scripts/budgets.sh target/release/merlin target/release/merlind` (requiere `hyperfine` y `jq`; `IDLE_SECS=300` para el idle de 5 min del CI de `main`); licencias y advisories: `cargo deny check`.
