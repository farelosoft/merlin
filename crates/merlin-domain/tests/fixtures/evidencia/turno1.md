Se añadió un manejo especial para los errores 404 que provienen de OpenRouter y que indican que la política de datos bloquea el endpoint.  
En `crates/merlin-model-openai/src/error.rs` ahora, cuando el provider es **openrouter** y el mensaje contiene *data policy*, el `PortError::NotFound` incluye un mensaje más útil que sugiere cambiar de modelo con **⌃O m** o el comando `merlin model`.  
Se realizó el commit correspondiente.  

(Se modificó `error.rs` y se confirmó el cambio con un commit).
