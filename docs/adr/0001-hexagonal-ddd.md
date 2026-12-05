# ADR-0001: Arquitectura hexagonal con el dominio en el centro

- **Estado:** Aceptado (retroactivo: ya implementado desde M0)
- **Fecha:** 2026-12-02
- **Decide:** Fabio
- **Relacionado:** `crates/merlin-domain`, `crates/merlin-ports`

## Contexto

merlin tiene que hablar con muchas cosas que cambian: proveedores de modelos (Gemini hoy, Anthropic y OpenAI-compatible después), SQLite, el sistema operativo (sandbox), GitHub, Jira, AWS y varias interfaces (CLI, TUI, web). Si las reglas del agente quedan mezcladas con cualquiera de esas piezas, cambiar de proveedor obliga a tocar el corazón del sistema.

## Opciones

1. **Capas clásicas** (UI → servicio → datos): conocida, pero el núcleo termina dependiendo de la base de datos y del HTTP.
2. **Hexagonal (puertos y adaptadores) + DDD**: el dominio define interfaces (*puertos*) y cada tecnología las implementa en un *adaptador*. Cuesta más trabajo al inicio.

## Decisión

Hexagonal + DDD. `merlin-domain` contiene las reglas puras (sesión, turno, permisos) y no hace I/O. `merlin-ports` define los traits (`ModelPort`, `ToolPort`, `EventStore`, `Clock`…) con *fakes* y tests de contrato. Todo lo demás es adaptador y depende hacia adentro.

## Consecuencias

- Un proveedor nuevo es un crate nuevo que pasa la suite de contrato del puerto, sin tocar el núcleo.
- Las reglas del dominio se prueban sin red ni disco, y por eso los tests son rápidos.
- Hay más crates y más tipos que en un diseño en capas. Se acepta ese costo.
