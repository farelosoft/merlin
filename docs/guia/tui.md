# La TUI (`merlin`)

`merlin` sin argumentos abre la interfaz de terminal: ves lo que hace el agente
mientras lo hace y le escribes desde ahí.

```sh
cd ~/mi-repo
merlin                      # sesión nueva en este directorio
merlin --model <id>         # sesión nueva con otro modelo
merlin --session <id>       # abre una sesión que ya existe (ver `merlin sessions`)
```

Si el daemon no está corriendo, `merlin` lo levanta (ver [daemon.md](daemon.md)).

## Qué se ve

```text
merlin · 01M93Y6Q… · gemini-4-hydrogen ● en curso
› arregla el test de pagos
▸ pensamiento · 3 líneas (ctrl-t para ver)
Voy a leer el test primero.
▸ fs.read tests/pagos.rs  [read · permitido]
  ✓ use crate::pagos; … (2048 B)
▸ shell $ cargo test pagos  [write · aprobado]
  ✗ error[E0425]: cannot find value `monto`
    … 12 líneas más (4096 B)
— terminado · tokens: 9120 entrada, 8000 desde caché, 310 salida
┌────────────────────────────────────────────────────────┐
│ escribe aquí                                           │
└ Enter envía · ctrl-t pensamiento · PgUp/PgDn · ctrl-c sale
```

- **Tu mensaje** empieza con `›`.
- **El texto del modelo** aparece a medida que llega.
- **El pensamiento** del modelo va atenuado y plegado en una línea. `ctrl-t`
  lo despliega o lo vuelve a plegar.
- **Cada tool** muestra su nombre, a qué archivos o comando apunta y qué dijo
  la política: `permitido`, `espera aprobación`, `aprobado`, `negado` o
  `bloqueado por la política`. Al terminar se ven las primeras líneas del
  resultado: `✓` si salió bien, `✗` en rojo si fue un error.
- **El cierre del turno** dice cómo terminó y cuántos tokens usó.
- **Arriba**, `● en curso` mientras el agente trabaja y `○ esperando mensaje`
  cuando te toca. Si el daemon responde con un error, aparece ahí en rojo.

## Teclas

| Tecla | Hace |
| --- | --- |
| `Enter` | Envía el mensaje. Si el agente está trabajando, queda en cola y corre al terminar el turno. |
| `ctrl-t` | Despliega o pliega el pensamiento. |
| `PgUp` / `PgDn`, `↑` / `↓` | Sube o baja por la conversación. |
| `End` | Vuelve al final y sigue lo que va llegando. |
| `ctrl-c` | Sale de la TUI. El agente **no** se detiene: sigue en el daemon. |

Pegar texto con saltos de línea no lo envía: los saltos se vuelven espacios y
decides tú cuándo pulsar `Enter`.

## Cerrar y volver

La TUI no guarda nada propio: todo lo que ves viene del daemon. Por eso puedes
cerrarla cuando quieras y volver con `merlin --session <id>`; la pantalla se
rehace igual que antes. Abrir la misma sesión en dos terminales muestra lo
mismo en las dos.

Lo que el modelo estaba escribiendo cuando volviste aparece completo al
terminar ese paso (el texto a medias no se guarda).

## Límites de esta versión

- Las aprobaciones y cancelar el turno desde la TUI llegan con
  [#67](https://github.com/farelosoft/merlin/issues/67); mientras tanto, una
  tool que espera aprobación se ve como `espera aprobación`.
- Una sesión de antes de reiniciar el daemon se puede **ver**, pero no
  continuar: al enviar, la TUI muestra «sesión sin agente vivo en este daemon».
