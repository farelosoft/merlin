# ADR-0011: Agnóstico al stack: todo lo específico del lenguaje vive en el perfil del proyecto

- **Estado:** Aceptado (2026-12-05)
- **Fecha:** 2026-12-05
- **Decide:** Fabio
- **Relacionado:** ADR-0006, ADR-0010, ADR-0012

## Contexto

merlin está escrito en Rust, pero los proyectos en los que trabaja pueden ser Python, PHP, TypeScript, Go o mezclas. Si el núcleo sabe que "los tests se corren con `cargo test`", cada stack nuevo es un cambio de código. Además cada equipo tiene sus propias convenciones, guías y exigencias de documentación.

Hoy `merlin.toml` solo lleva la política de permisos (`apps/merlin/src/config.rs`).

## Opciones

1. **Detectar el stack y codificar reglas por lenguaje en el núcleo**: cómodo al inicio, pero no escala y choca con los monorepos.
2. **Perfil declarativo por proyecto** en `merlin.toml`: el núcleo solo ejecuta lo que el perfil declara. La detección automática propone el perfil y el humano lo confirma.

## Decisión

Opción 2. El perfil del proyecto declara:

```toml
[project]
name = "pagos-api"

[profile]
languages = ["python"]
guides = ["AGENTS.md", "docs/arquitectura.md"]   # entran al context pack (ADR-0007)

[profile.commands]           # sensores: el harness los corre y lee el código de salida
build = "uv run python -m compileall src"
test  = "uv run pytest -q"
lint  = "uv run ruff check ."
fmt   = "uv run ruff format --check ."

[profile.tasks.feature]      # exigencias de la puerta (ADR-0010)
requires = ["criterios", "adr_si_aplica"]

[context]
working_window = 200_000     # ADR-0008

[connectors]                 # ADR-0006
code_host = "github"
issue_tracker = "jira"
```

- **Monorepo**: un perfil por carpeta (`[[profile.packages]]` con su ruta), y el núcleo usa el más cercano al archivo tocado.
- **Detección**: `merlin init` mira los archivos del repo (`Cargo.toml`, `pyproject.toml`, `package.json`, `composer.json`…) y propone un perfil. El humano lo revisa. Nada se aplica sin confirmación.
- `merlin.toml` sigue siendo de solo lectura para el agente (ADR-0004): el agente puede proponer cambios, pero no aplicarlos.

## Consecuencias

- Un stack nuevo no toca el código de merlin: es un perfil.
- Los sensores son comandos del proyecto, así que la definición de "listo" (tests en verde) es la que el equipo ya usa.
- El perfil es configuración que hay que mantener. La detección reduce el costo inicial.
- Verificación: usar merlin en un repo Python y otro PHP sin cambiar una línea del núcleo.

## Decisiones de la revisión

Respuestas a las preguntas abiertas (#39, 2026-12-05). Mandan sobre el resto del documento si algo choca.

- **Perfil personal:** sí. `~/.merlin` guarda preferencias (modelo, ventana de trabajo, guías propias) y complementa al `merlin.toml` del repo. Solo puede endurecer reglas, nunca aflojarlas: los permisos y guardrails del repo mandan.
- **Plantillas:** merlin trae plantillas para los stacks comunes (Rust, Python, Node/TypeScript, PHP, Go). `merlin init` detecta el stack, elige la plantilla y la muestra para confirmar o ajustar.
