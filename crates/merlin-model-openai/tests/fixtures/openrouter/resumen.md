# openrouter · plan gratis

Grabado el 2026-12-10. No se consiguió ningún stream con 200: solo quedan dos
errores reales. Repetir con `SKIP=429` cuando haya un modelo `:free` con
tools que no esté saturado (cada intento gasta de las 50 peticiones diarias).

| archivo | modelo | qué pasó |
| --- | --- | --- |
| `429-upstream` | `google/gemma-4-31b-it:free` | 429 del pool compartido de Google AI Studio (`limit_source: upstream_provider_shared_pool`), sin `retry-after`. Igual con `gemma-4-26b-a4b-it:free`. |
| `404-politica` | `nvidia/nemotron-3.5-lightning:free` | 404 «No endpoints found matching your data policy»: el único proveedor entrena con los prompts y merlin manda `data_collection: deny`. El catálogo lo lista igual. |

- El cuerpo de error trae `user_id` de la cuenta (redactado).
- El 429 no trae cabeceras de límite: la espera queda en la de por defecto.
