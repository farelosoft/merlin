Visto en la corrida de #169, con `model.fallback = groq/openai/gpt-oss-120b`. Tras el cambio de Cerebras a Groq (#201), el turno murió en el paso 9:

> petición inválida: groq: Request too large for model `openai/gpt-oss-120b` … tokens per minute (TPM): Limit 8000, Requested 11769

El plan gratis de Groq no admite ninguna petición de más de 8K tokens: como respaldo sirve solo con contextos chicos. Hoy ese 413 es `Invalid` y cierra el turno.

## Criterios de aceptación
- [ ] Un 413/400 «Request too large … TPM» es «este modelo no puede con esta petición»: el turno pasa al siguiente de la cadena o vuelve a esperar al preferido, no falla.
- [ ] El aviso dice la causa (límite de tokens por minuto del plan) y qué hacer.
- [ ] Test con la fixture real `groq/413.sse`.

