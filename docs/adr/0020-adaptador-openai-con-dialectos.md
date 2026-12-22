# ADR-0020: Un adaptador Chat Completions con dialectos declarativos para Groq, Cerebras, OpenRouter y compatibles

- **Estado:** Aceptado (2026-12-06)
- **Fecha:** 2026-12-06
- **Decide:** Fabio
- **Relacionado:** Spike #141 (hallazgos en el comentario del 2026-12-06), ADR-0005 (agnóstico al modelo), ADR-0018 (ruteo del modelo de Melba), ADR-0019 (monitor: precios y costo), #12 (Anthropic), `docs/mvp-v0.1.md` (adaptador `openai_compat`)

## Contexto

Hoy merlin solo habla con Gemini. Cuando se acaba su cuota gratuita, el desarrollo se detiene, y todas las pruebas ven el comportamiento de un solo proveedor. Queremos alternar con proveedores que tienen acceso gratuito o de prueba: **Groq** (desarrollo diario), **Cerebras** (pruebas de carga) y **OpenRouter** `:free` (comparar el comportamiento de muchos modelos con una sola key).

Para Gemini hicimos un adaptador nativo (ADR-0005), porque su protocolo es otro: `streamGenerateContent`, firmas de pensamiento en cada parte y `thinkingLevel`. Con un adaptador genérico, las tools se rompían en el segundo paso. La duda era si con estos tres pasa lo mismo.

Lo que encontró el Spike #141 en la documentación oficial:

- **Los tres hablan Chat Completions de OpenAI** (`/v1/chat/completions`, SSE, `tools`, `tool_calls`, `role: "tool"`). No tienen un protocolo propio.
- **Lo que tienen de especial son campos extra sobre el mismo formato,** y si se ignoran se pierde funcionalidad real:

| Tema | Groq | Cerebras | OpenRouter |
| --- | --- | --- | --- |
| Pedir razonamiento | `reasoning_effort` (los valores cambian por modelo) + `reasoning_format` o `include_reasoning` (se excluyen entre sí) | `reasoning_effort` + `reasoning_format`, `clear_thinking` | Objeto `reasoning { effort \| max_tokens, exclude, enabled }` |
| Dónde llega | `message.reasoning` (o `<think>` dentro de `content` con `raw`) | `message.reasoning` / `delta.reasoning` | `reasoning` + `reasoning_details[]` (`reasoning.text` con `signature`, `reasoning.encrypted`, `reasoning.summary`) |
| Hay que reenviarlo | No está documentado | Kimi K3/K3.1 sí; Qwen y GLM según `clear_thinking` | **Sí, sin modificarlo**, en los turnos con tools (Claude, Gemini y otros) |
| Caché | Automática (gpt-oss); `cached_tokens` | Automática; `prompt_tokens_details.cached_tokens`; `prompt_cache_key` | Automática según el modelo; `cache_control` para Claude y Qwen; `cached_tokens` + `cache_write_tokens`; `session_id` |
| Costo | — | — | `usage.cost` exacto por llamada |
| Tiempos | `usage.queue_time`, `prompt_time`, `completion_time` | `time_info {…}` | — |
| Límites | 429 + `retry-after`, `x-ratelimit-*` | 429 sin cabeceras documentadas | 429 + `X-RateLimit-*`; **error a mitad del stream con HTTP 200** y `finish_reason: "error"`; comentarios SSE `: OPENROUTER PROCESSING` |
| Privacidad | — | Caché ZDR | `provider.data_collection: "deny"`, `provider.zdr` |

Fuerzas:

- **Rendimiento:** el parser de SSE y el mapeo a `Content` tienen que costar lo mismo que en Gemini (overhead por turno < 5 ms).
- **No hay que repetir el error que evitamos con Gemini:** perder el razonamiento opaco rompe las tools en el segundo paso.
- **Mantenimiento:** tres adaptadores casi iguales triplican el código y sus bugs.
- **Sin `if proveedor` en el núcleo** (reglas de arquitectura).

## Opciones

1. **Un adaptador por proveedor** (`merlin-model-groq`, `-cerebras`, `-openrouter`). Aprovecha todo, pero el 90 % del código sería el mismo parser de Chat Completions copiado tres veces.
2. **Un `openai_compat` puro**, solo con los campos del estándar. Es el más simple, pero pierde el control del razonamiento, el razonamiento opaco de OpenRouter (rompe las tools con Claude y Gemini), el costo exacto, los tiempos y los errores a mitad del stream (los tomaría como respuestas).
3. **Un adaptador Chat Completions con dialectos declarativos.** Un solo crate, un parser y un mapeo. Cada proveedor es un **dialecto**: datos que dicen cómo pedir y leer lo que se aparta del estándar.
4. **Un crate genérico externo** (`genai`, `async-openai`, `rig`…). ADR-0005 ya lo descartó: pierde justo las funciones finas, y el razonamiento opaco y los errores a mitad del stream son eso.

