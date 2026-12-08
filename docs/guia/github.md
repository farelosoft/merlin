# GitHub

merlin lleva un issue hasta un PR con checks (ADR-0021). Para eso necesita
tu cuenta de GitHub una sola vez. El token queda en el llavero del sistema
(servicio `merlin-github`): no va a la base de datos ni a los logs, y el
modelo nunca lo ve.

```sh
merlin github connect      # conecta tu cuenta (te pregunta cómo)
merlin github status       # con qué cuenta estás y qué repo ve en este directorio
merlin github forget       # borra el token del llavero
```

## Conectar

`merlin github connect` ofrece dos caminos:

1. **Importar el token de `gh`**, si ya usas la CLI de GitHub y tiene sesión.
   Se copia una vez; merlin no vuelve a llamar a `gh`.
2. **Pegar un *fine-grained token*** creado en
   <https://github.com/settings/personal-access-tokens>, con acceso a tus
   repos y estos permisos:

   | Permiso | Acceso | Para qué |
   | --- | --- | --- |
   | Contents | lectura y escritura | Push de la rama |
   | Pull requests | lectura y escritura | Abrir y buscar el PR |
   | Issues | lectura | Empezar una sesión desde un issue |
   | Actions | lectura y escritura | Leer el log de un check fallido y volver a correrlo |
   | Metadata | lectura | Obligatorio en GitHub |

   Lo que escribes no se ve en la pantalla.

Antes de guardarlo, merlin le pregunta a GitHub de quién es el token y te
lo muestra (`GitHub conectado como …`). Un token que GitHub rechaza no se
guarda.

Para scripts: `merlin github connect --from-gh` (sin preguntar) o
`… --stdin` (lee el token de la entrada estándar).

## Variable de entorno

`GITHUB_TOKEN` manda sobre el llavero. Sirve para el CI y para pruebas; en
tu máquina conviene el llavero.

## En Linux

El llavero es `secret-tool` (paquete `libsecret-tools`). Si no está
instalado, usa `GITHUB_TOKEN`.

## Qué repo usa

El de `origin` en el directorio del proyecto, si es de `github.com` (HTTPS o
SSH). `merlin github status` te lo muestra. GitHub Enterprise llega después.

## Lo que viene

Empezar una sesión desde un issue, el commit, el PR y la espera del CI
llegan con las HU #165 a #168.

## Empezar desde un issue

```sh
merlin run --issue 165                 # sin TUI
merlin run --issue 165 --type fix      # si quieres otro tipo de rama
```

En la TUI: abre el Inicio (`ctrl-s`), escribe `#165` en la caja y pulsa `n`.

Antes de que el modelo vea nada, merlin:

1. **Exige la carpeta limpia.** Si hay cambios sin commit, dice qué archivos
   son y no crea la rama: haz commit o `git stash` y vuelve a intentarlo.
2. **Lee el issue** del repo de `origin`.
3. **Crea la rama** con la plantilla del proyecto
   ([git.md](git.md)), desde la rama por defecto del remoto (`main`, por
   ejemplo). Si la rama ya existe, cambia a ella y sigue ahí: así se retoma
   un issue. Los hooks del repo no corren al crearla.
4. **Le pasa el issue** como primer mensaje: título, enlace, cuerpo y en qué
   rama está.

El `{type}` de la rama sale de las etiquetas del issue (`bug` → `fix`,
`documentation` → `docs`…) o del principio del título (`Bug:`, `docs(…)`,
`Spike:` → `docs`); si nada lo dice, `feat`. Con `--type` lo eliges tú.

En la sesión quedan dos eventos: `IssueLoaded` (qué issue) y `BranchCreated`
(qué rama y desde dónde).
