# ADR-0013: Lo que se puede verificar con código lo hace cumplir el harness (guardrails deterministas)

- **Estado:** Aceptado (2026-12-05)
- **Fecha:** 2026-12-05
- **Decide:** Fabio
- **Relacionado:** ADR-0004, ADR-0007, ADR-0010, ADR-0011, `design/pains-and-opportunities.md` (ideas C y F), `crates/merlin-core/src/agent.rs`, `crates/merlin-core/src/context.rs`

## Contexto

Un modelo es probabilístico: la misma instrucción se cumple unas veces y otras no, sobre todo cuando el contexto crece y la regla quedó lejos. Las instrucciones base de merlin ya lo muestran (`context.rs`):

- "Lee antes de editar."
- "Para cambios puntuales usa fs.edit; fs.write solo para archivos nuevos."
- "Si una tool falla, no repitas la misma llamada."

Las tres son **verificables con código**, y aun así hoy dependen de que el modelo obedezca. Lo mismo pasa con las decisiones de un ADR ("sin `unwrap()` fuera de tests") o con la metodología ("el implementador no toca los tests de aceptación").

El principio de merlin ya lo dice: *lo determinista y verificable lo hace el harness; el juicio lo hace el modelo*. Lo que falta es el mecanismo.

## Opciones

1. **Reforzar el prompt** (repetir la regla, ponerla en mayúsculas): mejora el promedio, pero no garantiza nada y gasta contexto.
2. **Juez LLM** (otro modelo revisa si se cumplió): sigue siendo probabilístico y además agrega costo y latencia.
3. **Guardrails deterministas en el loop**: reglas ejecutables que el harness evalúa en puntos fijos, con el mismo veredicto para la misma entrada.

## Decisión

Opción 3. Un **guardrail** es una regla con un punto de control, una condición verificable y una acción.

**Puntos de control** (dónde se engancha en `Agent::run_turn`):

| Punto | Momento | Ejemplos |
| --- | --- | --- |
| `pre_tool` | Antes de ejecutar un pedido de tool (junto a `propose_tool`) | `fs.write` sobre un archivo que ya existe → negar y pedir `fs.edit`; editar un archivo que no se leyó en la tarea → negar; repetir una llamada idéntica que ya falló → negar; tocar `tests/` en la fase Construir → negar; escribir fuera de `docs/` antes de la puerta (ADR-0010) → negar |
| `post_tool` | Después de una tool que cambió archivos | Correr el formateador del perfil sobre los archivos tocados; patrones prohibidos en el diff (`unwrap()` fuera de tests, secretos) → avisar al modelo |
| `pre_finish` | Cuando el modelo dice "terminé" (no pidió tools) | Sensores del perfil en verde (build, test, lint); obligaciones de la tarea cerradas (ADR-0009). Si falla, el turno **no** se cierra: el resultado vuelve al modelo y sigue el loop |
| `phase_gate` | Al cambiar de fase la tarea | La puerta de preparación (ADR-0010); PR solo con evidencia de verificación |

**Acciones:**

- `deny`: la tool no se ejecuta y el modelo recibe por qué y qué hacer en su lugar.
- `fix`: el harness corrige solo (por ejemplo, formatear) y lo informa.
- `feedback`: se ejecuta, pero se agrega un mensaje para el modelo.
- `escalate`: se pregunta al humano.

**Reglas de diseño:**

- **Sin LLM dentro de un guardrail.** Un modelo puede *sugerir* reglas, pero el guardrail en sí es código, un patrón o un comando con código de salida.
- **Mensajes escritos para el modelo**: qué regla, por qué y cómo cumplirla. Un "denegado" a secas hace que el modelo lo vuelva a intentar igual.
- **Correcciones acotadas**: si el mismo guardrail falla 3 veces en un turno, se escala al humano en vez de seguir gastando.
- **Todo queda como evento** (`GuardrailTriggered`: regla, punto, acción, detalle). Cuántas veces salta cada regla indica qué prompt o guía hay que mejorar. Eso alimenta las lecciones (v0.3).
- **Origen de las reglas**:
  - las de merlin (las tres de `context.rs`, la fase de los tests de aceptación), incluidas en el binario;
  - las del proyecto, en `merlin.toml` (ADR-0011);
  - las de un ADR aceptado: su sección *Consecuencias → Verificación* puede declarar una regla ejecutable, y así una decisión escrita se vuelve una decisión vigilada.

```toml
[[guardrails]]
id = "sin-unwrap"
at = "post_tool"
paths = ["crates/**/src/**/*.rs"]
forbid = 'unwrap\(\)|expect\('
except_paths = ["**/tests/**"]
action = "feedback"
message = "El proyecto prohíbe unwrap()/expect() fuera de tests (CLAUDE.md). Devuelve un error con thiserror."

[[guardrails]]
id = "listo-con-tests"
at = "pre_finish"
run = "test"            # comando del perfil
action = "deny"
```

- **Rendimiento**: los guardrails de `pre_tool` y `post_tool` corren en el proceso, solo sobre los archivos tocados, y entran en el presupuesto de < 5 ms de overhead por turno. Los comandos externos (tests, lint) solo corren en `pre_finish` y `phase_gate`.

**Relación con lo que ya existe:** la `PermissionPolicy` (allow, ask, deny por clase y ruta) es el primer guardrail de `pre_tool`. Esta decisión la generaliza; no la reemplaza. Es parecido a los hooks de Claude Code (PreToolUse, Stop), pero tipado, dentro del dominio, consciente de la fase de la tarea y registrado en el event store.

## Consecuencias

- Las reglas importantes se cumplen siempre, no "casi siempre", y el prompt se acorta porque deja de repetirlas.
- "Listo" significa que los sensores pasaron (idea C), no que el modelo lo dijo.
- El dominio gana tipos `Guardrail`, `Checkpoint` y `Verdict`; el loop gana tres enganches, y el protocolo, un evento (campo opcional, v1 sigue siendo compatible).
- Riesgo de falsos positivos: una regla mal escrita puede bloquear trabajo legítimo. Por eso cada regla tiene `id`, sus disparos se ven en la status line y el humano puede apagarla para la tarea (queda como evento).
- Verificación: en el benchmark de tareas (#28 o las evals de v0.2), medir cuántas violaciones de las tres reglas de `context.rs` llegan al resultado final con y sin guardrails. Con guardrails deben ser cero.

## Decisiones de la revisión

Respuestas a las preguntas abiertas (#37, 2026-12-05). Mandan sobre el resto del documento si algo choca.

- **Por dónde empezar:** primero las reglas de merlin: las tres de `context.rs` y `pre_finish` con tests en verde. Las reglas por proyecto en `merlin.toml` vienen después.
- **Patrones:** regex sobre el diff con el motor de ripgrep (entra en los < 5 ms por turno). El tipo de regla admite `ast-grep` como otro buscador cuando una regla dé falsos positivos.
- **Apagar reglas:** los guardrails de calidad se pueden apagar para una tarea (queda como evento). Los de seguridad (secretos, rutas protegidas, `merlin.toml` de solo lectura) son fijos.
