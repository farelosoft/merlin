# Bob configurable + separación harness / modelo

Complementa `analisis-bob-melba.md`. Bob pasa a ser el módulo `workflow-bob` de merlin, 100% configurable.

## 1. Capas de configuración (la más específica gana)
`defaults del binario` < `global (~/.merlin/merlin.db)` < `repo (merlin.toml, versionado)` < `work item (plan)` < `flags de la corrida`

- El panel (web/TUI) muestra el **valor efectivo y de qué capa viene**, y permite editar la capa global o la del repo.
- Todo valor tiene schema (JSON Schema) → validación + formulario generado.
- Cambios de config quedan como eventos → auditables y reversibles; el monitor puede proponer cambios aquí.

## 2. Qué se configura
### Modelos por rol
```toml
[bob.roles.critic]      model = "strong"            # clase de capacidad
[bob.roles.tester]      model = "standard"; effort = { A = "high" }
[bob.roles.implementer] model = { A = "strong", C = "standard" }; max_attempts = 3
[bob.roles.verify]      model = "fast"
[bob.roles.arbiter]     model = { A = "strong", C = "standard" }
[melba.roles.refuter]   model = "standard"; critical = "strong"; family = "different"  # otra familia que el implementer

[models.classes]         # resolución agnóstica, editable por máquina
strong   = ["anthropic:opus", "openai:gpt-5"]
standard = ["anthropic:sonnet", "ollama:qwen3-coder:30b"]
fast     = ["anthropic:haiku", "ollama:qwen3:8b"]
```
- Se puede fijar `provider:model` explícito o una **clase** (`strong|standard|fast`) que el router resuelve según disponibilidad, costo y capabilities.
- Cada rol: `effort`, `max_calls`, `max_tokens`, `fallback`, `context_pack`.

### Autonomía (por nivel y por tier)
| Nivel | Humano interviene en | Uso |
|---|---|---|
| `supervisado` | cada fase | aprender/depurar el flujo |
| `plan` *(default actual de Bob)* | aprobar plan + merge | trabajo normal |
| `entrega` | solo merge; el plan se auto-aprueba si el crítico da `LISTO` sin bloqueantes | issues bien especificados |
| `total` | nada; termina en merge (y deploy a staging si está habilitado) | backlog Tier C, chores, deps |

```toml
[bob.autonomy]
default = "plan"
by_tier = { A = "plan", C = "entrega" }       # autonomía según riesgo
gates   = { plan = "human", merge = "human", deploy_staging = "auto", deploy_prod = "human" }
max_decisions = 3                              # árbitro por item
on_hard_block = "park"                         # park | ask   (en total: estaciona el item y sigue con el siguiente)
```

### Fases y políticas
```toml
[bob.phases]
critic   = true
refactor = { depth = "auto" }                  # auto = el monitor decide (generaliza FUSE)
melba    = { policy = "by_size", refute = "critical-high" }
mutation = { enabled = true, tiers = ["A"] }
ci       = { watch = true, fix_rounds = 1 }
impact_map = true

[bob.arbiter]
weights = { fidelidad = 0.30, riesgo = 0.25, reversibilidad = 0.20, alcance = 0.15, convenciones = 0.10 }
min_score = 3.0
```

## 3. Invariantes NO configurables (aplican en cualquier nivel, incluido `total`)
1. Nunca debilitar, saltar ni reescribir aserciones de un test ya escrito (H2).
2. Nunca inventar comportamiento de dominio, seguridad, dinero o PII que la spec no fije (H4) → en `total`, el item se **estaciona** con la pregunta lista.
3. Deploy a producción exige un gate `human` salvo política explícita aparte y firmada (`prod_autonomy` con allowlist de servicios).
4. Presupuesto duro por item y por día: al agotarse, se estaciona.
5. Permisos por fase (rutas, tools, red) los aplica el sandbox, no el prompt.
6. Toda decisión autónoma queda en el informe del PR.

## 4. Separación de responsabilidades
**Regla:** si es determinista y verificable → **harness**. Si requiere juicio → **modelo**. El harness **verifica** el juicio del modelo con sensores.

| Responsabilidad | Hoy en Bob | En merlin |
|---|---|---|
| Máquina de estados / fases / retomar | modelo (SKILL.md + build.md) | **harness** (event store) |
| Crear rama, commits por fase, push, PR, `gh pr checks --watch` | modelo vía Bash | **harness** (adaptador git/GitHub) |
| Calcular LoC, tamaño del diff, B4 (>2×), FUSE | modelo/JS | **harness** |
| Archivos permitidos por fase, tests read-only | prompt | **harness** (sandbox + PermissionPolicy) |
| Verificar la `Autorización D-n` | confianza | **harness** (`git diff` contra el objeto Authorization) |
| Detectar H1 (auth/entorno), H2 (test modificado), H3 (linter de capas), B5 (tope) | modelo reporta | **harness** (exit codes, diff de tests, contadores) |
| Contar decisiones, topes de llamadas, presupuesto | prompt | **harness** |
| Ensamblar contexto, orden de cache, secciones de reglas | modelo lee archivos | **harness** (Context Pack) |
| Correr tests/gates y recortar salida | modelo vía Bash | **harness** (tool tipada, resumen + handle) |
| Registrar consumo, informe, bitácora | modelo escribe MD | **harness** (eventos → plantillas) |
| Entender el issue, debatir, proponer opciones | modelo | **modelo** |
| Escribir escenarios, tests y código | modelo | **modelo** |
| Criticar el plan, atacar el código (Melba), refutar | modelo | **modelo** |
| Clasificar H4 (¿hace falta decidir dominio?), puntuar opciones del árbitro | modelo | **modelo** (con evidencia que el harness valida) |
| Reflexionar y proponer lecciones | modelo | **modelo** → el harness decide promoción por evidencia |

**Efecto esperado:** menos tokens por agente (el modelo deja de leer reglas de orquestación y de ejecutar plomería), menos fallas por instrucciones ignoradas y un flujo reproducible y auditable.
