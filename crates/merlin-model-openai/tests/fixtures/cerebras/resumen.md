# cerebras · `cerebras/gpt-oss-120b`

Grabado con `cargo run --release -p merlin-model-openai --example record`.

| caso | estado | TTFT ms | total ms | campos del delta | `usage` | `finish_reason` |
| --- | --- | --- | --- | --- | --- | --- |
| texto | 200 | 551 | 593 | `content`, `reasoning`, `role` | `completion_tokens`, `completion_tokens_details`, `prompt_tokens`, `prompt_tokens_details`, `total_tokens` | `stop` |
| texto-sin-usage | 200 | 267 | 415 | `content`, `reasoning`, `role` | `completion_tokens`, `completion_tokens_details`, `prompt_tokens`, `prompt_tokens_details`, `total_tokens` | `stop` |
| tool | 200 | 286 | 303 | `reasoning`, `role`, `tool_calls` | `completion_tokens`, `completion_tokens_details`, `prompt_tokens`, `prompt_tokens_details`, `total_tokens` | `tool_calls` |
| paralelo | 200 | 209 | 284 | `reasoning`, `role`, `tool_calls` | `completion_tokens`, `completion_tokens_details`, `prompt_tokens`, `prompt_tokens_details`, `total_tokens` | `tool_calls` |
| razonamiento | 200 | 342 | 912 | `content`, `reasoning`, `role` | `completion_tokens`, `completion_tokens_details`, `prompt_tokens`, `prompt_tokens_details`, `total_tokens` | `stop` |
| largo | 200 | 606 | 635 | `content`, `reasoning`, `role` | `completion_tokens`, `completion_tokens_details`, `prompt_tokens`, `prompt_tokens_details`, `total_tokens` | `stop` |

**Muestra fija** (mediana de 3): TTFT 208 ms · 1696 tokens/s.

**Ráfaga de 40** en paralelo: 1 con 200, 39 con 429, otros [].
Cabeceras del 429: `content-type: application/json`, `retry-after: 58`.
Cabeceras de límite en un 200: `x-ratelimit-remaining-requests-minute: 0`, `x-ratelimit-remaining-requests-hour: 142`, `x-ratelimit-remaining-requests-day: 2391`, `x-ratelimit-remaining-tokens-minute: 17948`, `x-ratelimit-remaining-tokens-hour: 2988614`, `x-ratelimit-remaining-tokens-day: 981061`, `x-ratelimit-limit-requests-minute: 5`, `x-ratelimit-limit-requests-hour: 150`, `x-ratelimit-limit-requests-day: 2400`, `x-ratelimit-limit-tokens-minute: 30000`, `x-ratelimit-limit-tokens-hour: 1000000`, `x-ratelimit-limit-tokens-day: 1000000`.

- **Razonamiento:** en `delta.reasoning` (sin `channel`). `usage` trae
  `completion_tokens_details.reasoning_tokens` y además `time_info`.
- **`usage`:** llega siempre en el último chunk (el del `finish_reason`),
  aunque no se pida `stream_options`.
- **Tools en paralelo:** gpt-oss pidió una sola tool aunque el prompt pedía
  dos a la vez (coincide con `parallel_tools: false`).
- **Límites reales del plan gratis:** 5 peticiones por minuto, 150 por hora y
  2.400 por día; 30K tokens por minuto y 1M por hora y por día. Con 5 RPM un
  agente que encadena pasos rápidos topa con el minuto: el 429 pide ~58 s.
- **El 429 solo trae `retry-after`:** ninguna `x-ratelimit-*`, así que la
  cuota del día no se puede leer de las cabeceras del 429; el cuerpo dice
  `code: "request_quota_exceeded"` también para el límite por minuto.
