# ADR-0019: Monitor v0: el consumo se proyecta desde los eventos en la misma transacción y el costo sale de una tabla de precios versionada en la DB

- **Estado:** Aceptado (2026-12-06)
- **Fecha:** 2026-12-06
- **Decide:** Fabio
- **Relacionado:** M3 en `docs/mvp-v0.1.md`, `docs/design/monitor.md`, ADR-0002 (event store), ADR-0007 (el contexto se mide), ADR-0008 (ventana de trabajo), ADR-0015 (la configuración no se edita a mano), ADR-0018 (Melba v0), #28 (simulador de costo)

## Contexto

El monitor v0 del MVP es: **`usage_events` por llamada, costo con tabla de precios en la DB y `merlin usage`**. Sin detectores ni optimizador.

Lo que ya existe:

- Cada paso del modelo guarda un `ModelResponded` con `usage` (`input`, `output`, `cache_read`, `cache_write`) y, desde M2, `parts` (en qué se fue la entrada). Los tokens de razonamiento de Gemini ya se suman a `output`, que es como se cobran.
- `SessionStarted` guarda `provider`, `model`, `project` y `task`.
- `merlin-domain` tiene `Usage`, `MicroUsd` (dinero entero, en millonésimas de dólar) y `Pricing::cost`.
- No hay tabla de uso ni de precios, y la TUI no muestra dinero.

Fuerzas:

- **La verdad está en los eventos (ADR-0002).** Una segunda copia del consumo puede desalinearse si se escribe aparte.
- **`merlin usage` tiene que responder al instante** con meses de sesiones (bandera de rendimiento). Recorrer todos los eventos y decodificar su JSON en cada consulta no escala.
- **Los precios cambian, y a veces dependen del tamaño de la petición** (Gemini cobra distinto si la entrada pasa de cierto umbral). Un precio escrito en el código queda viejo y no se puede corregir sin publicar una versión nueva.
- **Un modelo sin precio no puede aparecer como gratis.** Mostrar US$ 0 donde no se sabe es mentir.
- **La configuración no se edita a mano (ADR-0015):** los precios se cambian desde merlin.

## Opciones

### Dónde vive el consumo

1. **Leer los `ModelResponded` en cada consulta.** No hay datos duplicados, pero el costo de cada consulta crece con la historia: hay que decodificar el JSON de cada evento.
2. **Que `merlin-core` escriba una fila de uso después de guardar el evento.** Es rápido de leer, pero son dos escrituras: si el proceso se cae entre ellas, falta una fila, y nadie lo nota.
3. **Proyección en la misma transacción del append.** Cuando el store guarda un `ModelResponded`, en la misma transacción inserta una fila en `usage_events` con los números sacados del propio payload (`json_extract` de SQLite). No hay ventana de inconsistencia, la proyección se puede reconstruir desde los eventos y el store no necesita conocer `merlin-protocol`. Es lo mismo que ya hace con la tabla `sessions`.

### Cuándo se calcula el costo

1. **Al escribir, guardado en la fila.** Leer es lo más barato, pero un precio que falta o que estaba mal queda congelado.
2. **Al leer, cruzando con la tabla de precios por modelo y fecha.** Cada fila usa el precio vigente en su momento (`valid_from`), y un precio agregado después corrige la historia de forma explícita. Con índices, el cruce cuesta poco: hay pocas filas de precios y muchas de uso.

## Decisión

**Opción 3 para el consumo y opción 2 para el costo.** El store proyecta cada `ModelResponded` a `usage_events` en la misma transacción. El costo se calcula al consultar, con una tabla de precios versionada por fecha que se edita desde merlin.

### 1. Tablas (migración nueva del store)

- **`sessions`** (ya existe) suma columnas que se llenan al guardar `SessionStarted`: `provider`, `model`, `project`, `role` (`main` o `melba`, ADR-0018) y `started_ts`.
- **`usage_events`**: una fila por `ModelResponded`.

  | Columna | Qué es |
  | --- | --- |
  | `session_id`, `event_offset` | Clave primaria: apuntan al evento. Repetir el append no duplica |
  | `ts` | Momento del evento |
  | `input`, `output`, `cache_read`, `cache_write` | Tokens del paso |
  | `latency_ms`, `ttft_ms` | Duración del paso y tiempo hasta el primer token, si el evento los trae (campo nuevo opcional de `ModelResponded`) |

  El proveedor, el modelo, el proyecto y el rol se sacan de `sessions` con un join: no se repiten por fila. Índices por `ts` y por `session_id`.
- **`prices`**: `provider`, `model`, `valid_from`, `above_input_tokens` (umbral de tramo, 0 = base) y los cuatro precios en micro-USD por millón de tokens. Clave: `(provider, model, valid_from, above_input_tokens)`. Una migración carga los precios conocidos de los modelos de Gemini que usa merlin, con su fecha y la fuente en un comentario.

