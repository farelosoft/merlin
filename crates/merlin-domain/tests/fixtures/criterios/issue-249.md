Parte de #242. **ADR:** [0023](https://github.com/farelosoft/merlin/blob/main/docs/adr/0023-criterios-verificados.md) §0, «Dos momentos para refinar»

**Como** Fabio, **quiero** una sesión exclusiva de refinamiento para un lote de HU, **para** dejarlas listas y que un agente las tome solo, sin esperarme a mitad de cada una.

## Decisiones del refinamiento

- Entran las HU nombradas, o con `--parent #F` las hijas sin refinar; lo que no es HU (épicas, Features, issues sin padre) se salta con aviso.
- La sesión de refinamiento no crea HU nuevas: si falta una, el agente la propone como texto y la crea la persona.

## Criterios de aceptación

- [ ] C1. `merlin refine #N #M …` (o `--parent #F`) y una acción en el Inicio abren una sesión de refinamiento en solo lectura, que no construye nada.
- [ ] C2. Recorre las HU de una en una, en el orden dado, con el ciclo de #243; cada una termina aprobada, corregida y aprobada, o saltada.
- [ ] C3. Cada HU aprobada queda refinada (#244) al aprobarse, sin esperar el final del lote.
- [ ] C4. Una HU saltada, o el lote cortado a la mitad, deja esa HU como estaba; las ya aprobadas siguen refinadas, y retomar sigue desde la primera sin refinar.
- [ ] C5. Al final, un resumen: cuáles quedaron refinadas, cuáles no y por qué.
- [ ] C6. Tests con modelo falso y tracker falso: lote de 3 (aprobada, corregida y aprobada, saltada), corte a la mitad y retoma.

<details><summary>Texto original, antes del refinamiento</summary>

Parte de #242. **ADR:** [0023](https://github.com/farelosoft/merlin/blob/main/docs/adr/0023-criterios-verificados.md) §0, «Dos momentos para refinar»

**Como** Fabio, **quiero** una sesión exclusiva de refinamiento para un lote de HU, **para** dejarlas listas y que un agente las tome solo, sin esperarme a mitad de cada una.

## Criterios de aceptación
- [ ] `merlin refine #N #M …` y una acción en el Inicio abren una sesión de refinamiento en solo lectura que recorre las HU de una en una (los pasos 1 a 6 de §0). No construye nada.
- [ ] Cada HU aprobada queda con los criterios acordados, la marca `<!-- merlin:criterios-acordados por=… fecha=… hash=… -->`, la etiqueta `refinada` y el estado *Lista* en el Project.
- [ ] Una HU que el humano no aprueba en la sesión queda como estaba (sin marca, en *Borrador*).
- [ ] Si se edita la sección de criterios de una HU refinada, el hash no coincide y cuenta como sin refinar.
- [ ] Tests con modelo falso y el tracker falso: lote de 3 HU con una aprobada, una corregida y una salteada.

</details>

<!-- merlin:criterios-acordados por=fabio fecha=2026-12-18 hash=77ef38b1cedb56f0 -->

