# Análisis de Bob y Melba → qué entra a merlin

Fuente: `bob.zip` y `melba.zip` del Escritorio (2026-12-03). Bob: 6 agentes, skill + rules + 2 workflows JS + `bob.py`. Melba: 9 agentes, skill + constitución + workflow JS.

## Veredicto
**Bob no se desecha.** Es ~80% de la capa de flujo de trabajo que merlin necesita, y ya incorpora varias prácticas que la investigación respalda. Lo que se descarta es su **acoplamiento a Claude Code** y los controles que hoy viven **solo en el prompt**. Melba entra casi entera como módulo adversarial.

## Bob — componente por componente
| Componente | Veredicto | Motivo / cambio en merlin |
|---|---|---|
| 2 etapas: interactiva (debate → plan) + autónoma (plan → PR) | **Integrar** (núcleo del flujo) | Es SDD con gate humano donde está el criterio. La aprobación del plan = **grant de capacidades acotado** para esa corrida (push, PR, fixes). |
| `bob-explorer` (hechos `archivo:línea`, salida a archivo, ≤15 líneas al orquestador) | **Integrar** | Context engineering correcto: subagente lee, devuelve conclusión. |
| `bob-critic` (solo ve el plan, no la conversación) | **Integrar** | Adversario del *plan*; complementa a Melba (adversaria del *código*). |
| Rojo (`bob-tester`) separado de Verde; Verde no puede tocar tests (H2) | **Integrar + endurecer** | Hoy lo impone el prompt. En merlin: tests de Rojo **read-only a nivel de sandbox** para implementer. |
| Tiers A/C → modelo por fase | **Adaptar** | Nombres `opus/sonnet/haiku` → clases de capacidad (`strong/standard/fast`) resueltas por el router agnóstico. |
| Bloqueos duros H1-H5 / blandos B1-B8 | **Integrar** como enum de dominio | Excelente taxonomía. |
| `bob-arbiter` + matriz ponderada + autorización acotada + tope de decisiones | **Integrar + endurecer** | La `Autorización D-n` pasa a ser objeto de dominio `{files, allowed, forbidden, verify}` **aplicado por PermissionPolicy** y verificado con `git diff` al cerrar la fase (sensor computacional), no confiado al agente. |
| Topes de llamadas por agente (§6) | **Integrar + mover al harness** | El harness corta; el agente no tiene que "acordarse". Alimenta al monitor. |
| Heurística FUSE (Refactor+Verify en haiku si Tier C, light, <150 LoC) basada en consumo medido | **Integrar y generalizar** | Es exactamente lo que hace el optimizador del monitor: merlin la descubriría y propondría sola. |
| `.work/` con plan como fuente de verdad, `build.md` para retomar | **Adaptar** | Plan sigue como artefacto Markdown; bitácora → event store (retomar = replay). Export MD para humanos. |
| Informe del PR con decisiones autónomas + Mermaid | **Integrar** | Auditoría en 2 min. |
| Modos `tdd` / `design-first` / `mixto` | **Integrar** | Bien resuelto para frontend. |
| Píldoras `~/Documents/MD/kb/` | **Reemplazar** | → memoria semántica (`lessons`), con export a MD. |
| `bob.py` (config determinista para que el modelo no lea YAML) | **Absorber** | Principio correcto; en merlin la config es nativa (SQLite + `merlin.toml` por repo). |
| Workflows JS (`Workflow` tool), rutas `~/.claude`, listas de tools `mcp__pycharm/webstorm/xcode` | **Descartar** | Plomería de Claude Code. En merlin: máquina de estados en Rust + tools por stack. |
| Reglas "léelas completas" (`rules.md` 13 KB ≈ 3.5k tokens por agente) | **Adaptar** | El harness inyecta **solo las secciones** de cada rol en el prefijo cacheado. |

## Melba — componente por componente
| Componente | Veredicto | Motivo / cambio en merlin |
|---|---|---|
| Constitución: hallazgo válido = camino `archivo:línea` + disparador + falla observable | **Integrar** | Más precisa que mi "repro obligatoria"; se combinan: sin las 3 piezas se descarta; con repro sube de nivel. |
| Lentes (failures, load, design, abuse, boundaries) + `melba-quick` por tamaño | **Integrar** | Compuerta por tamaño = control de costo bien hecho. |
| `abuse`/`boundaries` obligatorios si toca dinero, auth, PII, eventos | **Integrar** | Activación por clasificación de riesgo del diff. |
| Refuter en frío (solo afirmaciones), opus solo en CRITICAL, doble refutación para matar un CRITICAL | **Integrar + mejorar** | Escepticismo asimétrico: correcto. Mejora: refuter de **otra familia de modelo** (el puerto agnóstico lo permite). |
| Se reportan también los refutados | **Integrar** | Transparencia del filtro. |
| Delta-first + `PRE-EXISTENTE` sin investigar | **Integrar** | Clave para costo en modo PR. |
| Presupuesto (≤200k tokens, ≤80 llamadas en PR chico) + ledger | **Integrar → monitor** | El ledger pasa a ser `usage_events`. |
| Optimizer + load-tester (opt-in, allowed_targets, aborto, datos sintéticos) | **Integrar como módulo opcional + endurecer** | `allowed_targets` aplicado en el **egress del sandbox**, no solo en prompt. |
| Invariantes transversales (montos decimal, idempotencia, outbox, tenant) | **Mover** | Son de dominio fintech: van a config del proyecto / lecciones con scope, no a la constitución genérica. |
| Fixes solo si CONFIRMED/PLAUSIBLE, DELTA, ≥MEDIUM, dentro del plan, con test de regresión | **Integrar** | Política de fix impecable. |
| "Si leíste código compartido no cubierto, agrégalo a la píldora" | **Integrar como semilla del Reflector** | Es un loop de aprendizaje manual; merlin lo automatiza (lección candidata con evidencia). |

## Huecos que merlin cubre y Bob/Melba no
1. **Agnóstico al modelo** (hoy 100% Claude Code).
2. **Controles aplicados por el harness**, no por el prompt: rutas permitidas por fase, tests read-only, autorizaciones verificadas por diff, egress del load test.
3. **Mapa de impacto automático** (tests en riesgo del cambio) como sensor antes de Verde/Verify (evidencia TDAD). Hoy es manual vía explorer/graphicle.
4. **Aprendizaje automático**: hallazgos confirmados de Melba, decisiones del árbitro que funcionaron y bloqueos recurrentes → `lessons`.
5. **Mutation testing** opcional en Tier A para validar la calidad de los tests de Rojo.
6. **Costo fijo por agente** (~40k según medición propia de Bob, mayormente system prompt + schemas de tools): merlin lo baja con context packs y tools por stack.
7. **Prefijo compartido y cacheado** para breakers paralelos de Melba (misma constitución + recon → cache hits).

## Mapeo a la arquitectura de merlin
- `modules/workflow-bob` → máquina de estados: Debate → Plan → Critic → [gate humano] → Rojo → Verde → (Maqueta) → Refactor → Verify → Melba → Fix → Verify → PR → CI → [gate humano].
- `modules/melba` → Recon → Break(paralelo) → Gate de gasto → Refute → Reporte (+ Optimize/Load opt-in).
- Dominio: `Plan`, `Scenario`, `Contract`, `Tier`, `BuildMode`, `Block{Hard|Soft}`, `Decision`, `Authorization`, `Finding{severity, origin, verdict}`.
- Config por repo: equivalente a `.claude/bob.yml` (perfiles por stack, comandos, tiers, `melba.critical`).
