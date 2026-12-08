# Documentación de merlin

Mapa de qué documento responde qué pregunta. Si dos documentos se contradicen, manda el de más arriba en esta lista.

| Pregunta | Documento | Tipo |
| --- | --- | --- |
| ¿Qué entra en la versión actual y cuándo está lista? | [`mvp-v0.1.md`](mvp-v0.1.md) | Alcance (MVP) |
| ¿Por qué se decidió X? ¿Qué alternativas hubo? | [`adr/`](adr/README.md) | ADR |
| ¿Cómo están armadas las piezas y cómo hablan entre sí? | [`hld.md`](hld.md) | HLD con diagramas |
| Registro rápido de decisiones (una línea cada una) | [`decisions.md`](decisions.md) | Bitácora |
| ¿Qué dolores reales de los devs ataca merlin? | [`design/pains-and-opportunities.md`](design/pains-and-opportunities.md) | Spike |
| ¿Cómo se usa merlin? | [`guia/`](guia/) | Guía de uso |
| ¿Cómo gastar menos tokens sin perder precisión? | [`design/economia-de-tokens.md`](design/economia-de-tokens.md) | Spike #178 (documento vivo) |
| Visión a largo plazo de cada tema | [`design/`](design/) | Diseño exploratorio |

## Glosario corto

- **ADR** (Architecture Decision Record): una página por decisión difícil de revertir. Cuenta el contexto, las opciones que se evaluaron, la elegida y lo que cuesta. No se borra: si cambia la decisión, se escribe otro ADR que lo reemplaza.
- **HLD** (High Level Design): la vista desde arriba del sistema, con sus piezas, responsabilidades, cómo se conectan y por dónde pasan los datos. No baja al detalle de funciones (eso sería un LLD, *Low Level Design*).
- **C4**: una convención para dibujar arquitectura en niveles de zoom: 1 contexto (el sistema y quién lo usa), 2 contenedores (procesos y almacenes), 3 componentes (módulos dentro de un proceso), 4 código. El HLD usa los niveles 1 a 3.
- **Diagrama de secuencia**: muestra quién le habla a quién, y en qué orden, durante un caso concreto (por ejemplo, un turno del agente).
- **Spike**: una investigación con tiempo acotado para reducir incertidumbre antes de decidir. Termina en hallazgos, no en código de producción.
- **HU** (historia de usuario): un cambio que le da valor a alguien, con criterios de aceptación verificables.
- **Definition of Ready (DoR)**: lo que tiene que existir antes de empezar a construir una HU. Ver [ADR-0010](adr/0010-puerta-de-preparacion.md).

## Cómo se mantiene

- Toda decisión que cueste caro revertir pasa por un ADR **antes** de implementarse. El PR que la implementa enlaza el ADR.
- Cuando cambia la forma del sistema (un proceso nuevo, un puerto nuevo, un flujo nuevo), el mismo PR actualiza `hld.md`.
- Los diagramas son Mermaid dentro del Markdown: GitHub los dibuja y se versionan con el código.
- El Markdown es la fuente de verdad. En v0.2 la web de merlin lo mostrará como sala de diseño ([ADR-0014](adr/0014-sala-de-diseno-web.md)).
