# merlin — Tendencias de harness engineering y diseño de interfaces (2026-12)

## Tendencias (fuentes al final)
1. **Agent = Model + Harness.** El harness ya es la disciplina central de 2026 (prompt → context → harness). Cambiar solo el harness puede dar gaps de hasta 6x con el mismo modelo (Meta-Harness).
2. **Guides + Sensors (Fowler).** Guides = feedforward (convenciones, skills, AGENTS.md). Sensors = feedback (tests, linters, review agents). Computacionales (baratos, en cada cambio) vs inferenciales (LLM-judge, caros). Mensajes de sensor escritos para que los lea el LLM.
3. **Repo legible para el agente (OpenAI).** AGENTS.md corto como índice, docs en el repo, UI/logs/métricas expuestos al agente, review agente-a-agente, loop hasta que los reviewers aprueben.
4. **Strip down (Anthropic).** El harness codifica supuestos sobre lo que el modelo no puede hacer; se vuelven obsoletos. Dejar que el modelo orqueste vía código (programmatic tool calling) y gestione su contexto (skills con frontmatter, memory folder, context editing).
5. **Long-running.** Initializer agent + progress file + feature list en JSON (todo "failing") + commits por feature + smoke test al iniciar cada sesión + E2E con browser.
6. **Middleware de harness (LangChain, 52.8% → 66.5% en Terminal Bench 2.0 sin cambiar modelo):** checklist de verificación antes de terminar, mapeo del entorno al arrancar, avisos de presupuesto de tiempo, detector de loops por archivo, "reasoning sandwich" (más esfuerzo en plan y verificación).
7. **Harness que se optimiza solo.** Meta-Harness: un agente lee código, scores y trazas crudas de candidatos previos. Las trazas completas importan más que los resúmenes → loggear trayectorias completas.

## Decisiones de diseño (concepto)
- Un daemon, dos frontends (TUI ratatui + tachyonfx, Web axum/WS) sobre el mismo protocolo de eventos; varias vistas de la misma sesión al mismo tiempo.
- Tool calls como tarjetas colapsables con duración y resultado; sensores como chips; aprobaciones inline por clase (read/write/destructive).
- Panel "salud del harness": contexto %, cache hit, costo, overhead/turno, subagentes.
- Stepper del flujo Plan → Implement → PR/CI → Staging → Verify → Prod (gate).
- **Mascota Manolo** (colibrí pixel art, nombre provisional): una máquina de estados alimentada por eventos del harness — reposo, pensando, trabajando, esperando, celebrando, preocupada. Comandos: `/manolo qué hiciste`, `/manolo riesgo`, `/manolo pet`, `/manolo silencio`. En TUI se dibuja con half-blocks truecolor.

## Fuentes
- https://openai.com/index/harness-engineering/
- https://martinfowler.com/articles/exploring-gen-ai/harness-engineering.html
- https://claude.com/blog/harnessing-claudes-intelligence
- https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents
- https://www.langchain.com/blog/improving-deep-agents-with-harness-engineering
- https://arxiv.org/abs/2603.28052 (Meta-Harness)
- https://github.com/ratatui/tachyonfx
- Canvas: https://claude.ai/artifact/VKSW7eHPznEj8uqJgGdE9S
