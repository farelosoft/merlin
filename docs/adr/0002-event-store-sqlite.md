# ADR-0002: Event sourcing en un solo SQLite en modo WAL

- **Estado:** Aceptado (implementado en M1)
- **Fecha:** 2026-12-02
- **Decide:** Fabio
- **Relacionado:** `crates/merlin-store`, `design/architecture.md#4`

## Contexto

Necesitamos guardar todo lo que pasa en una sesión del agente para poder reanudarla, mostrarla en varias interfaces, auditarla y, más adelante, aprender de ella (lecciones, evals). Además merlin se instala en máquinas de desarrollo y no debe exigir servidores.

## Opciones

1. **Guardar el estado actual** (tablas de sesión y mensajes que se sobrescriben): simple, pero se pierde la historia.
2. **Event sourcing** (cada cosa que pasa es un evento que solo se agrega; el estado se reconstruye leyéndolos) **en SQLite WAL**: un archivo, sin servidor, lecturas concurrentes con la escritura.
3. **Event sourcing en Postgres o Kafka**: más potencia, pero exige infraestructura.

## Decisión

Opción 2. `~/.merlin/merlin.db` en modo WAL. Hay un solo hilo escritor y los lectores van aparte, sin tokio. Un evento se guarda **antes** de mostrarse (`Agent::emit`). Las salidas grandes de las tools van a `artifacts`, en trozos de 64 KB.

## Consecuencias

- Reanudar, reproducir y auditar salen "gratis": todo está en los eventos.
- Backup = copiar un archivo.
- Cada evento paga una escritura a disco. Se mide con `--example store` (#27 para el fsync en Linux).
- Migrar el formato de un evento exige versionarlo. Los enums son `#[non_exhaustive]` y los campos nuevos, opcionales.
