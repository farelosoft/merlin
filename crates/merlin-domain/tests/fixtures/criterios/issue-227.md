Visto en la corrida de #169. **Bug:** dos veces el agente cerró diciendo que todo estaba hecho: «pasaron todos los tests» con `check.sh` fallando (12 tests), y «el commit y el cambio ya estaban listos» tras un `pr.open` rechazado por el hook. El aviso de #211 no saltó: había otro `cargo test` que sí terminó bien, y `pr.open` fallido no se mira.

## Criterios de aceptación
- [ ] Si la última corrida de una verificación (`check.sh`, tests) falló, decir que pasó queda marcado aunque una anterior haya ido bien.
- [ ] Un `pr.open` que falló y un cierre que no lo menciona queda marcado.
- [ ] Tests con los cierres reales de esta corrida.
