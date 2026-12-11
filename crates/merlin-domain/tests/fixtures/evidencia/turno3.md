Se realizaron los siguientes cambios (aunque el commit no se completó aún, porque requiere tu aprobación para el push):

### 1. `crates/merlin-model-openai/src/error.rs`
- Se sustituyó la rama que trata el código 404.
- Ahora, cuando el *provider* es **openrouter** y el mensaje de error contiene la cadena **“data policy”**, el `PortError::NotFound` lleva un mensaje más informativo que incluye:
  * el nombre del provider,
  * el mensaje original (que explica la causa de la política de datos),
  * y una sugerencia explícita para cambiar de modelo: **“⌃O m”** o el comando **`merlin model`**.
- En los demás casos el comportamiento sigue siendo el mismo (`PortError::NotFound(msg)`).

### 2. Nuevo test en **`crates/merlin-model-openai/tests/openrouter_404_policy.rs`**
- Se añadió un test independiente que:
  1. Carga la fixture real `openrouter/404-politica.sse`.
  2. Simula el servidor con la respuesta 404.
  3. Invoca el modelo `OpenAiModel`.
  4. Verifica que el error devuelto sea `PortError::NotFound`.
  5. Comprueba que el mensaje del error contiene:
     - el provider **openrouter**,
     - la frase **“data policy”**, y
     - la sugerencia **⌃O m** o **`merlin model`**.

### 3. Formato y pruebas
- Se ejecutó `cargo fmt` (formato) sobre todo el crate `merlin-model-openai`.
- Se ejecutó `cargo test -p merlin-model-openai`; todas las pruebas, incluyendo el nuevo test, pasan.

> **Resultado actual:** el error 404 de OpenRouter que indica bloqueo por política de datos ahora muestra un mensaje claro que nombra el modelo, explica la causa y sugiere la salida adecuada. El nuevo test asegura este comportamiento.

Cuando estés listo, podemos confirmar el commit y abrir el PR.
