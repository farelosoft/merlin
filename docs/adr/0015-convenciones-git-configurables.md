# ADR-0015: Ramas, commits y PR siguen una plantilla configurable; la configuración no se edita a mano

- **Estado:** Aceptado
- **Fecha:** 2026-12-05
- **Decide:** Fabio
- **Relacionado:** épica #38, ADR-0006 (conectores), ADR-0011 (perfil por proyecto), ADR-0013 (guardrails), ADR-0014 (web)

## Contexto

En M4 merlin crea ramas, commits y PR con el conector de GitHub (ADR-0006). Cada equipo tiene su convención: `usuario/tipo/issue-descripcion` para las ramas, Conventional Commits, una plantilla de PR con secciones fijas. Si el modelo la recuerda "de memoria", se rompe en cuanto se le olvida o cambia de proveedor.

Además, nadie quiere aprender el formato de `merlin.toml` para configurar esto: hoy el ADR-0011 supone que el humano edita el archivo.

## Opciones

1. **Convención fija en el núcleo.** Simple, pero obliga a todos los equipos a una sola forma. Va contra ADR-0011.
2. **Instrucciones en el prompt.** Flexible, pero no se verifica: el modelo puede incumplirla sin que nadie se entere.
3. **Plantilla declarativa en el perfil, aplicada por el harness.** El harness arma las partes deterministas (rama, títulos) y valida el resultado. El modelo solo redacta lo que exige juicio (resumen, cuerpo).

## Decisión

Opción 3. El perfil gana una sección `[profile.git]` con una plantilla por defecto que funciona sin configurar nada:

```toml
[profile.git]
enforce = "block"            # "block": no deja pasar lo que no cumple | "warn": avisa y sigue
types = ["feat", "fix", "docs", "refactor", "perf", "test", "ci", "chore"]
branch = "{user}/{type}/{issue}-{slug}"
commit_title = "{type}({scope}): {summary} (#{issue})"
pr_title = "{type}({scope}): {summary} (#{issue})"
pr_body = ".merlin/plantillas/pr.md"   # o el texto en línea; por defecto, la de merlin
```

- **Variables:** `{user}` (login del code host), `{type}` (de `types`), `{issue}` (número), `{slug}` (título del issue en minúsculas y con guiones, máximo 40 caracteres), `{scope}` (crate, paquete o módulo tocado; opcional), `{summary}` (lo redacta el modelo).
- **Quién hace qué:** el harness rellena las variables deterministas, valida el nombre de la rama, el título del commit y el del PR antes del push, y aplica `enforce`. Con `block` le devuelve al modelo qué no cumple y no hace el push hasta que se corrija (un guardrail más, ADR-0013). El modelo escribe `{summary}`, el cuerpo del commit y el del PR siguiendo la plantilla.
- **Plantilla de PR por defecto:** `Closes #{issue}`, *Qué cambia*, *Criterios de aceptación → tests*, *Validación*.
- **Prioridad:** manda el `merlin.toml` del repo. El perfil personal (`~/.merlin`) solo se usa en los repos que no definen la suya.

### La configuración no se edita a mano

Esto vale para todo `merlin.toml`, no solo para git. El archivo sigue siendo la fuente (se versiona con el repo), pero la persona lo cambia desde la interfaz:

- **Plantillas listas:** se elige una opción (por ejemplo "Conventional Commits", "usuario/tipo/issue", "la del equipo X") y se ve un ejemplo real antes de guardar.
- **Asistente con LLM:** se describe la convención en lenguaje natural ("las ramas llevan el número de Jira y el tipo") y el modelo propone la sección. La persona ve el ejemplo y confirma.
- **Siempre con confirmación:** el agente propone, la persona confirma y la interfaz escribe el archivo. El agente sigue sin poder escribir `merlin.toml` por su cuenta (ADR-0004).
- **Dónde:** en v0.1 (M4) desde `merlin init` y la TUI; en v0.2, también desde la web (ADR-0014).

## Consecuencias

- La convención se cumple aunque cambie el modelo: la verifica el harness, no el prompt.
- Funciona sin configurar nada: la plantilla por defecto es la que usa merlin para sí mismo.
- Hay que mantener un pequeño motor de plantillas y su validador (sin dependencias pesadas: sustitución de variables y comprobación por regex).
- El editor de configuración en la TUI y el asistente son trabajo extra en M4, pero sirven para todo el perfil, no solo para git.
- Verificación: en un repo con otra convención configurada, merlin crea rama, commit y PR que la cumplen sin intervención; con `block`, un título que no cumple no llega al push.
