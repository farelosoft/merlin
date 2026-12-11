Se implementó el manejo especializado para el error 404 de OpenRouter que indica bloqueo por política de datos.

**Cambios realizados**
1. **`crates/merlin-model-openai/src/error.rs`**  
   - En la rama del `404` ahora se detecta si el provider es **openrouter** y el mensaje contiene *data policy*.  
   - Se genera un `PortError::NotFound` con un mensaje que incluye el mensaje original y, además, sugiere cambiar de modelo con **⌃O m** o el comando `merlin model`.

2. **Nuevo test** en **`crates/merlin-model-openai/tests/fixtures_reales.rs`**  
   - Busca el fixture `openrouter/404-politica.sse`.  
   - Ejecuta la llamada al modelo y verifica que el error sea `PortError::NotFound` y que el mensaje contenga :
     - el provider (`openrouter`),
     - la indicación de política de datos,
     - y la sugerencia “cambia de modelo con ⌃O m o `merlin model`”.

3. **Formato y pruebas**  
   - Ejecutado `cargo fmt` para el crate `merlin-model-openai`.  
   - Ejecutado `cargo test -p merlin-model-openai`; todas las pruebas pasan.

**Resultado**  
Ahora, cuando OpenRouter devuelve un 404 por política de datos, el usuario recibe un mensaje claro que indica el motivo y le indica concretamente cómo cambiar de modelo, cumpliendo los criterios de aceptación del issue #204.
