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
   | Issues | lectura y escritura | Empezar una sesión desde un issue; dejar una HU refinada |
   | Projects | lectura y escritura | Pasar una HU refinada a *Lista* (opcional) |
   | Actions | lectura y escritura | Leer el log de un check fallido y volver a correrlo |
   | Metadata | lectura | Obligatorio en GitHub |

   Lo que escribes no se ve en la pantalla.

Antes de guardarlo, merlin le pregunta a GitHub de quién es el token y te
lo muestra (`GitHub conectado como …`). Un token que GitHub rechaza no se
guarda.

### Desde la TUI

En la TUI, `ctrl-o` abre la configuración; arriba dice con qué cuenta está
conectado GitHub. `g` abre la sección de GitHub, con los mismos dos caminos:
`Enter` importa el token de `gh` (si tiene sesión) y `p` pega uno. El token
pegado se ve como puntos, se comprueba con GitHub y se guarda en el
llavero; no pasa por el daemon ni por la base de datos. `Esc` vuelve a la
lista. Para borrar el token, `merlin github forget`.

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

### Primero, acordar los criterios (fase Definir)

Una HU se escribe rápido y suele quedar laxa. Si no está **refinada**
(etiqueta `refinada` y marca válida, ver más abajo), la sesión empieza en
**Definir** ([ADR-0023](../adr/0023-criterios-verificados.md)):

- El agente solo puede leer: lee la HU, su padre y el ADR/HLD que enlaza,
  contrasta con el código y te hace preguntas concretas con su propuesta.
  Escribir, hacer commits y publicar se niegan con «primero acordemos los
  criterios».
- Cuando tiene una propuesta, te la muestra: criterios numerados, alcance,
  decisiones y sus preguntas. Respondes:
  - **Aprobar** (`s` en la TUI, `a` en `merlin run`): queda
    `CriteriaAgreed`, se habilita construir y merlin deja la HU refinada en
    GitHub (como `merlin github refine`).
  - **Corregir** (`c`): escribes qué cambiar; le llega al agente, que ajusta
    y vuelve a proponer.
  - **Saltar** (`x` en la TUI, `s` en `merlin run`): con un motivo. Queda
    `CriteriaSkipped`, valen los criterios del issue tal como están y se
    habilita construir.
- `--yes` no aprueba los criterios ni una regla del `merlin.toml`: siempre
  los decide una persona.

Una HU ya refinada entra directo a construir: queda `CriteriaAgreed` con
quién y cuándo aprobó (de su marca).

## Refinar un lote de HU: `merlin refine`

Para dejar listo un lote de HU que un agente pueda tomar solo, sin
construir nada todavía:

```sh
merlin refine #243 #244 #249      # esas HU, en ese orden
merlin refine --parent #242       # las hijas sin refinar de la Feature #242
```

En la TUI: en el Inicio (`ctrl-s`) escribe `#243 #244` (o `hijas #242`) y
pulsa `r`.

- La sesión es de **solo lectura** de punta a punta: lee, pregunta y propone.
- Recorre las HU **de una en una**, con el mismo ciclo de la fase Definir:
  apruebas, corriges (y vuelve a proponer) o saltas con un motivo. Al
  aprobar una HU queda refinada en ese momento (criterios, marca, etiqueta y
  *Lista*), sin esperar al final; saltarla la deja como estaba.
- Entran solo HU sin refinar que cuelgan de una Feature o Spike: las épicas,
  Features, Spikes, issues sin padre, cerrados o ya refinados quedan afuera
  y el resumen dice por qué. La sesión no crea HU nuevas.
- En `merlin refine`, después de cada turno escribes tu respuesta; una línea
  vacía corta el lote. **Retomar** es pedir el mismo lote otra vez: las que
  ya quedaron refinadas se saltan y sigue la primera sin refinar.
- Al final (o al cortar), un resumen: cuáles quedaron refinadas, cuáles no y
  por qué.

## Dejar HU refinadas: `merlin github refine`

Una HU **refinada** (ADR-0023) tiene los criterios que aprobaste escritos en
el issue, una marca con quién y cuándo los aprobó, la etiqueta `refinada` y
el estado *Lista* en el Project. Un agente autónomo solo toma HU así.

Con los criterios de un lote ya acordados, `merlin github refine lote.json`
deja cada HU refinada sin que el modelo vea ni escriba el cuerpo:

```json
{
  "por": "fabio",
  "hu": {
    "244": {
      "criterios": ["IssueTracker gana update_issue…", "…"],
      "decisiones": ["El hash se calcula sobre la sección normalizada."],
      "alcance": "solo el harness; la tool es de #243"
    }
  }
}
```

