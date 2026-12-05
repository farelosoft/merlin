# ADR-0003: El daemon es la única fuente de verdad; las interfaces no guardan estado

- **Estado:** Aceptado (protocolo en #18; daemon en curso, #19)
- **Fecha:** 2026-12-03
- **Decide:** Fabio
- **Relacionado:** #18, #19, #20, `mvp-v0.1.md#contrato-daemon--frontends-v1`

## Contexto

El criterio de salida de M2 es cerrar la TUI a mitad de un turno y volver sin perder nada. Además vienen más interfaces (web en v0.2) y varios agentes trabajando a la vez.

## Opciones

1. **El agente vive dentro de la TUI**: es lo más simple, pero si cierras la ventana, muere el trabajo.
2. **Daemon (`merlind`) + clientes livianos por socket unix**, como tmux: el trabajo sigue aunque no haya nadie mirando.

## Decisión

Opción 2. El daemon corre los agentes y escribe en el store. Las interfaces se suscriben desde un *offset* (posición en la lista de eventos) y reciben primero el historial y después lo que llega en vivo. Tokio `current_thread` vive solo en `apps/merlind`.

## Consecuencias

- Reconectar es "pedir eventos desde el último offset que vi".
- Es la base para varios proyectos y agentes en paralelo (ADR-0012).
- Hay un proceso más que arrancar y vigilar. La CLI lo levanta si no está corriendo.
