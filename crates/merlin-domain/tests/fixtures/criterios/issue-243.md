Parte de #242. **ADR:** [0023](https://github.com/farelosoft/merlin/blob/main/docs/adr/0023-criterios-verificados.md) (Aceptado) · **HLD:** [revisión con Melba](https://github.com/farelosoft/merlin/blob/main/docs/hld.md#5-revisión-con-melba-m3-adr-0018) §0

**Como** Fabio, **quiero** que al tomar una HU el agente primero la revise conmigo (qué pide, contexto, alcance, contraste con el código) y me proponga criterios medibles, **para** construir sobre requerimientos acordados y no sobre lo que escribí de forma laxa.

## Decisiones del refinamiento

- El agente propone con una tool `criteria.propose {criteria, scope, questions}`; el harness lo muestra como la ventana de permisos: aprobar, corregir (texto que vuelve al agente) o saltar con motivo. En `merlin run`, la misma pregunta por la terminal; `--yes` no la aprueba sola.
- En Definir solo las tools de clase `read`: ni `shell`, ni `git.commit`, ni `pr.open`.

## Criterios de aceptación

- [ ] C1. Una sesión que empieza desde un issue sin refinar arranca en Definir: las tools que no son de clase `read` se niegan con «primero acordemos los criterios (fase Definir)» y el modelo recibe el error.
- [ ] C2. El primer mensaje pide leer la HU, su padre y el ADR/HLD que enlaza, contrastar con el código, hacer preguntas concretas con propuesta y llamar a `criteria.propose`.
- [ ] C3. Desde la TUI y desde `merlin run`: aprobar guarda `CriteriaAgreed {criteria, scope, approved_by, at}` y habilita las tools; corregir le manda el texto al agente y sigue en Definir; saltar con motivo guarda `CriteriaSkipped {reason}` y valen los criterios del issue.
- [ ] C4. Una HU ya refinada (marca válida y etiqueta `refinada`) no pasa por Definir: se registra `CriteriaAgreed` con el autor y la fecha de la marca.
- [ ] C5. Al aprobar, la HU queda refinada como en la sesión por lote (marca, etiqueta, *Lista*; lo hace #244).
- [ ] C6. Tests con modelo falso: escritura negada antes y permitida después, corregir y volver a proponer, saltar, y HU ya refinada que entra directo.

<details><summary>Texto original, antes del refinamiento</summary>

Parte de #242. **ADR:** [0023](https://github.com/farelosoft/merlin/blob/main/docs/adr/0023-criterios-verificados.md) (Aceptado) · **HLD:** [revisión con Melba](https://github.com/farelosoft/merlin/blob/main/docs/hld.md#5-revisión-con-melba-m3-adr-0018) §0

**Como** Fabio, **quiero** que al tomar una HU el agente primero la revise conmigo (qué pide, contexto, alcance, contraste con el código) y me proponga criterios medibles, **para** construir sobre requerimientos acordados y no sobre lo que escribí de forma laxa.

## Criterios de aceptación
- [ ] Una sesión desde un issue (`merlin run --issue N`, `#N n`) arranca en Definir: solo tools de lectura; `fs.write`, `fs.edit` y `shell` se niegan con «primero acordemos los criterios».
- [ ] El primer mensaje pide leer la HU, su padre y el código, hacer preguntas concretas con propuesta y proponer criterios observables y el alcance.
- [ ] El humano aprueba (o corrige) desde la TUI y `merlin run`; queda `CriteriaAgreed { criteria, scope, approved_by }` y la sesión pasa a construir.
- [ ] Escape: el humano salta la etapa con motivo; queda registrado y valen los criterios del issue.
- [ ] Una HU ya refinada (marca válida y etiqueta `refinada`) no pasa por Definir: se registra `CriteriaAgreed` con los criterios, el autor y la fecha de la marca, y se construye de inmediato.
- [ ] Al aprobar, la HU queda refinada igual que en la sesión por lote (marca, etiqueta, estado *Lista*).
- [ ] Tests con modelo falso: escritura negada antes de `CriteriaAgreed`, permitida después, y el escape.

</details>

<!-- merlin:criterios-acordados por=fabio fecha=2026-12-18 hash=befa05b661bbe26a -->