### 2. La proyección

- En `append`, si `kind = ModelResponded`, se inserta en `usage_events` dentro de la misma transacción, con `json_extract(CAST(payload AS TEXT), '$.usage.input')`, etc. El `CAST` es obligatorio porque SQLite ≥ 3.45 interpreta un BLOB como JSONB.
- Lo mismo con `SessionStarted` → columnas de `sessions`.
- **Relleno:** la migración puebla `usage_events` y las columnas nuevas de `sessions` desde los eventos que ya existen. `merlin usage --rebuild` lo repite si algún día hace falta (por ejemplo, tras corregir la proyección).
- El costo de la proyección por append está acotado: medirlo contra el append actual (`--example store`), con un presupuesto de < 5 % más.

### 3. Costo al leer

- Por cada fila de uso: el precio del mismo `provider` y `model` con el `valid_from` más reciente que no pase su `ts`, y el tramo según `input + cache_read + cache_write`. Se aplica `Pricing::cost`, que ya existe y redondea en micro-USD enteros.
- **Sin precio:** la fila cuenta sus tokens, pero el costo es «sin precio», nunca 0. Los totales dicen «US$ 1,23 + N llamadas sin precio». Un modelo local (Ollama, más adelante) tiene precio 0 explícito.
- **Reintentos (`ModelRetry`) y pasos cancelados a mitad del stream:** no traen `usage`, así que no cuentan. Es una subestimación conocida y documentada: el proveedor puede cobrar una respuesta parcial.

### 4. Precios desde merlin (sin editar archivos)

