# groq · `groq/openai/gpt-oss-120b`

Grabado con `cargo run --release -p merlin-model-openai --example record` el
2026-12-10 (plan gratis). «largo» se repitió con `LONG_TOKENS=3500`: con 6000
el pedido real fue de 10.196 tokens y Groq respondió 413 (`413.sse`).

| caso | estado | TTFT ms | total ms | campos del delta | `usage` | `finish_reason` |
| --- | --- | --- | --- | --- | --- | --- |
| texto | 200 | 430 | 643 | `channel`, `content`, `reasoning`, `role` | sí (también en `x_groq.usage`) | `stop` |
| texto-sin-usage | 200 | 250 | 567 | `channel`, `content`, `reasoning`, `role` | sí, sin pedirlo | `stop` |
| tool | 200 | 405 | 506 | `channel`, `content`, `reasoning`, `role`, `tool_calls` | sí | `tool_calls` |
| paralelo | 200 | 573 | 813 | `channel`, `content`, `reasoning`, `role`, `tool_calls` | sí | `tool_calls` |
| razonamiento | 200 | 360 | 1028 | `channel`, `content`, `reasoning`, `role` | sí | `stop` |
| largo | 200 | 701 | 920 | `channel`, `content`, `reasoning`, `role` | sí | `stop` |
| 413 | 413 | — | 222 | — | — | — |

- **Razonamiento:** en `delta.reasoning`, con `delta.channel: "analysis"` en
  esos chunks (formato harmony de gpt-oss). `usage` trae
  `completion_tokens_details.reasoning_tokens`.
- **`usage`:** llega siempre en el último chunk (el del `finish_reason`),
  aunque no se pida `stream_options`, y repetido en `x_groq.usage` con los
  tiempos de cola, prompt y generación.
- **Tools en paralelo:** gpt-oss pidió una sola tool aunque el prompt pedía
  dos a la vez (coincide con `parallel_tools: false`).
- **413 por tamaño:** `type: "tokens"`, `code: "rate_limit_exceeded"`, pero
  es «pedido más grande que el TPM»: no se arregla esperando
  (`PortError::Invalid`).

**Muestra fija** (mediana de 3): TTFT 249 ms · 481 tokens/s.

**Ráfaga de 40** en paralelo: 27 con 200, 13 con 429 (límite real: 30 RPM).
Cabeceras del 429: `retry-after: 2`, `x-ratelimit-limit-requests: 1000`,
`x-ratelimit-remaining-requests: 965`, `x-ratelimit-reset-requests: 50m24s`.
Cabeceras de límite en un 200: `x-ratelimit-limit-requests: 1000` (por día),
`x-ratelimit-limit-tokens: 8000` (por minuto), `x-ratelimit-reset-tokens: 24.84s`.
