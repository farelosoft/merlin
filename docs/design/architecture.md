# merlin — Arquitectura v1 (decisiones)

Estado: propuesta · 2026-12-02 · nombres provisionales salvo **Melba** (agente adversarial).

## 0. Principios
- Agnóstico al LLM, autocontenido, liviano. Objetivo: idle < 50 MB RAM, binario < 40 MB (sin modelo de embeddings), arranque < 50 ms.
- Hexagonal + DDD: el dominio no conoce proveedores, DB ni UI.
- "Contexto, no procedimiento": el harness entrega al modelo la información justa; las reglas largas no escalan.

## 1. Distribución y ejecución
| Decisión | Por qué |
|---|---|
| **Binario estático único** (musl) como forma principal; UI web embebida (rust-embed) | Cero dependencias, nada de VM. |
| **Imagen Docker opcional** (distroless) para servidores/CI | En Linux el overhead del contenedor es despreciable; en macOS/Windows Docker Desktop corre una VM Linux (Docker VMM exige ≥4 GB) → no sirve como requisito en máquinas modestas. |
| **Sandbox de tools con backends intercambiables**: Linux → bubblewrap/landlock (nativo, sin daemon); macOS → sandbox-exec; opcional → contenedor Docker/Podman | Aislamiento sin imponer Docker. |

## 2. Agnóstico al LLM
- `ModelPort` con tipos de dominio propios (Message, ToolCall, Usage, StopReason).
- Adaptadores: `anthropic` (nativo, para no perder prompt caching/thinking), `openai_compat` (cubre Ollama, vLLM, LM Studio, OpenRouter), `gemini`. Alternativa rápida: crate `genai` detrás del puerto.
- **Capabilities negociadas** por adaptador: `prompt_cache`, `parallel_tools`, `thinking`, `ctx_window`, `structured_output`. El harness degrada con elegancia (p. ej., sin caching → contexto más agresivo).
- **Routing por rol**: planner, implementer, tester, Melba, curator pueden usar modelos/proveedores distintos. Melba idealmente de otra familia de modelo.

## 3. Modularidad + panel de configuración
- Trait `Module { id, version, deps, config_schema, hooks, tools, sensors }`. Ej.: `melba`, `lessons`, `mascota`, `github`, `railway`, `azure`, `mutation-testing`, `web-ui`.
- Dos niveles: **cargo features** (compila o no deps pesadas) + **toggles en runtime** persistidos en DB, editables desde panel web/TUI, propagados por el bus de eventos sin reiniciar.
- `config_schema` en JSON Schema → el panel se genera solo.

## 4. Persistencia: un solo archivo
`~/.merlin/merlin.db` — SQLite en modo WAL.
- `config`, `modules` (toggles), `secrets_ref` (punteros al keychain, nunca secretos en claro)
- `events` (event store de sesiones; replay para web/TUI; trayectorias completas para evals)
- `approvals`, `artifacts` (outputs grandes de tools, referenciados por handle)
- `lessons` + `lessons_fts` (FTS5) + `lessons_vec` (sqlite-vec)
- Backup = copiar un archivo. `VectorStore` es un puerto: sqlite-vec es pre-v1, se puede cambiar por usearch/HNSW sin tocar el dominio.

## 5. Memoria semántica y auto-mejora (estilo ACE)
**Entidad `Lesson`**: `scope` (global | repo | servicio | lenguaje), `kind` (pitfall, convención, playbook, hecho-de-servicio, preferencia), `text` (≤ 3 líneas), `evidence` (ids de eventos/trazas), `helpful`/`harmful`, `confidence`, `last_used`, `status` (candidate | active | retired).

**Pipeline** (asíncrono, fuera del camino crítico):
1. **Reflector** (modelo barato) lee la trayectoria, resultados de sensores y hallazgos de Melba → propone lecciones *candidatas*.
2. **Curator** deduplica por similitud (cos > 0.9 → fusiona), aplica **deltas incrementales** (nunca reescribe todo: evita el "context collapse"), actualiza contadores.
3. **Promoción** candidate → active solo con evidencia (sensor verde después de aplicarla, o aprobación humana en el panel). Lecciones originadas en contenido no confiable (issues, web) quedan en cuarentena → defensa contra memory poisoning.
4. **Retiro** automático si `harmful` > `helpful` o sin uso en N sesiones.

**Recuperación**: híbrida (BM25 FTS5 + vector) → filtro por scope → ranking por `helpful`, recencia y confianza → **presupuesto fijo** (p. ej., ≤ 800 tokens).

**Embeddings locales**: model2vec (`potion-base-8M`, ~30 MB, CPU, miles de frases/s) → sin red ni GPU. Adaptador remoto opcional.

**MD sigue existiendo**: `AGENTS.md` corto como índice de guías iniciales; `merlin lessons export` genera MD para revisar/versionar en git.

