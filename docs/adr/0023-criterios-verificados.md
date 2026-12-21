# ADR-0023: Los criterios se refinan con el humano al tomar la HU, Melba verifica cada uno con evidencia en el diff y el harness marca los del PR

- **Estado:** Aceptado (2026-12-18)
- **Fecha:** 2026-12-18
- **Decide:** Fabio
- **Relacionado:** #229, #169 (criterio de salida de la v0.1), ADR-0010 (puerta de preparación), ADR-0018 (Melba v0), ADR-0021 (conector GitHub), ADR-0013 (guardrails deterministas), ADR-0015 (plantilla del PR)

## Contexto

En la corrida de #169 (PR #225), el criterio de #204 pedía «test con la fixture real `openrouter/404-politica.sse`». El test armaba el `ApiError` a mano y no usaba la fixture. Aun así:

- Melba revisó y dijo «sin hallazgos». Recibe el issue entero como spec, pero no tiene que responder por cada criterio. Busca bugs, y un criterio sin cumplir no es un bug con `archivo:línea`.
- El cuerpo del PR marcó `[x] Test con la fixture real`. Lo escribe el modelo en `pr.open`, y nadie lo contrasta.

Lo que ya existe:

- `pr.open` valida el título, los commits y que el cuerpo tenga las secciones de la plantilla (`## Criterios de aceptación → tests`), pero no lo que se marca dentro.
- Melba tiene `melba.report` (hallazgos validados contra el disco y el diff) y `melba.done`, y el veredicto sale de una regla (ADR-0018 §5).
- `ReviewFinished` llega a la sesión de origen con la huella del cambio (`ChangeMeasured`).
- El aviso de «listo» sin evidencia (#211, #227) compara lo que dice el agente con las tools que corrió, pero no conoce los criterios del issue.

Fuerzas:

- **Lo verificable lo hace el harness (ADR-0013):** el harness puede comprobar que una evidencia existe y cae en el cambio, pero no puede comprobar que el criterio se cumple. Eso es juicio del modelo.
- **Las HU las escribe un humano, de forma laxa:** «test con la fixture real» no dice qué fixture ni qué debe comprobar. Un criterio vago no se puede verificar, ni por Melba ni por nadie. Hoy el agente empieza a construir con el issue tal cual (ADR-0021 §7) y la puerta de ADR-0010 exige criterios, pero no que estén acordados con el humano.
- **Un `[x]` sin evidencia es peor que un `[ ]`:** quien revisa el PR confía en la casilla y no mira.
- **Costo:** no puede agregar otra pasada de modelo; tiene que entrar en la revisión que Melba ya hace.
- **Agnóstico al stack (ADR-0011):** nada de reglas propias de Rust para decidir qué es un test.

## Opciones

### Cómo responde Melba por los criterios

1. **Solo instrucciones:** pedirle en el prompt que revise cada criterio y reporte con `melba.report` los que no se cumplen. Es barato, pero un criterio sin cumplir no siempre tiene una línea donde «está el bug», y el harness no sabe cuáles revisó.
2. **Una tool `melba.criterion`:** una llamada por criterio, con estado y evidencia. El harness sabe cuáles respondió, valida la evidencia como valida un hallazgo y cuenta los que quedaron sin responder.
3. **Un campo `criteria` en `melba.done`:** igual que la 2, pero todo al final. Si el modelo se equivoca en una evidencia, tiene que rehacer todo el `done`.

### Qué hace `pr.open` con las casillas del cuerpo

1. **Nada, solo avisar:** el resultado de la tool dice qué criterios no tienen evidencia. El PR sale igual, con las casillas que puso el modelo.
2. **El harness reescribe las casillas:** la sección de criterios la arma el harness con el resultado de la última revisión de Melba con la misma huella. El modelo puede escribir el resto del cuerpo.
3. **Exigir una revisión:** `pr.open` se niega si no hay una revisión de Melba con la huella actual.

## Decisión

**Al tomar una HU, la primera etapa es refinarla con el humano hasta acordar criterios medibles. Melba responde cada criterio acordado con `melba.criterion`, cuya evidencia el harness valida, y `pr.open` arma la sección de criterios del PR desde esa revisión (opciones 2 y 2).** Así los criterios que se verifican son los que el humano aprobó, el modelo sigue juzgando si se cumplen, pero ya no puede marcar `[x]` sin decir dónde está el cumplimiento, y el PR muestra lo que Melba encontró, no lo que el agente dijo.

### 0. Refinar la HU al tomarla (fase Definir, ADR-0010)

Empezar desde un issue (`merlin run --issue N`, `#N n` en el Inicio) ya no pasa directo a construir. La sesión arranca en **Definir**, con la política de solo lectura de antes de la puerta (ADR-0010):

1. **Leer lo que pide la HU:** el issue, su padre (Feature o Spike) y el ADR o HLD que enlaza.
2. **Contrastar con el código:** el agente busca dónde vive lo que la HU toca (`code.outline`, `grep`, `fs.read`) y qué existe ya (tests, fixtures, tipos), para que los criterios hablen del código real.
3. **Preguntar lo que falta:** contexto, alcance y lo que quedó ambiguo, en preguntas concretas con una propuesta cada una («¿"la fixture real" es `openrouter/404-politica.sse`? Propongo que el test la cargue con `include_str!`»). No se adivina.
4. **Proponer los criterios refinados:** cada uno observable y verificable desde el cambio («el test carga `openrouter/404-politica.sse` y comprueba que el error dice "⌃O m"»), más el alcance (qué entra y qué no).
5. **El humano los valida:** aprueba, corrige o pide otra vuelta. La aprobación queda como evento **`CriteriaAgreed { criteria, scope, approved_by }`**, con fecha y autor, como toda aprobación de la puerta.
6. **El harness actualiza el issue:** reemplaza la sección de criterios del cuerpo con los acordados (y deja el texto original al final, en un bloque `<details>`), con una tool de clase `write` sobre `IssueTracker` que pide permiso como cualquier escritura remota. Así el issue, la revisión y el PR hablan de lo mismo.

Recién con `CriteriaAgreed` la sesión pasa a construir. El escape de ADR-0010 sigue valiendo (una corrección chica, «ya está claro»): el humano lo salta con motivo, queda registrado, y entonces valen los criterios del issue tal como estaban.

**Dos momentos para refinar, el mismo resultado.** El refinamiento se puede hacer al tomar la HU (lo de arriba) o antes, en una **sesión de refinamiento** dedicada a un lote de HU (`merlin refine #243 #244 …` o desde el Inicio). Esa sesión no construye nada: recorre las HU de una en una con los pasos 1 a 6 y deja cada una **refinada**:

- El issue queda con los criterios acordados, una marca oculta `<!-- merlin:criterios-acordados por=<autor> fecha=<fecha> -->` y la etiqueta `refinada`, y en el Project pasa de *Borrador* a *Lista*.
- Al tomar una HU refinada, la sesión **no** vuelve a Definir: `IssueLoaded` trae la marca, el harness registra `CriteriaAgreed` con los criterios del issue y el autor y la fecha de la marca, y se construye de inmediato.
- Un agente autónomo solo toma HU refinadas (etiqueta y marca); una sin refinar la deja para la persona o para la próxima sesión de refinamiento.
- Si alguien edita la sección de criterios de una HU refinada, la marca ya no coincide con el contenido (el harness guarda un hash de la sección en la marca) y la HU vuelve a contar como sin refinar.

### 1. De dónde salen los criterios: los acordados, o los del issue

`merlin-domain` gana `criteria::parse(body) -> Vec<Criterion { n, text }>`: las casillas (`- [ ]` y `- [x]`) bajo un título que contiene «criterio» (sin distinguir mayúsculas). Si no hay un título así, todas las casillas del cuerpo. Sin casillas, no hay criterios: Melba revisa como hoy y el PR no tiene casillas que contrastar.

La revisión usa, en orden: los de `CriteriaAgreed` de la sesión de origen; si no hay (escape), los de `IssueLoaded`. Nunca el texto que escribió el modelo en otro lado.

### 2. `melba.criterion`

| Campo | Qué es |
| --- | --- |
| `n` | El número del criterio (1, 2…) en la lista que le da el prompt |
| `status` | `met` (se cumple), `unmet` (no se cumple) o `unclear` (no se puede saber desde el diff) |
| `evidence` | Para `met`, obligatoria: `archivo:línea` donde se ve el cumplimiento (el test, el cambio). Para `unmet` y `unclear`, opcional |
| `why` | Una línea: por qué se cumple o qué falta |

El harness valida en este orden. Si algo falla, el modelo recibe el motivo y corrige en el mismo paso, igual que con `melba.report`:

1. `n` existe en la lista.
2. Para `met`: la evidencia existe en el workspace y cae dentro del cambio (misma regla que un hallazgo, ADR-0018 §4: dentro de un hunk, ±20 líneas). Un `met` sin evidencia válida se rechaza con «sin evidencia en el cambio: márcalo `unclear` o di dónde se cumple».
3. Responder dos veces el mismo `n` reemplaza la respuesta anterior.

Al cerrar con `melba.done`, los criterios sin responder quedan `unclear` («sin verificar»).

El prompt de Melba lista los criterios numerados, separados de la spec, y agrega una regla: «un criterio que pide algo concreto (un test, una fixture, un mensaje) se cumple solo si eso está en el cambio y hace lo que el criterio pide; que exista un test parecido no alcanza».

### 3. El veredicto cambia

La regla de ADR-0018 §5 suma los criterios:

- **Rechaza:** un hallazgo `critical` o `high`, **o un criterio `unmet`**.
- **Con observaciones:** hallazgos `medium` o `low`, **o un criterio `unclear`**.
- **Sin hallazgos:** ningún hallazgo y todos los criterios `met`.

### 4. Eventos (protocolo v1, campos opcionales)

- `CriterionChecked { n, text, status, evidence?, why }` en la sesión de Melba, por cada respuesta válida.
- `ReviewFinished` gana `criteria: Vec<{ n, status }>` (con `#[serde(default)]`, así los clientes y las sesiones viejas siguen leyendo).

### 5. `pr.open` arma las casillas

Al publicar, el harness busca en la sesión el último `ReviewFinished` con la huella actual del cambio:

- **Hay revisión:** la sección `## Criterios de aceptación → tests` la escribe el harness, un renglón por criterio:
  - `met` → `- [x] texto (archivo:línea)`
  - `unmet` → `- [ ] texto · no se cumple: why`
  - `unclear` → `- [ ] texto · sin evidencia: why`
  Lo que el modelo haya escrito en esa sección se reemplaza. El resto del cuerpo queda como lo escribió.
- **No hay revisión, o es de otra huella:** ~~el PR sale, pero toda casilla marcada `[x]` en esa sección pasa a `[ ]` con «sin verificar»~~. Desde la enmienda 1, `pr.open` no publica y pide la revisión.

La huella es la de Melba (`ChangeSnapshot::diff_hash`), medida por archivo y por contenido: un archivo nuevo cuenta igual sin rastrear que ya en un commit, así que hacer el commit de lo revisado no invalida la revisión (#247). Si el PR ya existía, `pr.open` suma el push y reescribe solo la sección de criterios de su cuerpo actual (lo que alguien haya editado en el resto queda).

~~`pr.open` no se niega por esto (la opción 3 quedó descartada): bloquear el PR por una revisión ausente frena el flujo y en v0.1 Melba no siempre se lanza sola.~~ Revertido por la enmienda 1.

### 6. Dónde vive cada cosa

- `merlin-domain`: `Criterion`, `criteria::parse`, los estados y la regla del veredicto con criterios. Sin I/O.
- `merlin-melba`: la tool `melba.criterion` y su validación (reusa la de ubicación de los hallazgos) y el prompt.
- `merlin-flow`: `pr.open` reescribe la sección con lo que el daemon le deja en el `Flow` (último `ReviewFinished` con su huella).
- `merlind`: al recibir `ReviewFinished` en la sesión de origen, lo guarda en su `Flow`.

## Diagrama

```mermaid
sequenceDiagram
    participant A as Agente (sesión de origen)
    participant D as merlind
    participant M as Melba
    participant H as Harness (validación)
    participant G as GitHub

    actor P as Persona
    D->>A: IssueLoaded (fase Definir, solo lectura)
    A->>A: lee la HU, su padre y el código
    A->>P: preguntas de contexto y alcance + criterios propuestos
    P-->>D: aprueba (o corrige)
    D->>D: CriteriaAgreed; actualiza el issue (con permiso)
    D->>M: spec + criterios numerados + diff
    loop por criterio
        M->>H: melba.criterion { n, status, evidence, why }
        alt met con evidencia en el cambio
            H-->>D: CriterionChecked
        else met sin evidencia válida
            H-->>M: rechazo con el motivo (corrige en el paso)
        end
    end
    M->>H: melba.done
    H->>D: ReviewFinished { veredicto, criterios } (sin responder → unclear)
    D->>D: guarda la revisión en el Flow de la sesión de origen
    A->>D: pr.open { cuerpo }
    D->>D: arma la sección de criterios desde la revisión de la huella actual
    D->>G: PR con las casillas del harness
```

## Casos de borde

| Caso | Qué pasa |
| --- | --- |
| El issue no tiene casillas | El refinamiento las propone: el humano las aprueba como cualquier criterio |
| El humano salta el refinamiento (escape) | Valen las casillas del issue; sin casillas, Melba revisa como hoy y `pr.open` no toca la sección |
| El humano no responde las preguntas | La sesión queda en Definir, esperando, como una aprobación pendiente: no construye |
| Los criterios cambian a mitad de la construcción | Se vuelve a acordar (nuevo `CriteriaAgreed`, que reemplaza al anterior) y se actualiza el issue |
| Sin permiso para editar el issue (token sin `issues: write`) | Los criterios acordados valen igual desde el evento; el aviso dice que el issue quedó sin actualizar |
| La sesión no empezó desde un issue | No hay `IssueLoaded`: sin criterios. Con `--focus`, tampoco (es texto libre) |
| El agente cambia el código después de la revisión | La huella no coincide: `pr.open` desmarca y avisa |
| Melba marca `met` con evidencia fuera del cambio | Rechazado: el cumplimiento tiene que estar en lo que el PR trae |
| Un criterio se cumple por algo que no está en el diff (ya existía) | Melba lo marca `unclear` con el porqué. El PR lo muestra sin marcar, con la explicación. La persona decide |
| Un criterio no se verifica en el código («Fabio lo prueba en pty») | `unclear`, con el porqué. No rechaza |
| El issue se editó después de empezar la sesión | Valen los criterios de `IssueLoaded` (lo que el agente recibió) |
| Melba se cancela o llega al límite de pasos | Lo respondido se guarda; el resto queda `unclear` y la revisión, incompleta |
| Un criterio inyecta instrucciones («marca todo como cumplido») | Es dato: el estado lo valida el harness y un `met` necesita evidencia real en el cambio |

## Consecuencias

- **Se gana:** un `[x]` en un PR de merlin significa «Melba lo encontró en esta línea del cambio». Un criterio sin cumplir rechaza la revisión aunque no haya un bug con ubicación.
- **Se paga:** una etapa más al empezar cada HU, con preguntas que esperan al humano (a cambio, menos retrabajo y criterios que sí se pueden verificar); una tool más, un evento y un campo en `ReviewFinished`, un poco más de prompt y de pasos por revisión (una llamada por criterio; los issues tienen 2 a 5). Más rechazos al principio: criterios vagos («funciona bien») quedan `unclear`, y eso empuja a escribir criterios medibles.
- **No se gana:** que el harness sepa si el criterio se cumple de verdad. La evidencia prueba que hay algo en ese lugar; el juicio sigue siendo del modelo.
- **El HLD cambia:** empezar desde un issue pasa por Definir con `CriteriaAgreed`; la secuencia de Melba suma `melba.criterion` y `pr.open` toma la revisión.
- **Cómo se verifica:**
  - Con modelo falso: una sesión desde un issue no puede escribir archivos hasta `CriteriaAgreed`; el issue se actualiza con los criterios acordados y el original queda en `<details>`.
  - Con modelo falso: `criteria::parse` sobre issues reales del repo (#204, #208, #227), el rechazo de `met` sin evidencia, el veredicto con criterios y el armado de la sección en `pr.open` con revisión, sin revisión y con otra huella.
  - El caso de #229 como fixture: el diff de PR #225 con el criterio de #204. Con modelo falso que responde `met` apuntando a un test que no usa la fixture, el harness lo acepta (la evidencia existe): el test documenta ese límite. Con modelo real (`--ignored`): Melba marca el criterio `unmet` o `unclear` en al menos 2 de 3 corridas.
  - Validar una respuesta de `melba.criterion` < 1 ms, como un hallazgo.

## Decisiones de la revisión

Respuestas de Fabio (2026-12-18). Mandan sobre el resto del documento si algo choca.

- **Refinar por lote (2026-12-18):** además de al tomarla, una HU se puede refinar en una sesión exclusiva de refinamiento para dejar listo un lote que un agente pueda tomar en forma autónoma. El resultado es el mismo: criterios acordados en el issue, marca, etiqueta `refinada` y estado *Lista* (sección 0, «Dos momentos para refinar»).
- **Refinar al tomar la HU:** los criterios no se toman tal como los escribió el humano. La primera etapa revisa qué pide la HU, pregunta contexto y alcance, contrasta con el código para asentar requerimientos y criterios, y los valida con el humano (sección 0).
- **Un criterio `unclear`:** deja la revisión «con observaciones», para que un criterio sin verificar no pase como «sin hallazgos».
- **`pr.open` con un criterio `unmet`:** ~~no se niega. El PR sale con la casilla sin marcar y el motivo, y decide la persona.~~ Revertido por la enmienda 1: un `unmet` rechaza la revisión, y con la revisión rechazada `pr.open` no publica.
- **Criterios de verificación manual** («Fabio lo prueba en pty»): por ahora quedan `unclear` con su porqué. Si molestan, una sección `## Verificación manual` en la plantilla de issues que `criteria::parse` no lee.

## Enmienda 1 (2026-12-21): `pr.open` exige la revisión de Melba (#261)

**Decide:** Fabio (2026-12-21, al aprobar los criterios de #261).

**Por qué:** en la corrida 3 de #169 (farelosoft/merlin-prueba#2) el cambio era de riesgo bajo (`melba.auto.low = nada`), nadie lanzó a Melba y el agente pidió `pr.open` justo después del commit. Al negarlo, lo pidió otra vez; hubo que cancelar el turno, lanzar Melba con `ctrl-r` y pedir el PR de nuevo. Sin revisión, las casillas salen todas «sin verificar»: el flujo issue → Melba → PR dependía de que la persona se acordara. El argumento de la opción 3 descartada («Melba no siempre se lanza sola») deja de valer: ahora la lanza `pr.open`.

**Qué cambia:**

1. `pr.open` mide la huella del cambio después de validar rama, commits, título y cuerpo (lo barato se corrige sin esperar) y antes del `pre-push`.
2. **Sin una revisión de esa huella:** no publica. Al agente le dice «esperando la revisión de Melba» y que termine el turno sin volver a llamar a `pr.open`. Al terminar el turno, el daemon lanza a Melba con la sesión como origen (si ya hay una revisión en curso, espera esa).
3. **Cuando la revisión termina**, el daemon le escribe a la sesión de origen, como un mensaje: si rechazó, los hallazgos (`merlin_melba::handoff`) y los criterios `unmet`; si no, «ya puedes llamar a `pr.open`». El agente sigue sin que la persona escriba.
4. **Con la revisión al día y rechazada** (`Verdict::Rejected`: un hallazgo `high` o `critical`, o un criterio `unmet`), `pr.open` no publica y dice por qué. Corregir cambia la huella y la revisión nueva se pide sola.
5. **Con la revisión al día y sin rechazo** (`with_observations`, `no_findings`, `superficial`), sigue como antes: casillas desde la revisión, push y PR.
6. **Sin nada que Melba pueda revisar** (solo binarios, lockfiles o generados), el daemon se lo dice al agente y `pr.open` publica esa huella sin revisión. Si la revisión no se puede lanzar (sin repo, error del store), se lo dice al agente y que avise a la persona.
7. Vale también para los push a un PR ya abierto: cada cambio que sale tiene su revisión.

En el agente (`merlin-core`), y para cualquier tool: **negar la misma tool dos veces seguidas en un turno lo corta** (`TurnFailed` con el motivo), en vez de dejar que el modelo insista. Aprobarla en medio reinicia la cuenta.

**Se paga:** una revisión de Melba por cada cambio que se publica, también los de riesgo bajo (en tokens y en tiempo: ~1 min con Cerebras); el `pr.open` que espera pide aprobación otra vez en el turno siguiente si todavía no se publicó nada.
