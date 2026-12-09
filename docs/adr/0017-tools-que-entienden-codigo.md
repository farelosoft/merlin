# ADR-0017: Las tools entienden la estructura del código (tree-sitter dentro de merlin) para gastar menos tokens y menos pasos

- **Estado:** Aceptado (2026-12-06)
- **Fecha:** 2026-12-06
- **Decide:** Fabio
- **Relacionado:** Feature #103, épica #32, ADR-0004 (permisos por puerto), ADR-0005 (agnóstico al modelo), ADR-0007 (el contexto se mide), ADR-0011 (perfil por proyecto), Feature #71 (salidas de comandos compactas)

## Contexto

Las tools de merlin (`fs.read`, `fs.write`, `fs.edit`, `grep`, `glob`, `shell`, `artifact.read`) trabajan con **texto**. Para entender una función, el agente hace dos pasos: `grep` para encontrar dónde está y `fs.read` para leer el archivo. En cada paso se vuelve a mandar todo el contexto al modelo, así que un paso de más cuesta más que la propia respuesta de la tool. Además, `fs.read` trae cientos de líneas cuando el modelo solo necesitaba una firma.

El 2026-12-06 probamos sobre este repo las tools del MCP de RustRover (el IDE de JetBrains para Rust), para ver qué hacen mejor que las nuestras:

| Tool de RustRover | Resultado en merlin | Qué enseña |
| --- | --- | --- |
| `get_symbol_info` | Devolvió la firma completa de `Agent::run_turn`, con sus genéricos y su comentario de documentación, en una sola llamada | **El mayor ahorro**: la firma y la documentación de un símbolo sin leer el archivo |
| `search_symbol` | Encuentra definiciones por nombre, pero solo devuelve coordenadas, sin el nombre ni la firma | Buscar por símbolo es mejor que `grep`, pero el resultado debe ser útil sin otra llamada |
| `lint_files` | Revisa varios archivos en una llamada, con tiempo límite por archivo y `more: true` si no terminó | Un resultado parcial dice qué falta, en vez de fallar o cortar sin avisar |
| `rename_refactoring` | Resuelve el símbolo, pero en Rust no permite ver el cambio antes de aplicarlo | Renombrar necesita tipos (un LSP), no solo la sintaxis |
| `analyze_calls` | No resuelve símbolos de Rust | Saber quién llama a quién en Rust necesita rust-analyzer |
| `apply_patch` | Aplica un parche con cambios en varios archivos | Ya lo cubren los cambios en paralelo de un mismo paso (ver abajo) |

El rust-analyzer que usa Claude Code (`LSP`) se cayó al arrancar en este repo. Eso confirma que un servidor de lenguaje es potente pero pesado y frágil: usa mucha memoria, tarda en indexar y depende de cada instalación.

Hoy, para tener estas capacidades con Claude Code hay que abrir el IDE de cada lenguaje (PyCharm para Python, WebStorm para TypeScript, RustRover para Rust), porque las tools viven en el MCP de cada IDE. Si el IDE está cerrado, el agente vuelve a `grep` y a leer archivos enteros. Fabio quiere que merlin tenga estas tools **propias, optimizadas y para varios lenguajes**, sin depender de ningún IDE.

Fuerzas:

- **Rendimiento es la bandera:** overhead por turno < 5 ms, daemon idle < 50 MB, binario < 40 MB.
- **Agnóstico al stack (ADR-0011):** lo que sirva para Rust tiene que servir para TypeScript, Python o Go.
- **Autocontenido:** merlin no puede exigir un IDE abierto ni un servidor de lenguaje instalado.
- **Lo determinista lo hace el harness:** encontrar un símbolo o detectar un error de sintaxis no necesita al modelo.

Lo que **no** es un problema: el loop ya ejecuta en paralelo todas las tools que el modelo pide en un mismo paso (`join_all` en `merlin-core/src/agent.rs`). Leer cinco archivos o editar tres ya cuesta un solo paso, así que juntar varias lecturas en una tool ahorraría poco.

## Opciones

