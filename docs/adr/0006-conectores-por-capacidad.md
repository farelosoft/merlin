# ADR-0006: Servicios externos como puertos por capacidad

- **Estado:** Aceptado (sin implementar; GitHub en M4)
- **Fecha:** 2026-12-03
- **Decide:** Fabio
- **Relacionado:** `mvp-v0.1.md#conectores`

## Contexto

merlin debe trabajar con GitHub, Jira, AWS y Railway, y los equipos usan combinaciones distintas. Un `if github` en el núcleo se multiplica con cada servicio nuevo.

## Decisión

El núcleo habla con **capacidades**: `CodeHost`, `CiProvider`, `IssueTracker`, `Deployer`, `RuntimeObserver`. Cada servicio es un adaptador que implementa una o varias y es un `Module` (feature de Cargo y toggle en la DB). El `merlin.toml` de cada proyecto dice qué adaptador cumple cada capacidad. Un servicio nuevo puede entrar primero por MCP y, si se vuelve crítico, pasar a adaptador nativo.

## Consecuencias

- Agregar Jira no toca el núcleo.
- La clase de permiso la fija el puerto: un `deploy` a producción es destructive venga de donde venga.
- Es la misma idea que el perfil por proyecto (ADR-0011): el núcleo no sabe con qué herramientas trabaja cada equipo.
