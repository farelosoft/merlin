# ADR-0005: Agnóstico al proveedor de modelos

- **Estado:** Aceptado (Gemini implementado; Anthropic en #12)
- **Fecha:** 2026-12-03
- **Decide:** Fabio
- **Relacionado:** `crates/merlin-ports` (`ModelPort`), `crates/merlin-model-gemini`, #12

## Contexto

Los modelos cambian cada pocos meses, con precios y capacidades distintas. Atarse a uno es atarse a su precio y a sus límites. Además Melba rinde mejor con un modelo de otra familia que el implementador.

## Opciones

1. **SDK de un proveedor**: es lo más rápido para empezar, pero quedas cautivo de él.
2. **Crate genérico** (`genai`) detrás del puerto: cubre muchos proveedores, pero pierde funciones finas como el caché de prompts y el *thinking*.
3. **`ModelPort` propio con adaptadores nativos** y capacidades declaradas (`ctx_window`, `prompt_cache`, `thinking`…).

## Decisión

Opción 3. El loop habla con tipos propios (`Message`, `Content`, `Usage`, `StopReason`). Cada adaptador declara qué sabe hacer y el harness se adapta. Por ejemplo, sin caché arma un contexto más agresivo.

## Consecuencias

- Cambiar de modelo o asignar uno por rol (implementador, Melba) es configuración.
- Cada proveedor cuesta un adaptador propio que hay que mantener.
- La ventana de contexto del modelo es un dato del adaptador. merlin decide cuánta usar (ADR-0008).