- `merlin prices` lista los precios vigentes y los modelos usados que no tienen precio.
- `merlin prices set <provider> <model> --input <US$/Mtok> --output … --cache-read … --cache-write … [--from <fecha>] [--above <tokens>]` agrega una versión; no sobrescribe la historia. La validación vive en `merlin-domain`: valores ≥ 0, fecha no futura más allá de 1 año, y tramos crecientes.
- **TUI:** el panel de configuración (#123) tiene una sección de precios. Lista los vigentes, marca los modelos usados sin precio y permite agregar una versión nueva con el mismo formulario y la misma validación que la CLI. Nunca sobrescribe la historia.

### 5. `merlin usage`

- `merlin usage [--today | --week | --month | --since <fecha>] [--by day|session|project|model|role] [--json]`. Por defecto: los últimos 7 días, agrupados por día.
- Columnas: llamadas, tokens de entrada, salida, caché leída y escrita, % de caché, costo y llamadas sin precio.
- `merlin usage --session <id>` da el detalle por paso, para comparar con el simulador de costo (#28).
- Se lee con un lector propio, sin pasar por el daemon. La DB es WAL y los lectores no bloquean al escritor, así que funciona aunque el daemon no corra.

### 6. En vivo, en la TUI

- La status line suma **US$ de la sesión** y **% de caché**, siempre visibles (en modo simple y en detallado). El daemon calcula el costo de la sesión al responder `ListSessions` o `Subscribe` y lo actualiza con cada `ModelResponded`. El cliente no consulta la DB.
- Una revisión de Melba muestra su costo en el `ReviewFinished` (ADR-0018). Es el primer dato del «ROI de Melba» de `monitor.md`.

### 7. Avisos de gasto (configurables, sin pausa)

- Dos umbrales en la configuración global: `monitor.aviso_sesion_usd` (por defecto US$ 2) y `monitor.aviso_dia_usd` (por defecto US$ 10). Vacío = apagado. Se editan desde la TUI y desde `merlin config`.
- Cuando una sesión o el día cruzan su umbral, el daemon emite **una vez** un evento `SpendWarning { scope, limit, spent }` en esa sesión. La TUI lo muestra como aviso (y Manolo se preocupa, cuando esté conectado en M4). **No pausa ni bloquea nada.**
- El cruce se calcula en el daemon con el costo en vivo de la sección 6. Si hay llamadas sin precio, el aviso lo dice: el gasto real puede ser mayor.

### 8. Lo que no entra en v0

Detectores, optimizador, presupuestos que pausan por dinero, rollups por hora o por día, `context_snapshots` y exportar a OpenTelemetry. `usage_events` y `prices` son la base sobre la que se agregan sin migrar datos.

## Diagramas

### Escritura y lectura

```mermaid
flowchart LR
    subgraph escritura["Append (un hilo escritor, una transacción)"]
        ev["ModelResponded<br/>payload JSON"] --> tx{{"BEGIN"}}
        tx --> e[("events")]
        tx --> u[("usage_events<br/>json_extract del payload")]
        ss["SessionStarted"] --> s[("sessions<br/>provider, model, project, role")]
    end
    subgraph lectura["merlin usage (lector, sin daemon)"]
        q["consulta por período<br/>y agrupación"] --> j{{"join"}}
        u --> j
        s --> j
        p[("prices<br/>versionada por fecha y tramo")] --> j
        j --> r["tokens + US$<br/>+ llamadas sin precio"]
    end
    cfg["merlin prices set"] -->|"agrega una versión"| p
```

### Elegir el precio de una fila

```mermaid
flowchart TB
    f["fila de uso: provider, model, ts, tokens de entrada"] --> a{"¿hay precios de ese<br/>provider + model?"}
    a -->|"no"| sp["sin precio<br/>(no suma 0)"]
    a -->|"sí"| b{"¿alguno con<br/>valid_from ≤ ts?"}
    b -->|"no"| sp
    b -->|"sí"| c["el más reciente"] --> d["tramo: el mayor<br/>above_input_tokens ≤ entrada"] --> e["Pricing::cost → MicroUsd"]
```

## Casos de borde

| Caso | Qué pasa |
| --- | --- |
| Modelo sin precio | Tokens contados, costo «sin precio»; `merlin prices` lo lista |
| Precio agregado después de usar el modelo | Si su `valid_from` es anterior, las consultas nuevas lo usan y la historia se corrige de forma explícita |
| El proveedor cambia el precio | `prices set --from <fecha>`: lo anterior se sigue costeando con el precio viejo |
| Precio por tramo (entrada mayor a un umbral) | `above_input_tokens`; se elige el tramo por la entrada de ese paso |
| El proveedor no manda `usage` (stream cortado) | El `ModelResponded` trae ceros: la fila existe con 0 tokens y se marca para que no parezca una llamada gratis |
| Reintento o cancelación a mitad del stream | No hay `ModelResponded`: no cuenta (subestimación documentada) |
| Sesiones de antes de la migración | La migración las rellena desde `events` |
| Evento con un JSON que no tiene `usage` (versión vieja) | `json_extract` da NULL; se guardan ceros y la migración no falla |
| Dos daemons, o un append repetido | Clave `(session_id, event_offset)`: no hay filas duplicadas |
| Mucha historia (más de 1 M de filas) | Índice por `ts`; presupuesto: `merlin usage --month` < 50 ms con 1 M de filas (bench) |
| Overflow al sumar | `MicroUsd` y `Usage` suman saturando; las sumas en SQL se hacen en `INTEGER` de 64 bits |
| Zona horaria | Se guarda en UTC; `--by day` agrupa por el día local de la máquina |
| Moneda | Solo USD en v0 |
| Un aviso de gasto ya emitido | No se repite en la misma sesión o el mismo día, aunque siga subiendo |
| Se cambia el umbral a mitad de una sesión | Vale el nuevo desde el siguiente paso; si ya se pasó, avisa una vez |
| Precios base desactualizados | Son una base: `prices set` agrega una versión nueva y la base queda como historia |

## Consecuencias

- **Se gana:** el consumo nunca se desalinea de los eventos, consultar es barato y los precios se corrigen sin publicar una versión nueva. Nunca aparece un US$ 0 falso.
- **Se paga:** el store parsea JSON de dos tipos de evento al guardarlos (el costo se mide), hay una migración con relleno y los comandos `prices` y `usage` crecen con el tiempo.
- **Se cierra:** el precio no viaja en el evento. Si algún día un proveedor informa el costo exacto por llamada, irá como campo opcional del evento y tendrá prioridad sobre la tabla.
- **El HLD cambia:** `usage_events` y `prices` en el contenedor de la DB, y la tabla de crates suma el monitor dentro de `merlin-store` y `apps/merlin`. No hace falta un crate `merlin-monitor` en v0: llega con los detectores.
- **Cómo se verifica:**
  - Test de propiedad: la suma de `usage_events` de una sesión es igual a la suma de los `usage` de sus `ModelResponded`, también después de `--rebuild`.
  - Tests de costo: sin precio, con cambio de precio en el medio, con tramo y con redondeo.
  - Bench: append con proyección < 5 % más lento que sin ella; `merlin usage --month` < 50 ms con 1 M de filas; arranque de `merlin usage` dentro del presupuesto de la CLI (< 50 ms).
  - En la TUI, el US$ de la sesión coincide con `merlin usage --session <id>`.
  - Tests del aviso de gasto: se emite una sola vez por sesión y por día, y con umbral vacío no se emite.

## Decisiones de la revisión

Respuestas de Fabio (2026-12-06). Mandan sobre el resto del documento si algo choca.

- **Precios iniciales:** se cargan como base los de los modelos de Gemini que usa merlin, con su fuente y su fecha. Se corrigen con versiones nuevas.
- **Avisos de gasto:** configurables, por sesión y por día, sin pausa (sección 7).
- **Status line:** el US$ de la sesión va siempre en la barra de estado.
- **Precios desde la TUI:** sí, en el panel de configuración, además de la CLI.
