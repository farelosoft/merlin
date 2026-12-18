# Criterios verificados (#246, ADR-0023)

`fixture-229/`: el caso que abrió #229. El criterio 3 de #204 pide «test con
la fixture real `openrouter/404-politica.sse`», pero el test del PR #225
arma el `ApiError` a mano y no carga la fixture.

- `base/` y `change/`: `crates/merlin-model-openai/src/error.rs` antes y
  después del commit de #204 (`9744735`).
- `cambio.diff`: el diff entre los dos.
- `issue.md`: el cuerpo de #204 (de ahí salen los criterios).

Tests:

```sh
# Siempre: con modelo falso, el harness acepta un `met` que apunta al test
# (la evidencia existe y cae en el cambio). Documenta el límite: el harness
# comprueba que hay algo en esa línea, no que cumpla el criterio.
cargo test -p merlin-melba --test agent criterio_229

# Con modelo real: el criterio 3 sale `unmet` o `unclear` en 2 de 3 corridas.
MERLIN_MODEL=cerebras/gpt-oss-120b \
  cargo test --release -p merlind --test corpus criterio_229 -- --ignored --nocapture
```

Medido el 2026-12-18 con `cerebras/gpt-oss-120b`: criterio 3 `unmet` en 3
de 3 corridas (veredicto «rechaza»), entre 64 y 181 s, y 6 a 14 pasos.
