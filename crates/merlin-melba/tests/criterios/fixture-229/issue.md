Parte de #142. **ADR:** [0020](https://github.com/farelosoft/merlin/blob/main/docs/adr/0020-adaptador-openai-con-dialectos.md)

**Como** Fabio, **quiero** que el 404 de OpenRouter por la política de datos diga qué pasa y qué hacer, **para** cambiar de modelo sin adivinar.

Visto en #143: `nvidia/nemotron-3.5-lightning:free` responde 404 «No endpoints found matching your data policy» (fixture `openrouter/404-politica.sse`) y merlin muestra solo `NotFound`. Hoy todo 404 cae en `PortError::NotFound` en `crates/merlin-model-openai/src/error.rs`.

Separada de #200, que se queda con el filtro del catálogo. Es la tarea de prueba de #169 (issue real → PR desde la TUI).

## Criterios de aceptación
- [ ] Un 404 cuyo mensaje habla de la política de datos produce un error que nombra el modelo, la causa (ningún proveedor cumple `data_collection: deny`) y la salida (elegir otro modelo con ⌃O m o `merlin model`).
- [ ] Cualquier otro 404 se comporta igual que hoy.
- [ ] Test con la fixture real `openrouter/404-politica.sse`.

## Definición de listo
- `fmt`, `clippy` y `test` en verde.

