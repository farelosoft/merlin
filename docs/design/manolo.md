# Manolo — mascota de merlin

**Decisión:** armadillo de nueve bandas, estilo ilustración realista (basado en el boceto de Fabio: proporciones reales, escudos en rombo/ladrillo, 9 bandas con escamas festoneadas, cola larga y gruesa anillada, garras largas). Sin rasgos caricaturescos.

**Técnica:** animación cuadro por cuadro sobre hoja de sprites (patrón tipo "Neko"), sin CSS ni Lottie/Rive.
- Hoja: 21 celdas 655×375 (5 columnas), `box.json` con `cx`/`foot` por celda (anclaje de patas), `scenes.json` con escenas `[celda, ms]` + overlays.
- Motor: crate `manolo-core` (Rust, puro, `forbid(unsafe)`), 11 tests. `dt` ≤ 100 ms, fundido 90 ms en bucles, respiración calculada, overlays dibujados por el renderizador (zzz, tierra, hormigas, destellos, corazones, ?, !).
- Escenas: duerme, despierta, enrolla, reposo, atento, escarba, come, celebra, caricia, bloqueo.
- Señales del harness → escenas: ToolsStarted→escarba, BugCaught→come, ApprovalRequested→atento, Success→celebra, HardBlock→enrolla→bloqueo, 20 s sin actividad→duerme, clic despierta, mantener 0,5 s→caricia.
- Render: web con `<canvas>` (core a WASM en merlin; el visor v0 replica la lógica en JS con los mismos JSON), terminal con protocolo gráfico Kitty subiendo la hoja una vez y colocando el rectángulo de cada celda.
- El arte es reemplazable (ilustrador o renders 3D) respetando el contrato de celdas.

Visor v0: https://claude.ai/artifact/Ax8jjDMhH86WwcMSZDkc8U


## Actualización 2026-12-03: Manolo mago
Armadillo viejo y sabio con disfraz de mago (decidido por Fabio): ojos sonrientes en media luna como cara por defecto, cejas largas y barba blancas, bigotes largos y sombrero de mago errante con parche. Se descartaron el bastón (no tenía función y obligaba a redibujar las patas) y las gafas. La piedra de la banda del sombrero muestra el estado del harness por color y el contexto usado por nivel de llenado; la dibuja el motor (`Engine::gem`). Detalle en `crates/manolo-core/README.md`.
