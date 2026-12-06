# Decisiones

Registro corto de decisiones cerradas. Una línea por decisión, la más reciente arriba. Para el detalle, ver el documento enlazado.

| Fecha | Decisión | Detalle |
| --- | --- | --- |
| 2026-12-06 | ADR-0016: TUI para todos. Paleta por roles (color y símbolo siempre juntos) con tema `auto`/`oscuro`/`claro` en `merlin config` (por defecto `auto`); modo simple por defecto para todos, `⌃D` para el detallado; teclas con símbolos de Mac (`⌃ ⌥ ⏎ ⇧`, nunca ⌘) y texto en Linux; «Explícame más» niega con una nota para el modelo. Feature #91 | `docs/adr/0016-tui-para-todos.md` |
| 2026-12-05 | ADR-0015: ramas, commits y PR con plantilla en `[profile.git]` (por defecto `usuario/tipo/issue-descripcion` y Conventional Commits), `enforce` block/warn por proyecto, manda el repo sobre el perfil personal; `merlin.toml` se configura desde la interfaz (plantillas listas o asistente con LLM), no a mano. Entra en M4 | `docs/adr/0015-convenciones-git-configurables.md` |
| 2026-12-05 | ADR 0007–0014 aceptados tras responder sus preguntas (#33–#43). Destacan: pausa mínima al 85 % en M2 (ampliar o terminar); selector de proyectos simple en la TUI de M2 y panel completo en v0.2; 3 agentes concurrentes; sin HU sueltas (Épica → Feature/Spike → HU); guardrails propios de merlin primero, con regex; guía de uso desde M2 | `docs/adr/README.md` |
| 2026-12-05 | El repo pasa a la organización `farelosoft` (organización de desarrollo personal, para varios proyectos): tipos de issue nativos, sub-issues y Projects. GitHub sigue como issue tracker (Jira descartado para merlin: dos herramientas; Bitbucket descartado: sin runners macOS en la nube) | `farelosoft/merlin` |
| 2026-12-05 | Documentación de arquitectura: ADR en `docs/adr/` (0001–0006 aceptados retroactivos; 0007–0012 propuestos: context pack, ventana de trabajo, tareas retomables, puerta de preparación, perfil por proyecto, multiproyecto con worktrees, 0013 guardrails deterministas, 0014 sala de diseño web) y HLD con diagramas | `docs/adr/README.md`, `docs/hld.md` |
| 2026-12-03 | `merlin run`: aprueba en la terminal; `--yes` aprueba solo clase Write; Destructive siempre pregunta y sin terminal se deniega. Eventos en el store como JSON (MessagePack solo en el socket de M2). Compactación diferida (#14): el turno se corta al 85 % de la ventana | `crates/merlin-core`, `apps/merlin` |
| 2026-12-03 | Primer adaptador de modelos: Gemini nativo (`streamGenerateContent`, historial en el cliente), modelo por defecto `gemini-4-hydrogen` (único Gemini 4 con plan gratuito). Anthropic sigue en el MVP, después (#12). `Content` lleva firmas opacas del proveedor y un bloque `Thinking` | `crates/merlin-model-gemini` |
| 2026-12-03 | Sandbox: lectura libre salvo lista negra de secretos; `.git/hooks`, `.git/config` y `merlin.toml` de solo lectura; red None/Full (Hosts espera un proxy). Linux solo bubblewrap; landlock + seccomp en #9 | `crates/merlin-sandbox` |
| 2026-12-03 | `shell` es Write y sin red; `shell.net` es Destructive (siempre pide aprobación) | `crates/merlin-tools` |
| 2026-12-03 | Daemon con tokio `current_thread` solo en `apps/merlind`; dominio, store y adaptadores siguen sin runtime | #19 |
| 2026-12-03 | Socket: control en MessagePack, eventos con los mismos bytes JSON del store (replay sin recodificar); codec detectado en el primer frame | `crates/merlin-protocol/src/wire.rs` |
| 2026-12-03 | Compactación (#14) después de M2; API Interactions de Gemini en evaluación aparte (#22) | — |
| 2026-12-03 | Store sin tokio: un hilo escritor + lectores, async por oneshot | `crates/merlin-store` |
| 2026-12-03 | Repo público en GitHub. Licencia: será abierta, aún sin elegir; mientras tanto nada se publica en crates.io (`publish = false`). Dependencias solo con licencias permisivas (`deny.toml`) | `deny.toml` |
| 2026-12-03 | CI desde M0: fmt, clippy, tests (Linux y macOS), `cargo deny` y presupuestos (binario musl < 40 MB, arranque p95 < 50 ms) | `.github/workflows/ci.yml`, `scripts/budgets.sh` |
| 2026-12-03 | Manolo es un armadillo mago viejo y sabio: ojos sonrientes, barba y cejas blancas, sombrero de mago errante con piedra de estado (color = estado del harness, llenado = contexto). Sin bastón ni gafas | `crates/manolo-core/README.md` |
| 2026-12-03 | Repo `victorfrl/merlin` como fuente de verdad del proyecto (desde 2026-12-05: `farelosoft/merlin`) | este archivo |
| 2026-12-03 | Conectores como puertos por capacidad; servicios: GitHub (v0.1), luego Jira, AWS, Railway. Azure descartado | `mvp-v0.1.md#conectores` |
| 2026-12-03 | Plataformas v0.1: macOS y Linux. Windows se evalúa después | `mvp-v0.1.md` |
| 2026-12-03 | MVP vertical: loop + TUI + Melba v0 + GitHub; web y Bob en v0.2 | `mvp-v0.1.md` |
| 2026-12-03 | Nombre: merlin (reemplaza "forja") | — |
| 2026-12-03 | Manolo: armadillo realista, hoja de sprites + motor `manolo-core` (patrón tipo Neko) | `design/manolo.md` |
| 2026-12-02 | Bob se conserva como módulo configurable; responsabilidades deterministas pasan al harness | `design/bob.md` |
| 2026-12-02 | Melba: contexto aislado, finding con `archivo:línea` + disparador + falla observable | `design/architecture.md#7` |
| 2026-12-02 | Docker opcional (módulo `containers`), nunca requisito | `design/containers.md` |
| 2026-12-02 | Persistencia en un solo SQLite WAL; vectores con sqlite-vec detrás de un puerto | `design/architecture.md#4` |
| 2026-12-02 | Metodología SDD → BDD → TDD con tester ciego | `design/architecture.md#6` |
