# Modelos y proveedores

merlin habla con varios proveedores de modelos. Un modelo se nombra siempre
`proveedor/modelo` (ADR-0020):

| Proveedor | Ejemplo | Key en el llavero | Notas |
| --- | --- | --- | --- |
| `gemini` | `gemini/gemini-4-hydrogen` | `merlin-gemini` | Adaptador nativo. Un id sin prefijo es de Gemini. |
| `groq` | `groq/openai/gpt-oss-120b` | `merlin-groq` | Plan gratis: 8K tokens por minuto y 200K por día por modelo. |
| `cerebras` | `cerebras/gpt-oss-120b` | `merlin-cerebras` | El más rápido (~0,3 s por paso) y con más cuota diaria. Plan gratis: 5 peticiones por minuto y 1M tokens por día. |
| `openrouter` | `openrouter/google/gemma-4-31b-it:free` | `merlin-openrouter` | Solo se listan los modelos `:free` con tools que tu configuración de privacidad de OpenRouter permite (los que entrenan con los prompts no aparecen). Nunca se usan proveedores que guarden los prompts. |
| `openai` | `openai/gpt-5` | `merlin-openai` | API de OpenAI o cualquier servidor compatible. |

## Probar con Claude Code (`claude-cli`)

Para desarrollar merlin sin depender de la cuota gratis, puede usar el
binario `claude` que ya tienes instalado y con sesión iniciada. Viene
apagado; se compila aparte:

```sh
cargo build --release -p merlin -p merlind --features merlin/claude-cli,merlind/claude-cli
merlin run --model claude-cli/sonnet "…"
```

También valen `claude-cli/haiku` y `claude-cli/opus`, y sirve en
`model.default`, `model.fallback` y el selector de la TUI. No lleva key.
Si `claude` no está en el `PATH`, indica dónde está con `MERLIN_CLAUDE_BIN`.

- Claude solo decide el siguiente paso: las tools, los permisos y el
  sandbox son los de merlin.
- **Gasta la misma cuota que Claude Code**, y más en sesiones largas, porque
  no aprovecha la caché de la conversación. Si `ANTHROPIC_API_KEY` está
  definida, `claude` puede cobrar a esa key.
- No lo uses para medir costo, caché ni latencia.

## Cargar una key

```sh
security add-generic-password -s merlin-groq -a merlin -w
```

La terminal la pide sin mostrarla. merlin la lee del llavero cada vez que
abre una sesión, así que no hace falta reiniciar nada. También sirve la
variable de entorno del proveedor (`GROQ_API_KEY`, `CEREBRAS_API_KEY`,
`OPENROUTER_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`).

## Ver y elegir modelos

```sh
merlin model                    # los modelos de cada proveedor; * el actual
merlin model --refresh          # pregunta de nuevo a todos
merlin model cerebras/gpt-oss-120b   # lo deja por defecto
```

En la TUI: `ctrl-o` y después `Enter` en «Modelo por defecto». Escribe
para buscar, `↑↓` para moverte, `Enter` para elegirlo y `ctrl-r` para
actualizar la lista.

- La lista la guarda el daemon en `merlin.db` y se actualiza como mucho una
  vez al día. Abrirla no toca la red ni gasta cuota.
- El modelo por defecto lo usan las **sesiones nuevas**.
- **El modelo de la sesión abierta** se cambia con `ctrl-o` y después `m`:
  la lista dice «Modelo de esta sesión». El turno siguiente sigue la misma
  conversación con el modelo nuevo, y en ella queda «Cambio de modelo: … →
  … (lo eligió la persona)». El modelo por defecto no cambia.
  - Solo entre turnos: con un turno en curso, una tool esperando tu
    aprobación o un mensaje en cola, merlin no lo cambia y dice por qué.
  - Un modelo sin key, o que no está en la lista de su proveedor, se
    rechaza y la sesión sigue con el que tenía.
  - Lo elegido pasa a ser el preferido de la sesión: si agota la cuota,
    el respaldo (abajo) vuelve a él, no al del inicio.
- Para una sola tarea: `merlin run --model groq/openai/gpt-oss-120b …` o
  `merlin --model …`.

Qué modelo se usa, en orden: el que pidas (`--model`), `model.default` de la
configuración, `$MERLIN_MODEL` y, si no hay nada, `gemini/gemini-4-hydrogen`.

## Cuando se acaba la cuota

Un 429 por minuto se reintenta solo, con la espera que diga el proveedor
(hasta 2 min). La TUI lo muestra: «↻ cerebras/gpt-oss-120b: límite de
peticiones del proveedor — reintento 1 en 58.0 s». Si se acabó la cuota del
día, el error dice «cuota agotada» y no se reintenta.

Con Cerebras, cada respuesta dice cuántas peticiones quedan en el minuto.
Cuando no queda ninguna, merlin no manda la siguiente (daría 429 y gastaría
un intento): espera a que se libere un lugar, o pasa al respaldo si la
espera es larga.

### Respaldo entre proveedores

Con una lista de respaldo, la sesión no se detiene: sigue con el siguiente
modelo disponible.

```sh
merlin config set model.fallback "groq/openai/gpt-oss-120b, cerebras/gpt-oss-120b"
```

En la TUI: `ctrl-o`, «Modelos de respaldo».

- Al agotarse la cuota del modelo activo, merlin pasa al primero de la
  lista que tenga cuota, **en el mismo turno**: lo que ya hizo el agente
  (archivos leídos, tools corridas) no se repite. Nunca cambia con tools a
  medio correr, solo entre pasos.
- La sesión anota el cambio (`ModelSwitched`) y la TUI lo dice: «Cambio de
  modelo: gemini/… → groq/… (gemini/… agotó su cuota)». La cabecera muestra
  el modelo nuevo.
- Si el activo pide esperar más de 15 s por su límite por minuto (Cerebras
  gratis pide ~1 min), merlin no espera: pasa al respaldo con el motivo
  «cerebras/… pidió esperar 58 s (límite de peticiones)». Esperas más
  cortas se esperan con el mismo modelo.
- Cuando pasa la hora en que el preferido recupera su cuota (la dice el
  proveedor; si no la dice, una hora), el turno siguiente vuelve a él.
- Si todos están agotados, el turno se detiene y dice cuál vuelve primero y
  en cuánto.
- Un proveedor saturado (503, «high demand») o que no responde también
  pasa al respaldo: tras 2 reintentos, en el mismo turno, con el motivo
  «gemini/… no responde (…)». Ese modelo queda de lado 5 min: si vuelves
  a escribir en la sesión, sigue con el respaldo, y después vuelve a
  probar el preferido. Sin respaldo, se usan los 4 reintentos.
- `merlin usage` separa el costo por el modelo que respondió cada paso.

### Cuando el modelo no responde

Si una llamada pasa **90 s sin ninguna respuesta** (ni un token ni un
pensamiento), merlin la corta y la reintenta; la TUI lo dice: «↻
gemini/…: sin respuesta del modelo en 90 s — reintento 1». Una respuesta
que ya empezó a llegar no se corta, aunque tarde. Para cambiar la espera
(10 a 600 s):

```sh
merlin config set model.sin_respuesta_s 120
```

En la TUI: `ctrl-o`, «Sin respuesta del modelo (s)». Vale para las
sesiones nuevas.
- Los modelos sin key o sin adaptador se saltan (lo anota el log del
  daemon).