## Decisión

**Opción 3.** Las diferencias entre estos proveedores son datos, no protocolos. Un dialecto las captura sin copiar el parser, y agregar un proveedor compatible nuevo es agregar una fila. Los adaptadores nativos se quedan donde el protocolo es otro: Gemini hoy, Anthropic (#12).

### 1. Crate y forma

- Crate `crates/merlin-model-openai`, que implementa `ModelPort` sobre `POST {base_url}/chat/completions` con `stream: true`.
- `struct Dialect`, uno por proveedor (`generic`, `groq`, `cerebras`, `openrouter`), con:
  - `id` y `base_url` por defecto. El id es lo que devuelve `provider()`, así `sessions.provider` y `prices` distinguen a Groq de OpenRouter (ADR-0019).
  - Servicio del llavero (`merlin-groq`, `merlin-cerebras`, `merlin-openrouter`, `merlin-openai`) y su variable de entorno.
  - **Cómo pedir el razonamiento:** traduce `thinking_tokens` a lo que entienda el dialecto (`reasoning_effort`, `reasoning_format: "parsed"`, `reasoning {effort}` o `reasoning {max_tokens}`), con la tabla de valores aceptados por familia de modelo.
  - **Dónde llega el razonamiento:** `reasoning`, `reasoning_details` o `<think>`.
  - **Qué se reenvía** en el historial y cómo.
  - **Cómo leer `usage`:** rutas de `cached_tokens`, `cache_write_tokens`, `cost`, tiempos y `reasoning_tokens`.
  - **Cómo leer los límites:** nombres de las cabeceras y del cuerpo del 429.
  - **Campos fijos que se agregan:** por ejemplo, `provider.data_collection: "deny"` en OpenRouter.
  - **Rarezas del stream:** comentarios SSE que se saltan y el error con HTTP 200.
- Los dialectos son **código estático** (tabla `const`), no configuración del usuario: equivocarse en uno rompe las tools. Lo que sí es configurable es la URL base del dialecto `generic` (Ollama, LM Studio, vLLM u otro compatible) y los parámetros de privacidad.

### 2. Razonamiento opaco: la misma regla que en Gemini

- Cada elemento de `reasoning_details` se guarda como `Content::Thinking`. El texto visible va en `text`, y el JSON original del elemento, sin tocar, va en `signature`.
- `reasoning` (texto plano: Groq, Cerebras, Kimi) se guarda como `Content::Thinking { signature: None }` y se reenvía solo si el dialecto lo pide para esa familia de modelo.
- Al reenviar el historial, el adaptador reconstruye `reasoning_details` **byte a byte, en el mismo orden y en el mismo mensaje**. Esta regla ya está escrita en `merlin-ports` (`Content.signature`) para Gemini; el dominio no cambia.
- **Las firmas llevan sello del proveedor.** La `signature` empieza con el id del dialecto (`openrouter:` + JSON). Un adaptador solo reenvía las firmas con su propio sello y descarta las ajenas. Así, cambiar de proveedor entre turnos degrada la continuidad del razonamiento, pero no hace fallar la petición. Gemini adopta la misma regla de sello en su adaptador. Las firmas viejas, sin sello, se tratan como de Gemini.

### 3. Errores y límites

- **Error a mitad del stream** (chunk con `error` o `finish_reason: "error"`): es un error del puerto, **nunca** una respuesta. Se clasifica como reintentable si su `error_type` lo es (`provider_overloaded`, `timeout`, `rate_limit_exceeded`…).
- **429:** `PortError` reintentable, con la espera tomada de `retry-after`, `x-ratelimit-reset-*` o `X-RateLimit-Reset`, según el dialecto. Usa los mismos reintentos con backoff que ya tiene `merlin-core` (`ModelRetry`).
- **Cuota diaria agotada** (OpenRouter: `free_model_daily_requests`; Groq: RPD en `x-ratelimit-remaining-requests` = 0): una variante distinta, `QuotaExhausted { until }`, que no se reintenta en el mismo proveedor. Es la señal que usará el respaldo entre proveedores (ver sección 6).
- **402** (sin crédito) y **401/403**: errores no reintentables, con un mensaje claro sobre qué hacer.

### 4. Capacidades por modelo

- `capabilities(model)` sale de una tabla por dialecto y familia de modelo: ventana, salida máxima, tools en paralelo (gpt-oss en Groq: no), razonamiento y caché.
- Si el modelo no está en la tabla, se toman valores conservadores (ventana de 32K, sin tools en paralelo) y queda una advertencia en el log.
- Más adelante, el dialecto puede leer el endpoint `/models` del proveedor (OpenRouter y Groq lo exponen con la ventana), con una caché en la DB. No entra en la primera versión.

### 5. Identificación del modelo y configuración

- Un modelo se nombra `dialecto/modelo`. El primer `/` separa el dialecto y el resto es el id del proveedor, aunque tenga más barras: `openrouter/meta-llama/llama-3.3-70b-instruct:free`. Es el mismo formato de la tabla de ruteo de Melba (ADR-0018).
- Las keys van en el llavero; se cargan con `merlin config` o desde el panel de la TUI, nunca en archivos (ADR-0015).
- **Privacidad:** OpenRouter manda siempre `provider.data_collection: "deny"`, salvo que la persona lo cambie a sabiendas en la configuración. Si ningún proveedor cumple la condición, el error de OpenRouter se muestra tal cual («ningún proveedor cumple tu política de datos»).

### 6. Lo que no entra en esta decisión

- **El respaldo automático entre proveedores** cuando se agota la cuota (por ejemplo, Gemini → Groq a mitad de una sesión). Este ADR deja las piezas (`QuotaExhausted`, firmas con sello, `dialecto/modelo`). La política de cuándo y a qué proveedor cambiar va en una HU aparte, sobre la misma idea de ruteo de ADR-0018.
- La Responses API (Groq la tiene en beta y sin `previous_response_id`; el harness es dueño del historial).
- Las tools que ejecuta el propio proveedor (búsqueda web, ejecución de código o MCP remoto en Groq): las tools las ejecuta merlin dentro del sandbox.

## Diagramas

```mermaid
flowchart LR
    core["merlin-core<br/>ModelRequest"] --> port{{"ModelPort"}}
    port --> gem["merlin-model-gemini<br/>(nativo)"]
    port --> oa["merlin-model-openai<br/>Chat Completions + SSE"]
    port -.-> ant["merlin-model-anthropic<br/>(nativo, #12)"]
    oa --> d{"Dialect"}
    d --> g["groq"]
    d --> c["cerebras"]
    d --> o["openrouter<br/>reasoning_details, cost,<br/>data_collection: deny"]
    d --> x["generic<br/>URL configurable"]
```

```mermaid
sequenceDiagram
    participant C as merlin-core
    participant A as merlin-model-openai
    participant P as Proveedor
    C->>A: ModelRequest (historial con Thinking sellados)
    A->>A: dialecto: traducir thinking_tokens, reenviar solo firmas con su sello
    A->>P: POST /chat/completions (stream)
    loop SSE
        P-->>A: delta (content / reasoning / tool_calls) o comentario
        A-->>C: TextDelta / ThinkingDelta / ToolUseStarted
    end
    alt chunk con error o finish_reason "error"
        A-->>C: PortError (reintentable según error_type)
    else fin normal
        A-->>C: ModelResponse (Thinking con firma sellada, Usage con caché y costo)
    end
```

## Casos de borde

| Caso | Qué pasa |
| --- | --- |
| Error a mitad del stream con HTTP 200 | `PortError`, nunca respuesta; el texto parcial se descarta |
| Comentario SSE (`: OPENROUTER PROCESSING`) | Se salta |
| `tool_calls` con argumentos partidos en varios deltas, o varias tools intercaladas por `index` | Se acumulan por `index` y se cierran al final; `ToolUseStarted` se emite al ver el `id` y el `name` |
| Argumentos que no son JSON válido | La tool recibe el error y el modelo lo corrige (igual que en Gemini) |
| `finish_reason` desconocido | `EndTurn` si no hay tools pedidas, `ToolUse` si las hay; se guarda el valor nativo en el log |
| `usage` ausente en el stream | Ceros, marcados para el monitor (ADR-0019) |
| Todo el presupuesto se fue en razonar (`finish_reason: "length"` con el contenido vacío) | `MaxTokens`; el loop ya sabe tratarlo |
| Firma con sello de otro proveedor | Se descarta al reenviar; el razonamiento de ese turno se pierde, pero la petición no falla |
| Modelo sin entrada en la tabla de capacidades | Valores conservadores y una advertencia |
| `dialecto/modelo` con un dialecto desconocido | Error de configuración con la lista de dialectos válidos |
| `:free` agotado (50 por día sin créditos) | `QuotaExhausted { until: medianoche UTC }` |
| Cerebras después de los 30 días de prueba | 402: «la prueba de Cerebras terminó», no reintentable |
| Groq con gpt-oss y varias tools | `parallel_tools: false`: el loop no espera tools en paralelo de ese modelo |
| `reasoning_format: "raw"` junto con tools en Groq (da 400) | El dialecto nunca lo manda; usa `parsed` |
| Key ausente | Error claro que dice cómo cargarla (`merlin config`), sin llamar a la red |

## Consecuencias

- **Se gana:** cuatro proveedores (y cualquier compatible) con un solo crate, sin perder el razonamiento opaco, el costo exacto ni los errores a mitad del stream. Desarrollar ya no depende de la cuota de Gemini, y Melba puede usar otro proveedor de verdad (ADR-0018).
- **Se paga:** la tabla de dialectos y la de capacidades hay que mantenerlas cuando los proveedores cambian. Se mitiga con fixtures grabadas de respuestas reales y tests de contrato del puerto por dialecto. La regla de sello obliga a tocar `merlin-model-gemini`, aunque es un cambio chico y compatible hacia atrás.
- **El HLD cambia:** `merlin-model-openai` entra entre los adaptadores.
- **Cómo se verifica:**
  - Tests de contrato de `ModelPort` (los de `merlin-ports`) pasan con cada dialecto, usando fixtures SSE grabadas de cada proveedor: texto, una tool, tools en paralelo, razonamiento, error a mitad del stream y 429.
  - Con OpenRouter y un modelo que exige reenviar el razonamiento (Claude o Gemini vía OpenRouter), un turno de 3 pasos con tools funciona (test `--ignored` con key real).
  - Bench del parser: el overhead por turno se mantiene < 5 ms, comparado con el adaptador de Gemini sobre una respuesta del mismo tamaño.
  - `merlin run` resuelve la tarea chica de M1 con Groq.

## Enmienda 1 (2026-12-10): catálogo de modelos para elegir

- **Decide:** Fabio (#149). Adelanta lo que §4 dejaba para después.
- **Contexto:** para elegir modelo hoy hay que saber su id exacto. Los proveedores ya publican la lista (`GET {base}/models` en Chat Completions, `models.list` en Gemini) con la ventana de cada uno.
- **Decisión:**
  - `ModelPort` gana `list_models()`, que devuelve `ModelInfo { id, owner, ctx_window }`. Tiene una implementación por defecto que devuelve una lista vacía, así un adaptador sin catálogo no rompe nada.
  - Cada dialecto filtra lo que no sirve para chatear: voz, filtros de seguridad, embeddings y ventanas de menos de 16K.
  - El daemon guarda el catálogo en `merlin.db` (tabla `models`) y lo refresca como mucho una vez al día o cuando se pide. El selector lee lo guardado: abrirlo no toca la red ni gasta cuota.
  - Cuando la tabla de capacidades no conoce un modelo, la ventana sale del catálogo antes que del valor conservador.
  - Un modelo se nombra siempre `dialecto/modelo`. Un id sin prefijo sigue siendo de Gemini, por compatibilidad. Cada adaptador acepta su propio prefijo y lo quita antes de llamar a la API.
  - El modelo por defecto es `model.default` en la configuración (`merlin config`, `merlin model` o la TUI). Gana sobre `$MERLIN_MODEL`.
- **Consecuencia:** cambiar de proveedor deja de requerir saber ids de memoria. El costo es una consulta HTTP por proveedor al día.

## Enmienda 2 (2026-12-10): respaldo entre proveedores (#150)

La política que dejó abierta la sección 6:

- **Cadena.** El modelo de la sesión es el preferido; `model.fallback` (lista `proveedor/modelo` separada por comas, en `merlin.db`) da los respaldos en orden. El daemon y `merlin run` arman los adaptadores al abrir la sesión; los que no tienen key se saltan.
- **Cuándo cambiar.** Solo ante `QuotaExhausted`, y solo entre llamadas al modelo: el agente ya cerró las tools del paso anterior, así que la conversación queda completa y el respaldo sigue en el mismo turno. Los 429 por minuto siguen con su reintento en el mismo proveedor.
- **Volver.** Cada modelo agotado guarda su `until` (el del proveedor o una hora). Al empezar un turno, si el preferido ya pasó su `until`, se vuelve a él.
- **Todo agotado.** El turno falla con el modelo que vuelve primero y en cuánto. No es una pausa formal: el siguiente mensaje prueba de nuevo.
- **Registro.** Evento `ModelSwitched { from, to, reason, until }`; desde el primer cambio, `ModelResponded` lleva `provider` y `model`, y `usage_events` (migración v9) guarda quién respondió cada paso para separar el costo.
- **Firmas de Gemini.** Al volver a Gemini, las llamadas de otro proveedor no traen firma y Gemini las rechaza: el adaptador pone en la primera la firma de paso que documenta Google (`skip_thought_signature_validator`).

## Enmienda 4 (2026-12-21): la persona elige el modelo de la sesión (#259)

- **Qué.** Comando `SetSessionModel { session, model }` (aditivo en v1; un daemon viejo responde que no lo conoce). En la TUI, `⌃O m` con una sesión abierta; `Enter` en «Modelo por defecto» sigue cambiando el de las sesiones nuevas.
- **Cuándo.** Solo entre turnos: con un turno en curso, en pausa o en la cola, con una aprobación pendiente o con mensajes encolados, el daemon responde `Error` con el motivo. El cambio entra por el mismo canal que los mensajes de la sesión, así que no se cruza con un turno.
- **Validación.** Adaptador y key del proveedor; si el catálogo guardado del proveedor tiene modelos, el id debe estar en él. Un rechazo deja la sesión con el modelo que tenía.
- **Cadena.** Lo elegido reemplaza al preferido (enmienda 2): el respaldo vuelve a él y no al del inicio. El preferido de antes sale de la cadena; si lo elegido era un respaldo, deja de estar detrás. Los demás de `model.fallback` siguen en su orden.
- **Registro.** `ModelSwitched` con `reason` «lo eligió la persona», `until` vacío y `turn` el último turno (0 si aún no hubo). La conversación no se toca: el turno siguiente la manda entera al modelo nuevo. Desde el cambio, el costo en vivo del daemon usa el precio del modelo nuevo (antes seguía con el de `SessionStarted`, también tras un cambio por cuota).
- **Fuera.** Cambiar con un turno en curso y hacerlo desde `merlin run`. Una sesión sigue viva mientras viva el daemon; tras reiniciarlo no se retoma, y su replay muestra el modelo elegido.

## Enmienda 3 (2026-12-10): firmas selladas (#148)

`Content.signature` guarda la firma con el id del proveedor delante (`gemini:…`), con `merlin_ports::seal` al recibirla y `unseal` al mandarla: cada adaptador reenvía solo las suyas. Una firma sin sello es de una sesión anterior y se toma como de Gemini (las firmas de Gemini son base64 y nunca llevan `:`). Chat Completions no recibe firmas, así que el adaptador OpenAI no reenvía ninguna; si un dialecto llega a devolverlas (razonamiento cifrado de OpenRouter), las sella con su id. Gemini, ante un paso con llamadas sin firma propia, pone la firma de paso de la enmienda 2.

## Enmienda 5 (2026-12-22): `claude -p` como proveedor de pruebas (#267)

- **Decide:** Fabio. **Contexto:** la cuota de los planes gratis corta las pruebas de merlin. Hay 79 reintentos y 24 cambios de modelo para 268 respuestas en `merlin.db`.
- **Qué.** Crate `merlin-model-claude-cli`: un `ModelPort` que lanza el binario `claude` instalado, un proceso por llamada. Se nombra `claude-cli/sonnet` (sugerido), `haiku` u `opus`.
- **Modelo, no agente.** Corre sin tools, sin MCP y sin la configuración del usuario (`--tools ""`, `--strict-mcp-config`, `--safe-mode`), fuera del repo. Responde un JSON con esquema: `text` y `actions`. merlin ejecuta las acciones con sus permisos y su sandbox.
- **Historial.** Cada entrada es un objeto JSON en su propio bloque, por stdin: el contenido de un archivo no puede hacerse pasar por un mensaje de la persona.
- **Errores.** `rate_limit_event` rechazado → `QuotaExhausted` con la hora en que vuelve, así que el respaldo de la enmienda 2 funciona igual. Soltar el futuro mata el proceso.
- **Apagado por defecto.** Feature de Cargo `claude-cli`, fuera del binario normal. Es para uso local de quien ya tiene Claude Code: los términos de Anthropic no permiten que un producto use suscripciones en nombre de sus usuarios.
- **Medido (2026-12-22, Sonnet):** 20 de 20 pasos con un pedido válido, 1,5–2,5 s por paso (`--example pasos`).
- **Se paga:** gasta la misma cuota que Claude Code. La conversación no se reutiliza de la caché entre llamadas, así que las sesiones largas reenvían todo a precio completo. No sirve para medir caché, tokens ni latencia.
- **No reemplaza** al adaptador nativo de Anthropic (#12).
