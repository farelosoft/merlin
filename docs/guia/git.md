# Ramas, commits y PR con la plantilla del proyecto

Cuando merlin trabaja desde un issue, crea la rama, hace los commits y abre
el PR. Para que todo salga con el formato de tu equipo, sigue una
**plantilla** (ADR-0015). Sin configurar nada usa la de merlin:

| Qué | Plantilla por defecto | Ejemplo |
| --- | --- | --- |
| Rama | `{user}/{type}/{issue}-{slug}` | `victorfrl/feat/62-plantilla-de-git` |
| Título del commit | `{type}({scope}): {summary} (#{issue})` | `feat(git): plantilla de ramas (#62)` |
| Título del PR | igual que el del commit | |
| Cuerpo del PR | `Closes #{issue}`, *Qué cambia*, *Criterios de aceptación → tests*, *Validación* | |

## Quién rellena qué

- **merlin (el harness)** pone lo que se sabe con certeza: `{user}` (tu
  usuario de GitHub), `{issue}` (el número), `{slug}` (el título del issue en
  minúsculas, sin tildes y con guiones, como mucho 40 caracteres) y elige
  `{type}` de la lista.
- **El modelo** redacta lo que pide juicio: `{summary}` (qué cambia, en una
  línea), `{scope}` (el módulo tocado) y el cuerpo del commit y del PR.
- **Antes del push**, merlin revisa la rama, cada título y el cuerpo del PR.
  Si algo no cumple, se lo devuelve al modelo con lo que falla, por ejemplo:

  ```
  el título del commit: el tipo `feature` no está en la lista (feat, fix, docs, …)
  el cuerpo del PR: falta la línea `Closes #62`
  ```

`({scope})` y ` (#{issue})` son opcionales: si faltan, desaparecen con su
paréntesis (`fix: arregla x`).

## Cambiar la plantilla

La plantilla vive en la sección `[profile.git]` del `merlin.toml` del repo.
Lo que no pongas toma el valor por defecto:

```toml
[profile.git]
enforce = "block"   # "block": no hace push si algo no cumple · "warn": avisa y sigue
types = ["feat", "fix", "docs", "refactor", "perf", "test", "ci", "chore"]
branch = "{user}/{type}/{issue}-{slug}"
commit_title = "{type}({scope}): {summary} (#{issue})"
pr_title = "{type}({scope}): {summary} (#{issue})"
pr_body = ".merlin/plantillas/pr.md"   # o el texto en línea
```

- **Variables que valen:** `user`, `type`, `issue`, `slug`, `scope` y
  `summary`. En la rama no valen `summary` ni `scope`.
- **Cuerpo del PR:** merlin exige las líneas fijas de la plantilla (los
  títulos que empiezan con `#` y la de `Closes`); el resto lo escribe el
  modelo. Si es un archivo, tiene que estar dentro del repo.
- **Qué plantilla manda:** la del repo. Tu plantilla personal
  (`[profile.git]` en `~/.merlin/merlin.toml`) solo se usa en los repos que
  no tienen la suya.
- Una plantilla con errores (una variable que no existe, un `enforce` raro)
  se rechaza con un mensaje que dice qué arreglar.

Por ahora la sección se escribe en el archivo; elegir una plantilla lista o
describirla en palabras desde `merlin init` y la TUI llega con la HU #63.
