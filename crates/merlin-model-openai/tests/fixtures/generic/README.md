# Fixtures del dialecto genérico

Escritas a mano con el formato documentado de Chat Completions (OpenAI), para
probar el parser antes de tener keys. Las respuestas reales grabadas de cada
proveedor (#143) están en `tests/fixtures/<dialecto>/`, con un `resumen.md`
cada una, y se prueban en `tests/fixtures_reales.rs`.

- `tools.sse`: razonamiento, texto y dos tool calls en paralelo, con los
  argumentos partidos e intercalados, un comentario SSE, `usage` en un chunk
  final sin `choices` y `[DONE]`.
