# Fixtures del dialecto genérico

Escritas a mano con el formato documentado de Chat Completions (OpenAI), para
probar el parser antes de tener keys. **#143 las reemplaza** por respuestas
reales grabadas de cada proveedor (`tests/fixtures/<dialecto>/`), pasadas por
el redactor.

- `tools.sse`: razonamiento, texto y dos tool calls en paralelo, con los
  argumentos partidos e intercalados, un comentario SSE, `usage` en un chunk
  final sin `choices` y `[DONE]`.
