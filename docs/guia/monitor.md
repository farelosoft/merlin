# Consumo y costo (`merlin usage`, `merlin prices`)

merlin anota cada llamada al modelo (tokens de entrada, de salida y de caché,
cuánto tardó y cuánto tardó el primer trozo) y calcula su costo con una tabla
de precios que se edita desde merlin ([ADR-0019](../adr/0019-monitor-v0.md)).

## Cuánto gasté

```sh
merlin usage                 # los últimos 7 días, por día
merlin usage --today         # hoy
merlin usage --month --by model
merlin usage --since 2026-12-01 --by project
merlin usage --session <id>  # cada llamada de una sesión, con su latencia
merlin usage --json          # para scripts
```

Se agrupa por `day` (día de tu reloj), `session`, `project`, `model` o `role`
(`agent`, `melba` y `melba (auto)` para las revisiones que lanzó merlin solo).
Funciona aunque el daemon no esté corriendo.

**Sin precio no es gratis.** Si un modelo no tiene precio, o el proveedor no
informó los tokens de una llamada, su costo no se suma y la columna lo dice:
`US$ 1,23 + 4 sin precio`.

## Los precios

```sh
merlin prices                # los vigentes y los modelos usados sin precio
merlin prices set gemini gemini-4-hydrogen --input 1,5 --output 7,5 --cache-read 0,075
merlin prices free groq openai/gpt-oss-120b   # plan gratis: precio 0
merlin prices set gemini m --input 2 --output 10 --from 2027-01-01
merlin prices set gemini m --input 3 --output 12 --above 200000   # tramo: entradas grandes
```

Los montos van en **US$ por millón de tokens**. `set` agrega una versión desde
`--from` (por defecto, ahora): lo anterior se sigue costeando con su precio
viejo. El **primer** precio de un modelo vale también para lo ya usado, así no
queda consumo «sin precio». `free` (o escribir «gratis» en el panel) pone todo
en 0, para planes gratis como los de Groq o Cerebras. merlin trae como base el precio de Gemini 4 Hydrogen (tarifa pagada
estándar, de la página de precios de Google, 2026-12-08). Si usas la capa
gratuita, el costo real es 0: el número sirve para comparar.

En la TUI, los precios están al final del panel de configuración (`ctrl-o`):
una fila por modelo con `entrada salida [caché leída] [caché escrita]`, y los
modelos usados sin precio aparecen vacíos y marcados. Guardar agrega una
versión desde ahora, igual que `merlin prices set`. También sirve
`merlin config set "price:gemini/modelo" "1,5 7,5"`.

## En la TUI

- La línea de estado muestra **lo gastado en la sesión** (`US$ 0,0123`),
  siempre. Lo calcula el daemon con cada respuesta del modelo.
- La tarjeta de Melba dice cuánto costó la revisión.
- **Avisos de gasto:** cuando una sesión pasa `monitor.aviso_sesion_usd`
  (por defecto US$ 2) o el día pasa `monitor.aviso_dia_usd` (US$ 10), aparece
  un aviso en la conversación, una sola vez. No pausa nada. Se cambian en
  `ctrl-o` o con `merlin config set`; vacío apaga el aviso.

## Lo que no cuenta

Los reintentos y los pasos cancelados a mitad de la respuesta no tienen tokens
informados: no se cuentan. El proveedor puede cobrar una respuesta parcial,
así que el gasto real puede ser un poco mayor.