1. **Seguir con texto y confiar en los filtros de salida (#71).** No cuesta nada, pero los filtros recortan salidas de comandos, no lecturas de código, que es donde más se gasta.
2. **Usar el MCP de un IDE (RustRover, etc.) como fuente de símbolos.** Da tipos y refactorings, pero exige el IDE abierto, ata merlin a un producto y, según lo medido, en Rust le faltan justo las piezas que necesitan tipos. Va contra «autocontenido».
3. **Un servidor LSP por lenguaje (rust-analyzer, tsserver, pyright…) administrado por el daemon.** Da tipos, referencias y renombrado precisos, pero consume cientos de MB o más por proyecto, tarda segundos o minutos en indexar y se cae (lo vimos). No cabe en el presupuesto de idle si está siempre encendido.
4. **Entender la sintaxis con tree-sitter dentro de merlin, y dejar el LSP para después y opcional.** tree-sitter es un parser incremental en C, con gramáticas para casi todos los lenguajes, que analiza un archivo en milisegundos sin servidor ni índice previo. No conoce tipos, pero sí qué es una función, un struct, un impl o un comentario de documentación, que es lo que hace falta para ahorrar lecturas.

## Decisión

Opción 4. La intención es ganar casi todo el ahorro de tokens con algo rápido y autocontenido, y medir antes de pagar el costo de un LSP.

### Tools nuevas (clase `read`)

- **`code.outline {path}`**: el esqueleto de un archivo. Por cada elemento (función, struct, enum, trait, impl, módulo, constante) da el tipo, el nombre, la firma en una línea y el rango de líneas, sin los cuerpos. Sirve para saber qué hay en un archivo de 600 líneas en unas 40.
- **`code.symbol {name, path?, kind?, body?}`**: busca la definición por nombre en el workspace (respetando `.gitignore`) y devuelve la ubicación, la firma y la documentación. Con `body: true` devuelve también el cuerpo, solo de ese elemento. Reemplaza el par `grep` + `fs.read`, que hoy cuesta dos pasos, por uno. Si el nombre aparece varias veces, lista los candidatos con su firma para que el modelo elija sin otra búsqueda.

### Mejoras a las tools que ya existen

- **`grep` compacto:** agrupa las coincidencias por archivo, corta las líneas largas, limita las coincidencias por archivo y termina con «N coincidencias más en M archivos» más el handle de la salida completa. Es la misma idea de `more: true` de `lint_files`: el modelo sabe qué falta y cómo pedirlo.
- **Aviso de sintaxis al escribir:** `fs.write` y `fs.edit` vuelven a analizar el archivo con tree-sitter. Si quedó con errores de sintaxis (una llave sin cerrar, por ejemplo), el resultado los incluye con su línea. El modelo los ve en el mismo paso y no necesita un `cargo check` de varios segundos para descubrirlo.

### Cómo se construye

- **Crate nuevo `merlin-code`:** analiza con tree-sitter y devuelve tipos simples (`Outline`, `Symbol`). No conoce el sandbox ni el modelo. `merlin-tools` lo usa para exponer las tools.
- **Un lenguaje = una feature de Cargo** (`lang-rust`, `lang-ts`, `lang-python`, `lang-go`…). El binario por defecto trae las gramáticas de los lenguajes del MVP. Un archivo de un lenguaje sin gramática devuelve un error claro y el modelo sigue con `fs.read`.
- **Caché por archivo** con clave de ruta, tamaño y fecha de modificación, en memoria del proceso, con tope de tamaño. `code.symbol` recorre el workspace en paralelo (`rayon`, como ya prevé `docs/design/rust-performance.md`) sin bloquear el runtime.
- **Consultas por lenguaje en archivos `.scm`** (el formato de consultas de tree-sitter) incluidos en el binario. Agregar un lenguaje es agregar su gramática y su consulta, sin tocar el núcleo.

### Medición (antes que todo)

Primero se mide y después se optimiza. Cada llamada a una tool ya queda en el store, así que se agrega lo que falta para comparar: los bytes y los tokens estimados de cada resultado y los pasos por turno. Con eso, un corpus fijo de tareas reales (por ejemplo, «explica qué hace `run_turn`», «agrega un campo a `ToolSpec`») se corre antes y después de cada HU. La referencia es la línea base de merlin, y como comparación externa, Claude Code sobre la misma tarea.

### LSP: Spike aparte

Referencias, renombrado y quién llama a quién necesitan tipos. Un Spike mide si vale la pena un adaptador LSP opcional (rust-analyzer primero): cuánto tarda en arrancar en frío, cuánta memoria usa y cuántos tokens ahorra en el corpus frente a tree-sitter. Si se adopta, sería un `Module` (feature de Cargo + toggle en DB), encendido por proyecto y apagado por defecto.

## Consecuencias

- **Se gana:** menos tokens por lectura de código y un paso menos en el caso más común (buscar y leer una función). El modelo recibe estructura, no texto suelto, con cualquier proveedor (ADR-0005).
- **Se paga:** cada gramática de tree-sitter suma entre unos cientos de KB y un par de MB al binario, y hay que vigilar el presupuesto de 40 MB. Hay una dependencia en C (las gramáticas), que compila en macOS y Linux sin pasos extra. Las consultas `.scm` son código que hay que mantener por lenguaje.
- **No se gana (todavía):** tipos, referencias exactas ni renombrado seguro. Eso queda para el Spike de LSP.
- **El HLD cambia:** aparece `merlin-code` entre los adaptadores y las tools `code.*` en la fila de `merlin-tools`. Se actualiza en el PR de la primera HU que crea el crate.
- **Cómo se verifica:**
  - Sobre el corpus, los tokens de lectura de código bajan al menos 30 % y los pasos por tarea no suben.
  - `code.outline` de un archivo de 2.000 líneas tarda < 5 ms en frío y < 1 ms desde la caché.
  - `code.symbol` sobre el repo de merlin tarda < 50 ms en frío.
  - El aviso de sintaxis suma < 2 ms a `fs.edit`.
  - El overhead por turno sigue < 5 ms y el binario < 40 MB.
  - Las dos tools nuevas tienen bench contra la referencia (`rg` + lectura del archivo).

## Decisiones de la revisión

Respuestas de Fabio a las preguntas abiertas (2026-12-06). Mandan sobre el resto del documento si algo choca.

- **Lenguajes por defecto:** Rust, TypeScript/JavaScript, Python y Go desde v0.1, cada uno como feature de Cargo.
- **Meta de ahorro:** −30 % de tokens de lectura de código es el punto de partida, no una regla fija. Se ajusta cuando haya línea base (#104).
- **`code.symbol` con `body: true`:** se permite. Si el cuerpo supera `head_bytes`, sale recortado con handle, como el resto de las tools.
- **Corpus de tareas:** incluye este repo y al menos un repo de otro lenguaje, para no optimizar solo para Rust.

## Notas de implementación

- **2026-12-08 (#105):** las definiciones salen de una tabla de nodos por lenguaje en `merlin-code/src/lang.rs` (qué nodo es función, tipo o clase, qué se atraviesa y cómo luce la documentación), no de consultas `.scm`. Con cuatro lenguajes la tabla es más corta, se recorre en una sola pasada y no necesita otra dependencia; agregar un lenguaje sigue siendo agregar su gramática y su fila. Si un lenguaje necesita patrones que la tabla no expresa, se pasa a consultas para ese lenguaje.
- **2026-12-08 (#105):** medido en `apps/merlin/src/tui/app.rs` (primeras 2.000 líneas, 75 KB): 5,3 ms en frío, de los que 4,6 ms son el parser de tree-sitter (~16 MB/s con la gramática de Rust) y ~0,1 ms el recorrido; desde la caché, 1 µs. Un archivo de 2.000 líneas menos denso entra en los 5 ms; uno muy denso queda justo encima por el parser, no por merlin. El esqueleto pesa entre el 8 % y el 16 % del archivo.
- **ast-grep (2026-12-08):** `ast-grep-core` 0.51 usa la misma versión de tree-sitter (0.27) que `merlin-code`, y sus dependencias son chicas (`regex`, `bit-set`). No se usa para `code.outline` ni `code.symbol`: la tabla de nodos alcanza y pesa menos. Encaja para una tool aparte de búsqueda **estructural** con patrones (`$X.unwrap()`, `fs::read($P)`), que `grep` no puede expresar, y para reglas deterministas del perfil y sensores de Melba (épica #36). Queda como candidato a HU bajo #103; si se adopta, comparte las gramáticas de `merlin-code` en vez de traer las suyas (`ast-grep-language` trae 28).
