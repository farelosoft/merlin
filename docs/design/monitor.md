# merlin — Módulo `monitor` (consumo, contexto y auto-optimización)

Complementa `arquitectura-v1.md`. Módulo activable desde el panel; activado por defecto.

## 1. Captura (sensor computacional, costo ~0)
Cada llamada al modelo emite un `UsageEvent` por el bus (canal acotado, escritura en lote a SQLite → no bloquea el loop):
- **Identidad**: session, task, phase, role (planner/implementer/tester/Melba/reflector…), module, provider, model.
- **Tokens**: input, output, cache_write, cache_read, thinking. Normalizados entre proveedores por el adaptador (cada `ModelPort` mapea su `usage` al tipo de dominio).
- **Latencia**: TTFT, duración, tokens/s.
- **Costo**: calculado con una **tabla de precios versionada en DB** (editable; no hardcodeada). Modelos locales: costo 0, se registra tiempo.
- **Snapshot de composición del contexto**: tokens por sección (system, schemas de tools, guías, lecciones, historial, resultados de tools). Lo produce el `ContextBuilder`, que ya conoce las secciones → no requiere re-tokenizar todo.
- **Outcome** de la tarea (sensores, Melba, aprobación humana) → permite normalizar por resultado, no por token.

Tablas: `usage_events`, `context_snapshots`, `usage_rollup_{hour,day}`, `price_table`, `budgets`, `optimizations`.
Export opcional a OpenTelemetry (convención GenAI) para Grafana/Langfuse.
Importador opcional de logs de sesiones de otras herramientas (p. ej., JSONL locales de Claude Code) para tener una línea base comparativa.

## 2. Métricas que importan (no solo tokens)
- **Costo por tarea completada** y **tokens por cambio aceptado** (KPI principal).
- Cache hit rate, **cache writes nunca leídas** (desperdicio), invalidaciones de prefijo.
- Composición y utilización del contexto; frecuencia de compactación.
- **Inflado por tools**: % del contexto en resultados de tools vs. % efectivamente citado/usado.
- **Re-lecturas** (mismo archivo N veces), **loops** (ediciones repetidas), tokens en turnos que terminaron en fallo.
- **ROI de Melba**: costo vs. hallazgos con repro confirmados.
- **Eficiencia de routing**: tareas donde un modelo más barato habría bastado.

## 3. Presupuestos y alertas
Por sesión, día y mes, y por rol. Soft limit (80%) → aviso + Manolo preocupada; hard limit → pausa y pide aprobación. Presupuesto de contexto por sección ya vive en `ContextBudget`.

## 4. Optimizador (detectores → sugerencias → experimento → lección)
**Detectores computacionales** (reglas sobre los datos, corren en cada fin de sesión):
| Detector | Señal | Sugerencia |
|---|---|---|
| Prefijo inestable | cache_write alto con mismo contenido salvo un bloque | Mover bloque volátil al final |
| Schemas ociosos | tools cargadas sin uso en N sesiones | Tool search / carga perezosa |
| Output inflado | tool con output promedio alto y baja tasa de cita | Resumen + handle |
| Re-lectura | mismo archivo leído ≥3 veces | Fijar resumen / outline |
| Routing caro | rol con alto éxito y tareas simples | A/B con modelo más barato |
| Compactación tardía | fallos tras contexto >80% | Bajar umbral de compactación |
| Melba de bajo valor | 0 hallazgos en clase de riesgo X | Ajustar clasificación de riesgo |

**Capa inferencial** (opcional, semanal, modelo barato, con tope de costo propio): lee el **reporte agregado** (no trazas crudas) y propone mejoras de más alto nivel. El monitor también se mide a sí mismo.

**Ciclo de aprendizaje**:
1. Sugerencia con **ahorro estimado** y evidencia (eventos concretos).
2. Aplicar = cambio de config reversible, con aprobación (las de bajo riesgo pueden auto-aplicarse si lo activas).
3. **Experimento A/B** por sesiones/tareas comparables: ahorro **y** tasa de éxito. Si ahorra sin degradar el éxito → se consolida.
4. Se guarda como `Lesson` (kind = `optimization`, con evidencia) en la memoria semántica → se reutiliza en otros repos con contexto similar. Si degrada → rollback + lección `harmful`.

Regla: **nunca optimizar tokens a costa del éxito**; la métrica guía es costo por tarea exitosa.

## 5. Interfaces
- **TUI**: status line (contexto %, cache %, $ sesión), `merlin usage` (resumen), `merlin optimize` (sugerencias).
- **Web**: pestaña Monitor (KPIs, composición del contexto, gasto por rol, sugerencias con "Aplicar y medir", lecciones activas).
- **Manolo**: reacciona a presupuesto, contexto alto y desperdicio; `/manolo ahorro` explica la mayor fuga de la sesión.
