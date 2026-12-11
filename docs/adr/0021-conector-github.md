# ADR-0021: El conector GitHub lleva un issue hasta un PR con checks; el harness hace commit, push y espera, y el modelo solo redacta

- **Estado:** Aceptado (2026-12-08)
- **Fecha:** 2026-12-08
- **Decide:** Fabio
- **Relacionado:** ADR-0006 (puertos por capacidad), ADR-0004 (sandbox y permisos), ADR-0012 (worktrees), ADR-0013 (guardrails), ADR-0015 (convenciones git), ADR-0018 (Melba), `docs/mvp-v0.1.md` (M4 y criterio «1 issue real a PR»), `crates/merlin-ports/src/code_host.rs`

## Contexto

El criterio de salida de la v0.1 es que Fabio resuelva **un issue real hasta un PR** en un repo propio, usando merlin. Hoy merlin edita, prueba y revisa con Melba, pero el último tramo lo hace la persona a mano: rama, commit, push, abrir el PR y mirar el CI.

Lo que ya existe:

- ADR-0006 decide que GitHub entra como adaptador de capacidades, nunca con un `if github` en el núcleo.
- `merlin-ports` ya tiene los puertos `CodeHost` (`push`, `open_pull_request`, `find_pull_request`) y `CiProvider` (`checks`, `failed_log`, `rerun`), con su clase de permiso (`Write` para los tres que publican) y sus fakes. Falta el adaptador.
- El MVP deja `IssueTracker` para la v0.2 («sin issues ni reviews»), pero el criterio de salida empieza en un issue.
- El sandbox protege `.git/hooks`, `.git/config` y `.git-credentials`, y la red se da por proceso (`shell` sin red, `shell.net` con red completa y siempre con aprobación).
- ADR-0015 decide la plantilla de rama, commit y PR, y que el harness la valide antes del push (Feature #61, todavía sin implementar).
- ADR-0012 decide un worktree por tarea, pero las tareas (ADR-0009) todavía no existen: hoy una sesión trabaja sobre la carpeta del proyecto.

Fuerzas:

- **Seguridad:** el token de GitHub puede publicar en nombre de la persona. El modelo nunca debe verlo, y un comando del agente no debe poder usarlo.
- **Costo:** esperar el CI puede tardar 5–30 min. Si el modelo «espera» haciendo consultas, gasta tokens y pasos por nada.
- **Rendimiento:** consultar el estado del CI cada pocos segundos gasta cuota de la API (5.000 peticiones por hora con token).
- **Lo determinista lo hace el harness:** nombre de rama, push, abrir o actualizar el PR y leer checks no necesitan juicio. Redactar el mensaje del commit y el cuerpo del PR sí.

## Opciones

1. **El agente usa `gh` y `git` con `shell.net`.** No hay que escribir nada, pero el token queda al alcance de cualquier comando con red, cada paso pide aprobación como acción destructiva, el modelo gasta pasos esperando el CI y no queda nada tipado en el store.
2. **Servidor MCP de GitHub.** Rápido de conectar, pero gasta muchos tokens en definiciones de tools, el permiso lo decide el servidor y no el puerto, y ADR-0006 lo deja como vía rápida para servicios no críticos. GitHub es crítico en la v0.1.
3. **Adaptador nativo `merlin-github` detrás de los puertos.** El harness hace las operaciones remotas con un token que solo él lee. El modelo ve pocas tools con su clase de permiso, y la espera del CI la hace el daemon sin modelo.

## Decisión

**Opción 3.** GitHub es el tramo final del flujo de la v0.1. Tiene que ser seguro, barato en tokens y verificable, y eso exige que el harness lo controle.

### 1. Crate y puertos

- Crate `crates/merlin-github` (feature de Cargo `github`, activa por defecto, y toggle en la DB como `Module`). Implementa `CodeHost` y `CiProvider` sobre la API REST v3 con `ureq` (el mismo cliente HTTP que Gemini; no se suma uno nuevo).
- **Leer el issue se adelanta a la v0.1** como una sola operación de solo lectura, `IssueTracker::issue(repo, number) -> Issue { title, body, labels, state, url }`. El resto de `IssueTracker` (crear, mover estado, comentar) sigue en la v0.2.
- **El repo sale del remoto:** `origin` se lee con `git remote get-url` dentro del sandbox en solo lectura (`merlin-git`) y se convierte en `RepoRef`. GitHub Enterprise queda para después, con una URL base en el perfil.
- **El push no va por la API.** Lo hace `git push` (sección 3), porque git ya sabe empaquetar objetos y la API no tiene un equivalente barato.

### 2. Credenciales

- El token vive en el llavero, servicio `merlin-github`, igual que las keys de los modelos. Nunca va a la DB, a los logs ni al historial, y el redactor de `merlin-domain` lo reconoce (`ghp_`, `github_pat_`, `gho_`).
- **Alta guiada:** `merlin config` (y la TUI) ofrece dos caminos: pegar un *fine-grained token* con los permisos mínimos (contents, pull requests, actions, issues: lectura y escritura donde aplique) o **importar el de `gh`** (`gh auth token`) una vez, con confirmación. merlin no llama a `gh` en cada operación.
- La variable `GITHUB_TOKEN` sirve para CI y pruebas, como `GEMINI_API_KEY`.

### 3. Rama, commit y push: los hace el harness

El modelo no corre `git commit` ni `git push` por `shell`. Tiene tools tipadas que ejecuta el harness:

| Tool | Clase | Qué hace el harness | Qué aporta el modelo |
| --- | --- | --- | --- |
| `git.branch` | write | Crea la rama desde la base con la plantilla de ADR-0015 (`{user}/{type}/{issue}-{slug}`) y la valida | El `type` |
| `git.commit` | write | Stage de los archivos tocados en la sesión, valida el título con la plantilla y hace el commit; los hooks de commit corren en el sandbox, sin red y sin token | Resumen y cuerpo |
| `pr.open` | write | Push de la rama y abre el PR, o actualiza el que ya existe (`find_pull_request`); nunca duplica | Título y cuerpo según la plantilla de PR |
| `ci.status` | read | Estado de los checks del último push, y la cola del log de un check fallido, ya redactada y por handle | Nada |

**Commits firmados (#206).** Con `commit.gpgsign` activo, el commit se hace en el sandbox sin firma (con sus hooks) y el harness lo rehace firmado fuera, con `git commit-tree -S` (sin hooks): mismo árbol, padres, mensaje, identidad y fechas. La clave (`~/.gnupg`, `~/.ssh`) no se abre al sandbox, porque los hooks corren scripts del workspace que el agente puede escribir. La configuración que se usa para firmar es la de la persona: `.git/config` está protegido. Si la firma falla, el commit se deshace y el error lo dice; merlin nunca desactiva la firma.

Reglas del push:

1. **Nunca forzado.** El puerto no tiene ese caso, y el comando es fijo: `git push origin <rama>:<rama>`, sin flags que el modelo pueda agregar.
2. **El token solo llega al proceso `git push`,** por variables de entorno (`GIT_CONFIG_COUNT` / `GIT_CONFIG_KEY_0` / `GIT_CONFIG_VALUE_0` con `http.extraHeader`) y no por argumentos, que se ven en `ps`. El proceso corre en el sandbox con red y con el workspace en solo lectura, salvo `.git/refs` y `.git/logs`.
3. **Los hooks del repo no ven el token.** El push va con `--no-verify`. Las verificaciones locales las corren antes los sensores del perfil (ADR-0013); si el perfil no tiene sensores, se corre `git hook run pre-push` sin red y sin token.
4. **Rama protegida:** `pr.open` se niega a empujar a la rama base o a la que el perfil marque como protegida (`main` por defecto). Es una regla del harness y no depende del prompt.

### 4. Esperar el CI: lo hace el daemon, no el modelo

- Tras un push, el daemon consulta `checks` con backoff (15 s, 30 s, 60 s, tope de 60 s) hasta que terminen todos o pasen 45 min. Las consultas usan `ETag`, y una respuesta `304` no gasta cuota.
- Cada cambio de estado queda como evento `ChecksUpdated`. El modelo no está en un turno mientras tanto: no gasta tokens ni pasos.
- **Si falla un check**, la TUI muestra la tarjeta con el check y la cola del log. Pasárselo al agente es un comando de la persona (`PassCiFailure`), como `PassFindings` de Melba. El ciclo automático (falla → arreglo → push) llega con Bob.
- `rerun` es `write` y pide aprobación.

### 5. Permisos por defecto

| Operación | Por defecto | Por qué |
| --- | --- | --- |
| `git.branch`, `git.commit` | Permitido | Es local y se deshace con git |
| Primer `pr.open` de la rama | Pide aprobación | Publica trabajo hacia otras personas |
| `pr.open` siguientes de la misma rama (más commits al mismo PR) | Permitido | La persona ya aceptó publicar esa rama |
| `ci.status`, leer el issue | Permitido | Solo lectura |
| `rerun` | Pide aprobación | Gasta recursos compartidos |

El perfil del repo puede endurecer esta tabla, nunca ablandar el push a la rama base.

### 6. Eventos nuevos en el protocolo

Campos opcionales y enums `#[non_exhaustive]`, retrocompatibles:

- `IssueLoaded { repo, number, title, url }`: la sesión empezó desde un issue. Su cuerpo va como mensaje inicial.
- `BranchCreated { name, base }`, `Committed { sha, title }`, `Pushed { branch, sha }`.
- `PullRequestOpened { number, url, draft, updated }`.
- `ChecksUpdated { sha, passed, failed, pending, failed_names, failed_ids, timed_out }` (`failed_ids` para `PassCiFailure`; `timed_out` cuando pasaron los 45 min).
- Comando nuevo: `PassCiFailure { session, check_id }`.

### 7. Cómo empieza el flujo en la v0.1

`merlin` → «nueva sesión desde issue» (o `merlin run --issue 123`). El harness lee el issue, crea la rama y arranca la sesión con el issue como primer mensaje. Sin tareas ni worktrees (ADR-0009 y ADR-0012 llegan después), **la sesión trabaja en la carpeta del proyecto** y el harness exige que el árbol esté limpio antes de crear la rama. Cuando existan las tareas, el mismo flujo corre dentro de su worktree sin cambiar el conector.

## Consecuencias

- El criterio de salida de la v0.1 se puede cumplir de punta a punta: issue → rama → cambios → Melba → commit → PR → checks.
- El token no está al alcance del modelo ni de los comandos del agente, y un push forzado o a `main` no existe como operación.
- Esperar el CI no cuesta tokens. Con `ETag`, tampoco gasta la cuota de la API.
- Se paga: un crate más, cuatro tools y seis eventos; la Feature #61 (plantilla de git) pasa a ser requisito de este flujo; y saltarse los hooks del repo en el push obliga a que los sensores del perfil cubran lo que hacían esos hooks.
- Queda fuera: reviews y comentarios del PR, crear o mover issues, GitHub Enterprise, Jira, merge desde merlin.
- **Verificación:**
  - Tests de contrato de `CodeHost` y `CiProvider` con respuestas reales grabadas (fixtures); un test `--ignored` contra un repo de prueba.
  - Un test del sandbox que corre `env` y `git config -l` desde `shell` durante una sesión con GitHub conectado y confirma que el token no aparece.
  - Presupuesto: el tiempo propio del harness en `pr.open` (sin red) < 5 ms, y la consulta de checks con `304` < 1 ms de CPU.
  - El criterio de salida: un issue real de Fabio cerrado por un PR abierto desde merlin.

## Decisiones de la revisión

Fabio aceptó todas las recomendaciones el 2026-12-08. Mandan sobre el resto del documento si algo choca.

1. **Token:** propio en el llavero (`merlin-github`), con la opción de importar el de `gh` una vez y con confirmación. merlin no llama a `gh` en cada operación.
2. **Issue en la v0.1:** se adelanta solo `IssueTracker::issue` (lectura). El resto de `IssueTracker` sigue en la v0.2.
3. **Hooks en el push:** `--no-verify`. Antes corren los sensores del perfil; si no hay, `git hook run pre-push` sin red ni token.
4. **CI:** el daemon espera y muestra el fallo; pasarlo al agente lo decide la persona con `PassCiFailure`. El ciclo automático llega con Bob.
5. **Aprobaciones:** solo el primer `pr.open` de cada rama; commits y pushes siguientes a la misma rama, sin preguntar.
6. **Sin worktree en la v0.1:** la sesión trabaja en la carpeta del proyecto y se exige árbol limpio antes de crear la rama, hasta que existan las tareas (épica #34).
7. **Borrador:** el PR se abre normal; el perfil puede pedir draft.
