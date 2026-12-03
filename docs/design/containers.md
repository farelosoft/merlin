# merlin — Módulo `containers` (manipular Docker)

Módulo opcional (toggle en el panel). Se activa solo si detecta un engine; si no hay, no cuesta nada.

## 1. Adaptador
- Puerto `ContainerRuntime` (trait) en `app`; adaptador nativo con **`bollard`** (cliente async de la Engine API sobre socket unix/npipe/TCP).
- Mismo adaptador para **Docker, Podman (API compatible), OrbStack y Colima**: detección por `DOCKER_HOST`, contexto de docker y sockets conocidos.
- Compose: `docker compose` como proceso (con `--format json` para parsear), porque la Engine API no implementa compose. Envuelto en una tool tipada.
- Streams (logs, exec, build, stats) como `Stream` async con `CancellationToken`: cancelar la fase mata el exec y cierra el stream.

## 2. Tools para el modelo (pocas, tipadas, baratas en tokens)
| Tool | Clase | Salida al modelo |
|---|---|---|
| `docker.ps` | read | solo contenedores del proyecto: nombre, imagen, estado, health, puertos |
| `docker.inspect` | read | resumen (env sin secretos, mounts, red, healthcheck, límites) |
| `docker.logs` | read | `tail`/`since`/`grep`; resumen + handle al log completo |
| `docker.stats` | read | snapshot CPU/mem/red por contenedor (Melba load) |
| `docker.compose` | write | `up --wait` / `restart` / `ps` del compose del proyecto; espera healthchecks, no polling |
| `docker.exec` | write | correr comando en un contenedor (tests, migraciones); salida head+tail + handle |
| `docker.cp` | write | solo hacia `/tmp/merlin/` del contenedor (PoC de Melba) |
| `docker.build` | write | progreso agregado; al modelo solo llegan errores |
| `docker.down` / `rm` / `prune` | destructive | solo recursos del proyecto/merlin; volúmenes con datos → siempre humano |

## 3. Seguridad (el socket de Docker equivale a root en el host)
- **Alcance por etiquetas**: todo lo que merlin crea lleva `merlin.session`, `merlin.item`, `merlin.ephemeral`. El adaptador **rechaza** operar sobre recursos sin etiqueta o de otro proyecto (filtro por `com.docker.compose.project` permitido en `merlin.toml`).
- **Políticas denegadas por defecto**: `--privileged`, `--pid=host`, `--network=host`, mounts del host fuera del workspace, montar el propio socket de Docker, capabilities extra. Habilitables solo por config explícita del repo.
- **Clases de permiso** read/write/destructive → las decide la `PermissionPolicy` según el nivel de autonomía; `down -v`, borrar volúmenes no efímeros y `prune` global nunca son automáticos.
- **Egress**: el load tester de Melba solo alcanza `allowed_targets` (aplicado por red del contenedor/sandbox, no por prompt).
- **Secretos**: `inspect` y `logs` pasan por un redactor (patrones de tokens/keys) antes de llegar al contexto o a la DB.
- **Limpieza garantizada**: al cerrar sesión o abortar, se eliminan solo los recursos `merlin.ephemeral=true` de esa sesión (`Drop` + barrido al arrancar por si hubo crash).

## 4. Integración con el resto
- **Bob / H1**: levantar el entorno es determinista (`compose up --wait` con timeout); si falla tras un intento de remedio → H1 sin gastar turnos del modelo.
- **Perfiles por stack**: comandos que corren en contenedor:
  ```toml
  [profiles.backend.commands]
  test   = { container = "backend", cmd = "pytest {target} -q" }
  verify = [{ container = "backend", cmd = "ruff check ." }, { container = "backend", cmd = "mypy ." }]
  ```
- **Melba**: PoC copiados a `/tmp/merlin/` del contenedor; `stats` para el load tester; stack de prueba efímero por corrida.
- **Sandbox**: Docker como backend opcional de aislamiento para los comandos del agente (incluido soporte de `devcontainer.json`); en Linux el default sigue siendo bubblewrap/landlock por costo.
- **Monitor**: duración de builds, arranques fallidos, tiempo de `compose up` → detectores (p. ej. "la imagen se reconstruye en cada corrida: falta caché de capas").
- **Manolo**: estado "trabajando" mientras levanta contenedores; "preocupada" si un healthcheck falla.

## 5. Rendimiento
- Una sola conexión `bollard` compartida (`Arc`), multiplexada.
- Logs y stats consumidos en streaming con buffers acotados (ring buffer), nunca cargados completos en memoria.
- Esperas por eventos de la API (`/events`, healthcheck) en lugar de sondeos con sleep.
