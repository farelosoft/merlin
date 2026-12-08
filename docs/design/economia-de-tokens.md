# Economía de tokens: gastar menos sin perder precisión

Documento vivo del Spike de economía de tokens (épica #32). Junta lo que se
sabe (papers, charlas, mediciones propias) sobre cuánto cuesta un agente de
código y dónde se puede ahorrar sin bajar la tasa de acierto. Las decisiones
salen en un ADR; esto es el material para tomarlas.

**Cómo alimentarlo:** cada fuente nueva entra en la [bitácora de
fuentes](#bitácora-de-fuentes) con fecha y nivel de evidencia. Si cambia una
conclusión, se corrige el resumen de arriba y se dice qué fuente la cambió.

## Niveles de evidencia

| Nivel | Qué es | Cómo usarlo |
| --- | --- | --- |
| **A** | Medido por nosotros en merlin (monitor #135, corpus #134) | Decide |
| **B** | Paper con experimento y método publicado (preprint o revisado) | Hipótesis fuerte: hay que repetirla en merlin |
| **C** | Charla o blog con cifras pero sin datos publicados | Idea a probar |
| **D** | Opinión o resumen de terceros | Contexto |

Todo lo de abajo es B, C o D hasta que lo midamos. De casi todos los papers
solo se leyeron el resumen y fragmentos: las cifras se confirman en el texto
completo antes de llevarlas a un ADR.

## Lo que creemos hoy (2026-12-08)

1. **El costo lo mandan los pasos, no el tamaño de cada respuesta.** Cada
   paso reenvía todo el contexto. En 600 trayectorias, el número de pasos
   explica el 84 % del costo y el tamaño medio de las observaciones el 4 %
   (TurnCost, B). Quitar un paso ahorra más que comprimir un texto.
2. **La caché cambia las cuentas.** Lo repetido cuesta de 10 a 50 veces
   menos si el comienzo del contexto no cambia. Quitar observaciones viejas
   ahorra 19–36 % sin caché, pero sube el costo 38–116 % con caché a un
   décimo del precio (Context Has a Price, B). En Copilot, la caché acierta un
   90 % dentro de un paso y un 55 % entre pasos; cambiar de modelo o compactar
   la invalida (Microsoft, B).
3. **Menos tokens no es menos costo.** Comprimir un 38 % las salidas de tools
   subió la factura un 6,8 %: el agente buscó y probó más (r = 0,15 entre
   tokens ahorrados y costo ahorrado). Techo de la compresión de lo visible:
   ~5 % del costo (Token Reduction Is Not Cost Reduction, B).
4. **El harness pesa más que el modelo.** La misma tarea costó de 5 a 30
   veces más por éxito según el harness, por el prefijo fijo y los pasos
   (Prompt-Induced Waste, B). Charlas de 2026 dicen lo mismo («The Harness Is
   the Agent», C).
5. **Cómo se pide la tarea cambia el razonamiento.** «Compara varios
   enfoques» lo multiplica 2,4–7,4× sin acertar más; «piensa a fondo»,
   1,6–2,2×. Una instrucción acotada (alcance, criterios de aceptación,
   condición de parada) es neutra en costo y puede reducirlo a la mitad
   (Prompt-Induced Waste, B).
6. **Esfuerzo por escalones, no fijo.** Empezar bajo y subir si falla igualó o
   mejoró el acierto y bajó el costo (Economía del esfuerzo, B). Un tope duro
   recorta 12× los tokens por tarea resuelta pero pierde 20 puntos de acierto;
   avisarle al modelo su presupuesto no hace nada más allá de un placebo
   (Does Your Agent Need to Know Its Budget?, B).
7. **La palabrería sobra, con límite.** Pedir respuestas ultra concisas ahorra
   38–63 % de tokens y cuesta 1,4–3,9 puntos de acierto (LLMThinkBench, B).
8. **Compactar poco y en momentos conocidos.** Resumir con un LLM no le ganó a
   ocultar observaciones viejas (Complexity Trap, B), y ambas rompen la caché.
   Limitar cada salida de tool a un tamaño fijo **desde que entra** bajó un
   38 % el costo por paso sin perder memoria (Bouchard, C).
9. **Contexto acotado por tarea.** Separar el estado persistente (sesión,
   índices) del contexto de cada paso, y que los subagentes se pasen
   resultados tipados y cortos en vez de la transcripción entera (Dixit, C).

### Ideas cercanas (no son de costo directo)

- **Las instrucciones en prosa se pudren; las trazas y los ejemplos son la
  fuente.** Los prompts, skills y memorias se degradan al cambiar el modelo y
  al acumular casos límite. Conviene guardar la retroalimentación y las trazas
  como código fuente, y compilar con ellas flujos por tarea; donde se pueda,
  código en vez de instrucciones (Breunig, C). Para merlin: el event store ya
  guarda las trazas; lo determinista va al harness (menos pasos, punto 1), y
  las lecciones del perfil deberían poder reconstruirse desde las trazas, no
  solo vivir como texto.

## Comparación con Strands (AWS), 2026-12-08

Strands es un harness open source (Python, TS y Rust) con defaults
«medidos». Leímos su documentación y dos posts con datos (nivel B, pero
escritos por el mismo equipo que hace el harness: posible sesgo).

**Lo que ya hacemos igual:** prefijo estable con punto de caché después del
system y la guía; salidas grandes de tools guardadas aparte y un handle
para pedirlas (`artifact.read`, su `retrieve_context`); tools en paralelo
dentro de un paso; tope de pasos; cancelación en cualquier punto; sesiones
que se retoman.

**Lo que hacemos mejor:** la clase de permiso la aplican el puerto y el
sandbox (Strands no trae aprobaciones por defecto y su `shell` corre en el
host); event store con replay; presupuestos de rendimiento en el CI; Melba.

**Lo que nos falta, por impacto esperado:**

| Idea de Strands | Qué es | Para merlin |
| --- | --- | --- |
| Caché «auto» por proveedor | Cache points en Anthropic/Bedrock, clave por sesión en OpenAI, implícita en Google; el contexto que cambia por paso va **después** del punto de caché | Nosotros marcamos el punto, pero Gemini dio 0 %: falta verificar el mínimo de tokens de la caché implícita o usar `cachedContent`, y revisar que nada variable quede antes del corte |
| Programmatic tool calling | El modelo escribe un script que llama a las tools como funciones; solo lo que imprime vuelve al contexto, con tope | Ataca la palanca 1 (pasos) y la 3 (observaciones). Tenemos sandbox; haría falta un intérprete aislado. Candidato a ADR |
| Subagentes con contexto propio | Cada subagente empieza limpio y solo devuelve su respuesta final; profundidad máxima 2 | Melba ya trabaja así; falta como tool general (investigar, leer mucho) |
| Esfuerzo `auto` | El harness decide el razonamiento | Hoy fijamos `thinking_level` por presupuesto; encaja con la palanca 5 (escalones) |
| Optimizar el harness con evals | Busca prompts, descripciones de tools y ajustes (umbral de compactación, esfuerzo, caché) contra tareas propias, con train/validación/test, ranking bayesiano y restricciones (`tokens ≤ N`, `acierto ≥ 0,9`); entrega un diff que la persona aplica | Encaja con «trazas como fuente» (Breunig) y con el corpus #134 + monitor. Telecom: 60 % → 99 % de acierto con 16 % menos tokens; Terminal-Bench: −71 % tokens con acierto a ≤ 5 puntos (Haiku 5.5). Para v0.2 o después |

**Lo que dicen sus datos (94 000 corridas, 8 benchmarks, 6 harnesses):**
con el mismo modelo, cambiar de harness cambió el costo por tarea entre 2,1×
y 3,1× con diferencias de acierto de 3 a 5 puntos; Claude Code fue el más
caro con modelos de Anthropic (~1,57 US$ frente a ~0,74 US$ por tarea). Más
tokens no dio más acierto. OpenCode usó menos tokens que Strands pero costó
más: tokens y costo se miden por separado. Lo atribuyen sobre todo al
offloading de salidas de tools, pero **no aislaron cada decisión**; el costo
de su propio harness es estimado, no facturado.

## Mediciones propias (nivel A)

### 2026-12-08 · Línea base con lo que hay en `~/.merlin/merlin.db`

El corpus (#134) no se pudo correr: Gemini estuvo sin cuota todo el día.
Lo único medido son las sesiones viejas del `merlin.db` local (anterior al
monitor, pero cada `ModelResponded` ya guarda su `usage`): 8 sesiones,
**9 llamadas al modelo** y solo una tarea real de varios pasos. Es nivel A
pero con una muestra mínima: sirve para orientar, no para decidir.

Modelo: `gemini-4-hydrogen`. Tokens según `usageMetadata` de Gemini
(`output` = respuesta + razonamiento).

| Sesión | Pasos | Prompt del paso 1 | Entrada sin caché | Leído de caché | Salida | % caché |
| --- | --- | --- | --- | --- | --- | --- |
| `01M94A626J` (entender un `index.html` de 1 200 líneas) | 7 | 951 | 51 077 | 43 266 | 2 804 | **45,9 %** |
| `01M94AWQ7Z` (pregunta corta sobre un repo) | 2 | 990 | 2 203 | 0 | 325 | 0 % |

Paso a paso de la sesión larga:

| Paso | Qué pidió el modelo | Prompt total | De caché | Lo que agregó el paso anterior |
| --- | --- | --- | --- | --- |
| 1 | `glob **/*` | 951 | 0 | — (prefijo fijo + pedido) |
| 2 | `fs.read index.html` 1–400 | 1 008 | 0 | +57 (lista de archivos) |
| 3 | `fs.read` 401–800 | 7 969 | 0 | +6 961 (primer trozo) |
| 4 | `fs.read` 711–1 210 | 14 769 | 0 | +6 800 (segundo trozo) |
| 5 | `fs.read` 1 018–1 217 | 21 078 | 0 | +6 309 (tercer trozo) |
| 6 | `shell ls; unzip -l` | 24 239 | 21 076 | +3 161 (cuarto trozo) |
| 7 | respuesta final | 24 329 | 22 190 | +90 |

**Lo que dice:**

1. **La caché de Gemini sí funciona; el «0 %» venía de sesiones cortas.**
   El prefijo de merlin es estable (system armado una vez por sesión, tools
   en un `Vec` fijo, nada con la hora): cuando el prompt creció, Gemini
   cacheó casi todo el paso anterior (21 076 de 21 078). Lo que no se
   cacheó fueron los pasos 1–2 (~1 000 tokens, probablemente bajo el
   mínimo de la caché implícita) y los pasos 3–5, que sí eran largos: la
   caché implícita es «mejor esfuerzo» y no siempre acierta. La pregunta ya
   no es «por qué 0 %» sino «cuánto más daría `cachedContent` explícito
   frente a la implícita», y eso solo se responde con el corpus.
2. **El prefijo fijo es chico: ~950 tokens** (system + guía + tools +
   pedido). En la sesión larga es ~7 % de la entrada. No es la palanca.
3. **Casi toda la entrada son salidas de tools reenviadas: ~92 %.** Cuatro
   trozos de `fs.read` (≈ 23 000 tokens) se reenviaron en cada paso
   siguiente: ≈ 87 000 de los 94 343 tokens de prompt de la sesión. La
   narración del modelo pesa ~0 (pidió tools sin texto).
4. **La paginación costó pasos.** La descripción de `fs.read` dice «usa
   offset y limit para archivos largos» y el modelo leyó en 4 trozos (y
   repitió líneas: 711–800 y 1 018–1 210 se leyeron dos veces). Leer el
   archivo en un paso habría dado ~5 pasos en vez de 7 y ~74 000 tokens de
   prompt en vez de ~94 000 (−21 %, sin contar caché). Coincide con TurnCost:
   **quitar pasos rinde más que acortar salidas**.
5. **La salida es poco y sale al final:** 2 804 tokens, 2 493 de ellos en la
   respuesta final (con razonamiento).

**Siguiente:** correr el corpus (#134) cuando vuelva la cuota (en la sesión
del 2026-12-08 a las 14:22 Gemini pidió esperar ~12,7 h) y repetir esta
tabla con 12 corridas; con eso, probar la descripción de `fs.read` (palanca 2)
y `cachedContent` (palanca 1), una a la vez.

## Lo que significa para merlin (hipótesis, por impacto esperado)

| # | Palanca | Ya existe o está en el backlog | Cómo se mide |
| --- | --- | --- | --- |
| 1 | Prefijo estable y caché encendida (system, tools en orden fijo, nada que cambie por paso) | Prefijo ya estable; la caché implícita de Gemini dio 46 % en la única tarea larga y 0 % en las cortas (ver [mediciones](#mediciones-propias-nivel-a)) | `cache_read` / entrada en `usage_events` |
| 2 | Menos pasos: lo determinista lo hace el harness; tools que resuelven en un paso; tools en paralelo | ADR-0021 (commit, push, CI sin modelo); #103–#107 | Pasos por tarea resuelta |
| 3 | Tope fijo a cada salida de tool al entrar; el editor no devuelve el archivo entero | #71/#72, salidas por handle | Tokens de observación por paso |
| 4 | Instrucción acotada: alcance, criterios, condición de parada | Las HU ya traen criterios | Tokens de razonamiento por tarea |
| 5 | Esfuerzo por escalones: bajo por defecto, más al planear o al fallar | — | Costo y acierto en el corpus |
| 6 | El resumen final lo arma el harness con los eventos | — | Tokens de salida del último paso |
| 7 | Compactación rara y en momentos conocidos | #14 | Costo antes y después, con caché |
| 8 | Cambiar de proveedor invalida la caché: medir antes de activarlo | #150 | Costo de la sesión con y sin cambio |

**Lo que no haríamos:** comprimir el código con otro modelo (en código un
carácter importa) ni recortar el razonamiento a ciegas.

**Métrica de referencia:** costo por tarea resuelta, con la caché incluida,
sobre el corpus (#134) y sesiones reales. Un cambio entra solo si la baja sin
bajar la tasa de acierto.

## Preguntas abiertas

- ¿Cuánto de nuestra entrada es salida de tools, narración del modelo y
  prefijo fijo? Primera respuesta con una sola tarea: ~92 % tools, ~7 %
  prefijo, ~0 % narración. Falta confirmarlo con el corpus.
- ¿Cuánto más ahorra `cachedContent` explícito frente a la caché implícita
  de Gemini (46 % en la única tarea larga medida)?
- ¿Leer un archivo entero en un paso (en vez de paginar) baja el costo por
  tarea sin bajar el acierto? ¿Hasta qué tamaño?
- ¿Recortar la narración al entrar al historial cambia el acierto?
- ¿Qué tope por salida de tool es el bueno para nuestras tools?
- ¿Cuántos pasos ahorran `code.outline` y `code.symbol` en el corpus?
- ¿Cómo sale merlin en las seis dimensiones de un harness serio (contexto,
  orquestación de tools, latencia, costo por tarea, fiabilidad,
  observabilidad; Chambers, C) frente a otro harness open source con
  benchmarks publicados (Strands, `pi`)?

## Bitácora de fuentes

| Fecha | Fuente | Tipo | Nivel | Qué aporta |
| --- | --- | --- | --- | --- |
| 2026-12-08 | [TurnCost: Turns, Not Observations](https://arxiv.org/pdf/2610.15093) (Penn State, POVC 2026) | Paper | B | Pasos = 84 % de la varianza del costo; 98,6 % de la entrada sale de caché; el editor genera las observaciones más grandes |
| 2026-12-08 | [Context Has a Price](https://arxiv.org/html/2611.22238) (Huawei) | Paper | B | Agregar o quitar contexto bajo caché; quitar observaciones encarece con caché barata |
| 2026-12-08 | [Token Reduction Is Not Cost Reduction](https://arxiv.org/html/2607.12161v5) (PointFive) | Paper | B | −38 % tokens de tools, +6,8 % costo; métrica: costo por éxito |
| 2026-12-08 | [Prompt-Induced Waste in Coding Agents](https://arxiv.org/abs/2608.01347) (PointFive) | Paper | B | Harness 5–30×; frases que inflan el razonamiento; instrucción acotada |
| 2026-12-08 | [What Effort Level Should I Choose?](https://arxiv.org/pdf/2610.34491) | Paper | B | Esfuerzo por escalones |
| 2026-12-08 | [Does Your Agent Need to Know Its Budget?](https://arxiv.org/abs/2611.21614) | Paper | B | Tope duro: −20 pts de acierto; avisar el presupuesto = placebo |
| 2026-12-08 | [LLMThinkBench](https://aclanthology.org/2026.findings-acl.1285.pdf) (ACL 2026 Findings) | Paper | B | Concisión: −38–63 % tokens, −1,4–3,9 pts |
| 2026-12-08 | [The Complexity Trap](https://arxiv.org/pdf/2508.21433) (JetBrains, NeurIPS DL4Code 2025) | Paper | B | Ocultar observaciones ≈ resumir con LLM, a la mitad del costo |
| 2026-12-08 | [Beyond Token Savings](https://arxiv.org/html/2609.32961) | Paper | B | 35 000 corridas: cada política de compresión cambia costo y qué tareas se resuelven |
| 2026-12-08 | [TokenPilot](https://arxiv.org/abs/2606.17016) | Paper | B | Compactar sin invalidar la caché: estabilizar el prefijo al entrar |
| 2026-12-08 | [Agentic Coding in the Wild](https://www.microsoft.com/en-us/research/publication/agentic-coding-in-the-wild-characterizing-github-copilot-at-production-scale/) (Microsoft, Copilot) | Paper | B | Caché 90 % dentro de un paso, 55 % entre pasos; compactar y cambiar de modelo la rompen |
| 2026-12-08 | [How Do AI Agents Spend Your Money?](https://arxiv.org/html/2604.22750v2) | Paper | B | La entrada domina el costo; las salidas de tools son lo que más entra |
| 2026-12-08 | [Context Engineering in 2026](https://www.louisbouchard.ai/context-engineering-2026/) (Bouchard, AI Engineer World's Fair) | Blog/taller | C | Sin compactar ganó; tope fijo por salida de tool −38 % por paso |
| 2026-12-08 | [We Cut 94% of Our AI Coding Tokens With a Local Code Index](https://speakerdeck.com/rajkumarsakthi/ai-engineer-worlds-fair-2026-we-cut-94-percent-of-our-ai-coding-tokens-with-a-local-code-index) (AI Engineer World's Fair) | Charla | C | Índice local de código: 45 000 → 5 000 tokens por consulta |
| 2026-12-08 | [The Elephant and the Goldfish](https://webdirections.org/ai-engineer/speakers/tanya-dixit/?schedule_view=list&schedule_compact=0) (Tanya Dixit, Google; AI Engineer Sydney, 7 dic 2026) | Charla (solo resumen) | C | Estado persistente separado del contexto por tarea; subagentes con salidas tipadas de < 500 tokens; poda antes de tokenizar (−40–70 % de RAG); jueces con rúbricas en modelos ligeros. Promete «−70 %» sin datos en la página |
| 2026-12-08 | [Prompts Rot. Keep the Source.](https://webdirections.org/ai-engineer/speakers/drew-breunig/?schedule_view=list&schedule_compact=0) (Drew Breunig, Cmpnd/DSPy; AI Engineer Sydney, 7 dic 2026, keynote) | Charla (solo resumen) | C | Prompts, skills y memorias se pudren; guardar trazas y ejemplos como fuente y compilarlos en flujos por tarea; código en vez de prosa. Sin cifras. Más en [dbreunig.com](https://dbreunig.com) |
| 2026-12-08 | [The Harness Is the Agent](https://webdirections.org/ai-engineer/speakers/mike-chambers/?schedule_view=list&schedule_compact=0) (Mike Chambers, AWS, Strands Agents; AI Engineer Sydney, 7 dic 2026, keynote) | Charla (solo resumen) | C | El harness convierte el modelo en agente y es donde está la diferencia. Lo que separa un harness serio de un «toy loop»: manejo de contexto, orquestación de tools, latencia, **costo por tarea**, fiabilidad y observabilidad. Promete benchmarks del harness open source Strands; la página no los trae. Más en [blog.mikegchambers.com](https://blog.mikegchambers.com) |
| 2026-12-08 | [Strands Agents: harness](https://strandsagents.com/docs/user-guide/harness/) (docs: contexto y caché, programmatic tool calling, subagentes, interventions, sesiones, loop) | Documentación | C | Defaults: caché `auto`, offloading con `retrieve_context`, scripts que llaman tools, subagentes aislados, esfuerzo `auto`, sin aprobaciones por defecto. Sin cifras |
| 2026-12-08 | [We ran 94,000 trials to measure the cost of harness choice](https://strandsagents.com/blog/we-ran-94000-trials-to-measure-the-cost-of-harness-choice/) (Strands, 13 oct 2026) | Estudio del fabricante | B | Harness = 2,1–3,1× de costo con acierto parecido; no aísla decisiones; costo estimado |
| 2026-12-08 | [From 60% to 99% task success: harness optimization in Strands Evals](https://strandsagents.com/blog/introducing-harness-optimization-strands-evals/) (Strands, 30 nov 2026) | Estudio del fabricante | B | Optimizar prompts, tools y ajustes con evals propias: 60 → 99 % (telecom, −16 % tokens), −71 % tokens (Terminal-Bench) |
| 2026-12-08 | [Programa de AI Engineer Sydney 2026](https://webdirections.org/ai-engineer/schedule/) | Programa | C/D | Ver [charlas a seguir](#charlas-a-seguir) |
| 2026-12-08 | [OpenRouter: Is Jevons Paradox holding?](https://openrouter.ai/blog/insights/is-jevons-paradox-holding), [Axios](https://axios.com/2026/10/22/ai-token-prices-demand) | Datos de mercado | D | Precio por token −83 % en 2026; tokens ×44, gasto ×7,6; gasto plano desde octubre |

### Charlas a seguir

Del programa de AI Engineer Sydney 2026 (7–9 dic). Solo hay títulos y
resúmenes: buscar video, slides o post de cada una.

| Charla | Ponente | Por qué |
| --- | --- | --- |
| Prompts Rot. Keep the Source. | Drew Breunig (Cmpnd, DSPy) | Trazas como fuente en vez de prompts que se pudren; editor de *The Context Engineering Handbook* (O'Reilly) |
| The Harness Is the Agent | Mike Chambers (AWS, Strands Agents) | El harness como palanca principal; buscar sus benchmarks de Strands (costo por tarea, latencia) para compararnos |
| The Elephant and the Goldfish | Tanya Dixit (Google) | Arquitectura para −70 % de tokens |
| Token usage is the new lines of code | Fawaz Ahmad (Canva) | Por qué contar tokens no mide si el trabajo sirve |
| Your spaghetti code has an invoice now | Artem Yakimenko (Culture Amp) | La complejidad del código sube la factura del agente |
| Tools Before Autonomy: 800,000 Tool Calls | Dean Soste (Canva) | Evals desde fallos reales de tools |
| Less is More: Optimising Search for Agents | Ryan Ahern (Exa) | Menos resultados = más acierto y menos costo |
| We Deleted Most of Our Agents | Khang Nguyen Hoang (Hello Clever) | Menos agentes, más rápido y barato |
| Does This Agent Make My Context Look Big? | Hamish Songsmith (SQC) | Dimensionar según el contexto |
| Running AI Coding Agents at Scale | Anthony Ivan (Databricks) | Control de costo de agentes de código |
| We Replaced Our AI Framework in Two Weeks | John Law (Accesso) | Cambiaron por checkpoints de caché más finos |
| Building Agentic Memory for an AI SOC | Mukesh Singh (Atlassian) | Por qué la caché semántica falló |
| Local AI and the End of the Cloud Default | Lukas Wesemann (Base Compute) | Agentes 24/7 y costo en la nube |

El último cuarto del programa no se pudo leer: puede faltar alguna charla.
