Parte de #242. **ADR:** [0023](https://github.com/farelosoft/merlin/blob/main/docs/adr/0023-criterios-verificados.md) (Aceptado) · **HLD:** [revisión con Melba](https://github.com/farelosoft/merlin/blob/main/docs/hld.md#5-revisión-con-melba-m3-adr-0018) §0.6

**Como** Fabio, **quiero** que los criterios acordados queden escritos en el issue, **para** que el issue, la revisión y el PR hablen de lo mismo.

## Decisiones del refinamiento

- El hash de la marca se calcula sobre la sección de criterios normalizada (espacios recortados, finales de línea `\n`): un reformateo no la invalida.
- Mueve el estado del Project de *Borrador* a *Lista*; si falla, solo avisa: el issue ya quedó refinado.

## Criterios de aceptación

- [ ] C1. `IssueTracker` gana `update_issue {body, add_labels}` (clase `write`, con permiso): adaptador de GitHub (PATCH del issue) y fake, con su contrato en `merlin-ports`.
- [ ] C2. Con `CriteriaAgreed`, el cuerpo queda con la sección de criterios reemplazada por los acordados, el original al final en `<details>`, la marca `<!-- merlin:criterios-acordados por=… fecha=… hash=… -->` y la etiqueta `refinada`.
- [ ] C3. `criteria::agreed(body)` dice si la marca es válida: editar la sección de criterios la invalida; editar otra parte del cuerpo, no.
- [ ] C4. El estado del Project pasa de *Borrador* a *Lista*.
- [ ] C5. Sin permiso (token sin `issues: write`), con el issue fuera del Project o sin red, los criterios valen igual desde el evento y el aviso dice qué quedó sin hacer.
- [ ] C6. Test con un PATCH real grabado, más los casos de falla con el fake.
- [ ] C7. El modelo no manda ni recibe el cuerpo completo del issue: `criteria.propose` lleva solo criterios, alcance y decisiones; el harness arma el cuerpo y la tool responde solo «issue #N refinado» con lo que quedó sin hacer.

<details><summary>Texto original, antes del refinamiento</summary>

Parte de #242. **ADR:** [0023](https://github.com/farelosoft/merlin/blob/main/docs/adr/0023-criterios-verificados.md) (Aceptado) · **HLD:** [revisión con Melba](https://github.com/farelosoft/merlin/blob/main/docs/hld.md#5-revisión-con-melba-m3-adr-0018) §0.6

**Como** Fabio, **quiero** que los criterios acordados queden escritos en el issue, **para** que el issue, la revisión y el PR hablen de lo mismo.

## Criterios de aceptación
- [ ] `IssueTracker` gana actualizar el cuerpo (clase `write`, pide permiso); adaptador de GitHub y fake, con el contrato de `merlin-ports`.
- [ ] Con `CriteriaAgreed`, la sección de criterios del cuerpo se reemplaza por los acordados y el texto original queda al final en un `<details>`.
- [ ] Sin permiso (token sin `issues: write`) los criterios valen igual desde el evento y el aviso dice que el issue quedó sin actualizar.
- [ ] Test con una respuesta real de la API grabada (PATCH del issue).

</details>

<!-- merlin:criterios-acordados por=fabio fecha=2026-12-18 hash=8d5d0e83818273f8 -->