- Cada criterio queda como `- [ ] C1. …` bajo `## Criterios de aceptación`;
  el texto que había queda al final en un `<details>`. Refinar otra vez no
  lo anida.
- Si editas a mano la sección de criterios, la marca deja de valer y la HU
  vuelve a contar como sin refinar; editar el resto del cuerpo no la toca.
- `--dry-run` muestra los cuerpos y no sube nada.
- Si falta un permiso o la HU no está en el Project, lo dice por HU y sale
  con error; lo que sí se pudo hacer queda hecho.

## Publicar: `pr.open`

Cuando el trabajo está en commits (`git.commit`), el agente publica con la
tool `pr.open`. El modelo da el tipo, el scope, el resumen y el cuerpo del
PR según la plantilla; lo demás lo hace merlin, en este orden, y se detiene
en el primer problema:

1. **No empuja a la rama base** ni a `main` o `master`.
2. **Valida** la rama, los títulos de todos los commits nuevos, el título y
   el cuerpo del PR con la plantilla ([git.md](git.md)). Con
   `enforce = "block"` no publica y le dice al modelo qué corregir.
3. **Corre tu hook `pre-push`** (si hay) sin red y sin el token.
4. **Empuja** con un comando fijo: `git push --no-verify <https del repo>
   <rama>:<rama>`. Nunca forzado y sin flags del modelo. Va a la URL HTTPS
   del repo aunque tu `origin` sea SSH, así que `origin/<rama>` no se
   actualiza hasta tu próximo `git fetch`.
5. **Abre el PR** o, si la rama ya tiene uno abierto, le suma el push sin
   duplicarlo (el título y el cuerpo no cambian).

**Con la revisión de Melba (#261).** Entre el paso 2 y el 3, `pr.open`
mira si Melba revisó el cambio tal como está ahora:

- **Sin revisión:** no publica. Al terminar el turno, merlin lanza a Melba
  sola (aunque el riesgo sea bajo) y, cuando termina, le cuenta el
  resultado al agente, que sigue sin que escribas nada.
- **Melba rechazó** (un hallazgo grave o un criterio que no se cumple): no
  publica, y el agente recibe los hallazgos para corregir. El cambio
  corregido se revisa otra vez solo.
- **Melba no rechazó:** publica, con las casillas de criterios desde esa
  revisión.

Si el cambio solo tiene archivos que Melba no revisa (binarios, lockfiles,
generados), se publica sin revisión.

**Si niegas la misma tool dos veces seguidas en un turno**, el turno se
corta con el motivo: el agente no la vuelve a pedir. Escríbele qué hacer en
lugar de eso.

**El token** solo llega al proceso `git push`, en su entorno
(`GIT_CONFIG_*` con `http.extraHeader`): no queda en `.git/config`, no
aparece en `ps` y ni los hooks ni `shell` lo ven.

**Permisos:** el primer `pr.open` de la sesión pide tu aprobación (publica
trabajo hacia otras personas). Los siguientes (más commits al mismo PR) no
vuelven a preguntar. Una regla en `merlin.toml` puede exigir aprobar
siempre.

En la sesión quedan los eventos `Pushed` y `PullRequestOpened`.

**Límite conocido:** el sandbox todavía no filtra la red por host, así que
el `git push` corre con red completa, siempre hacia la URL fija de GitHub.

## Esperar el CI

Después de cada push, el daemon mira los checks del commit **sin el
modelo**: no gasta tokens ni tiene un turno abierto. Pregunta a los 15 s,
luego a los 30 s y después cada 60 s, hasta que todos terminen o pasen
45 min. Usa `ETag`, así que una respuesta sin cambios (`304`) no gasta la
cuota de la API. Si tras 8 consultas la rama no tiene ningún check, deja de
mirar: el repo no tiene CI para ella. Un push nuevo reemplaza la espera del
anterior.

Cada cambio queda en la sesión como `ChecksUpdated` y en la TUI como una
nota:

```
Checks de abcdef0: 3 ok · 1 fallaron (clippy) · 0 en curso. ctrl-g le pasa el log de clippy al agente
```

**Si algo falla, decides tú.** `ctrl-g` le pasa al agente los últimos 6 KB
del log del primer check fallido, redactados (sin secretos), como un
mensaje nuevo. El agente lo arregla, hace commit y vuelve a publicar con
`pr.open`; la espera arranca otra vez con el sha nuevo.

El agente también tiene dos tools:

- `ci.status` (lectura): el estado de los checks del último push, sin
  esperar; con `check_id`, también la cola del log de ese check, redactada.
- `ci.rerun` (escritura, pide aprobación): vuelve a correr un check de
  Actions, para un fallo que parece intermitente.
