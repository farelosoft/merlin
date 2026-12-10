# Modelos y proveedores

merlin habla con varios proveedores de modelos. Un modelo se nombra siempre
`proveedor/modelo` (ADR-0020):

| Proveedor | Ejemplo | Key en el llavero | Notas |
| --- | --- | --- | --- |
| `gemini` | `gemini/gemini-4-hydrogen` | `merlin-gemini` | Adaptador nativo. Un id sin prefijo es de Gemini. |
| `groq` | `groq/openai/gpt-oss-120b` | `merlin-groq` | Plan gratis: 8K tokens por minuto y 200K por día por modelo. |
| `cerebras` | `cerebras/gpt-oss-120b` | `merlin-cerebras` | El más rápido (~0,3 s por paso) y con más cuota diaria. |
| `openrouter` | `openrouter/google/gemma-4-31b-it:free` | `merlin-openrouter` | Solo se listan los modelos `:free` con tools. Nunca se usan proveedores que guarden los prompts. |
| `openai` | `openai/gpt-5` | `merlin-openai` | API de OpenAI o cualquier servidor compatible. |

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

En la TUI: `ctrl-o` y después `m` (o `Enter` en «Modelo por defecto»).
Escribe para buscar, `↑↓` para moverte, `Enter` para elegirlo y `ctrl-r`
para actualizar la lista.

- La lista la guarda el daemon en `merlin.db` y se actualiza como mucho una
  vez al día. Abrirla no toca la red ni gasta cuota.
- El modelo elegido lo usan las **sesiones nuevas**. Cambiar el de una
  sesión abierta llega con el respaldo entre proveedores (#150).
- Para una sola tarea: `merlin run --model groq/openai/gpt-oss-120b …` o
  `merlin --model …`.

Qué modelo se usa, en orden: el que pidas (`--model`), `model.default` de la
configuración, `$MERLIN_MODEL` y, si no hay nada, `gemini/gemini-4-hydrogen`.

## Cuando se acaba la cuota

Un 429 por minuto se reintenta solo, con la espera que diga el proveedor.
Si se acabó la cuota del día, el error dice «cuota agotada» y no se
reintenta: elige otro modelo con `merlin model`. Cambiar solo de proveedor
es #150.
