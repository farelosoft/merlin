# ADR-0010: Sin artefactos de diseño no se construye (puerta de preparación)

- **Estado:** Propuesto
- **Fecha:** 2026-12-05
- **Decide:** Fabio
- **Relacionado:** ADR-0007, ADR-0009, ADR-0011, `design/architecture.md#6` (SDD → BDD → TDD), `design/bob.md`

## Contexto

El valor de trabajar humano + IA está en la etapa de definir y diseñar: ahí el humano pone criterio y el agente aporta velocidad para investigar y redactar. Si se salta esa etapa, el agente implementa algo plausible que no es lo que se necesitaba, y nadie puede revisar las decisiones porque no quedaron escritas.

Hoy nada lo impide: `merlin run "..."` empieza a escribir código de inmediato.

## Opciones

1. **Recomendarlo en el prompt** ("primero diseña"): el modelo lo puede ignorar y no hay forma de verificarlo.
2. **Puerta en el harness**: una tarea no pasa a construcción si no existen los artefactos que exige el proyecto, aprobados por un humano.
3. **Puerta rígida igual para todo**: hasta un typo necesitaría ADR. Genera fricción y la gente la evita.

## Decisión (propuesta)

Opción 2, proporcional al tamaño del cambio. Es determinista ("lo verificable lo hace el harness"):

**Fases de una tarea:** Definir → Diseñar → Construir → Verificar → Entregar. La puerta está entre **Diseñar** y **Construir**. Antes de ella, el agente solo puede leer, investigar y escribir en `docs/`: la política de permisos lo hace cumplir.

**Qué se exige**, según el tipo de tarea que define el perfil del proyecto (ADR-0011):

| Tipo de tarea | Criterios de aceptación | ADR | HLD / diagrama |
| --- | --- | --- | --- |
| Corrección chica | sí | no | no |
| Feature dentro de un módulo | sí | si hay una decisión difícil de revertir | no |
| Feature que cruza módulos o integra un servicio | sí | sí | sí, actualizar el HLD |
| Spike | pregunta y criterio de cierre | no (sale *un* ADR al terminar, si aplica) | no |

**Qué verifica el harness**: que el archivo exista y que tenga las secciones obligatorias (contexto, opciones, decisión…). La calidad del contenido **no** la juzga el harness, sino el humano al aprobar.

**Quién hace qué**: el agente redacta un borrador de criterios, ADR y diagrama. El humano los revisa, los corrige y los aprueba. La aprobación queda como evento, con fecha y autor.

**Escape**: el humano puede saltar la puerta de forma explícita. Queda registrado como evento con el motivo y se ve en el PR.

## Consecuencias

- Las decisiones quedan escritas y versionadas junto al código.
- Esos artefactos son la sección 4 del context pack (ADR-0007): ayudan a todos los agentes que trabajen después en la tarea.
- Las tareas grandes tardan más en arrancar, a cambio de menos retrabajo. Habrá que medirlo con tareas reales.
- Los tipos de tarea y sus exigencias se configuran por proyecto, no en el código de merlin.
- Verificación: en un repo real, contar cuántas tareas con puerta necesitan rehacer la implementación frente a las que no la tienen.

## Preguntas abiertas

1. ¿Quién clasifica el tipo de tarea: el humano al crearla, o el agente propone y el humano confirma?
2. ¿Dónde viven los artefactos de una HU: `docs/adr/` del repo del proyecto, una carpeta por HU, o el issue tracker?
3. ¿El escape se permite siempre o el proyecto puede prohibirlo?