## 6. Metodología de desarrollo con agentes
No es TDD **o** BDD: **SDD → BDD (qué) → TDD (cómo)**, con roles separados.
1. **Spec**: escenarios de aceptación (Given/When/Then ligero) + invariantes. Gate humano.
2. **Tester agent** escribe tests que fallan desde la spec, **sin ver la implementación** (blind).
3. **Implementer** los hace pasar. Política: los tests de aceptación son *read-only* para él.
4. **Sensores computacionales**: build, clippy/linters, **mapa de impacto** (tests en riesgo según el grafo de llamadas del cambio), tests.
5. **Melba** (abajo).
6. **Mutation testing** (cargo-mutants / mutmut) solo en módulos críticos o con cambios de riesgo alto.

Evidencia: instrucciones procedurales de TDD sin contexto empeoraron regresiones (6.08% → 9.94%); dar los tests en riesgo las bajó a 1.82% (TDAD). Tester ciego vs. self-test: 100% vs. 0% de mutantes muertos (benchmark pequeño, tomar como indicio).

## 7. Melba — agente adversarial
- **Contexto aislado**: recibe spec + diff + resultados de sensores. NO recibe el razonamiento del implementer (evita anclaje).
- **Otro modelo/proveedor** cuando sea posible (el puerto agnóstico lo permite).
- **Prompt por construcción adversarial**: "encuentra el input/escenario que rompe esto; si no puedes probar que es seguro, REJECT".
- **Hallazgos con evidencia obligatoria**: cada finding = `archivo:línea` + disparador + falla observable + severidad; `repro` (test o comando) es opcional en v0.1 y se vuelve obligatorio con el refuter (v0.4). Sin ubicación o sin falla observable no es un hallazgo (tipo `Finding` en `merlin-domain`).
- **Tools**: solo lectura + escribir tests en un scratch del sandbox + ejecutar.
- **Presupuesto por clase de riesgo**: low = solo sensores; medium = Melba 1 pasada; high (pagos, auth, infra, deploy) = Melba + crítico de Melba (patrón Adversarial Review de 3 agentes).
- **Loop acotado**: máx. 3 rondas implementer↔Melba → escala al humano.
- Sus hallazgos confirmados alimentan `lessons` (kind = pitfall).

## 8. Context & prompt engineering (eficiencia de tokens)
**Context Pack por rol/servicio** — manifiesto declarativo que el harness ensambla:
```
role: implementer
model: sonnet
tools: [fs.read, fs.edit, shell.test, grep]       # allowlist mínima
skills_index: true                                # solo frontmatter, cuerpo bajo demanda
lessons: {scopes: [repo, rust], budget_tokens: 800}
guides: [AGENTS.md#rust, docs/arch.md#payments]   # secciones, no archivos completos
budget: {total: 60k, compact_at: 0.7}
```
**Técnicas**:
1. **Orden estable para cache**: tools → system → guías → lecciones → conversación. Lo volátil va al final.
2. **Tool search / carga perezosa** de schemas de conectores MCP.
3. **Outputs por handle**: salida grande → se guarda en `artifacts`, al modelo le llega resumen + handle + `head/grep` bajo demanda.
4. **Ejecución programática**: el modelo filtra/encadena con código; solo el resultado entra al contexto.
5. **Subagentes devuelven resúmenes condensados** (≤ 1–2k tokens), no transcripts.
6. **Context editing + compactación** por umbral; trayectoria completa siempre en `events`.
7. **ContextBudget** (objeto de dominio) con presupuesto por sección; el harness lo hace cumplir y Manolo lo visualiza.
8. **Prompts**: cortos, lenguaje simple, ejemplos > reglas, schemas de salida estructurada, mensajes de sensores escritos para el LLM. Skills de ≤ 20–40 líneas.

## 9. Próximos pasos sugeridos
1. Workspace Cargo: `domain`, `ports`, `adapters/{anthropic,openai_compat}`, `store` (SQLite), `modules/{melba,lessons}`, `tui`, `web`.
2. Loop mínimo + event store + toggles en DB.
3. Melba v0 (1 pasada, repro obligatoria).
4. Lessons v0 (reflector + curator + retrieval híbrido).

## Fuentes
- TDAD (TDD prompting paradox): https://arxiv.org/abs/2603.17973
- ACE: https://arxiv.org/abs/2510.04618
- Adversarial review: https://www.augmentcode.com/guides/adversarial-code-review · https://arxiv.org/pdf/2608.18167
- Blind TDD benchmark: https://dev.to/tappers_/why-ai-agents-write-weak-tests-for-their-own-code-single-agent-tdd-vs-two-agent-blind-tdd-0-vs-1fah
- Docker VMM: https://docs.docker.com/desktop/features/vmm/
- genai crate: https://docs.rs/crate/genai · model2vec-rs: https://docs.rs/crate/model2vec-rs · sqlite-vec: https://github.com/asg017/sqlite-vec
