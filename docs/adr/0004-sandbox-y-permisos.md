# ADR-0004: Sandbox nativo por sistema operativo y permisos definidos por el puerto

- **Estado:** Aceptado (implementado en M1; segunda capa en Linux, #9)
- **Fecha:** 2026-12-03
- **Decide:** Fabio
- **Relacionado:** `crates/merlin-sandbox`, `crates/merlin-domain/src/permission.rs`, #9, #25

## Contexto

El agente ejecuta comandos que propone un modelo. Un prompt no es una barrera de seguridad: el modelo puede equivocarse o recibir instrucciones maliciosas desde un archivo o un issue.

## Opciones

1. **Confiar en el prompt** ("no borres nada fuera del repo"): no protege.
2. **Docker obligatorio**: aísla bien, pero en macOS exige una VM de al menos 4 GB.
3. **Sandbox nativo**: Seatbelt en macOS y bubblewrap en Linux (landlock y seccomp después).

## Decisión

Opción 3. El workspace se puede escribir y el resto queda en solo lectura. Hay una lista negra de secretos (`~/.ssh`, llaveros…) y `.git/hooks`, `.git/config` y `merlin.toml` son de solo lectura. Cada tool declara su clase (read, write, destructive), la política del repo decide si se permite, se niega o se pregunta, y el sandbox lo hace cumplir.

## Consecuencias

- La seguridad no depende de que el modelo obedezca.
- Hay costo por comando (~6 ms con `sandbox-exec`, #25), medido con `--example exec`.
- Docker queda como módulo opcional (v0.4), nunca como requisito.
- Sin red no quiere decir sin sockets propios: un proceso puede abrir sockets unix dentro del workspace y del temporal privado (los tests que levantan un servidor local, #223), pero no alcanzar los de fuera, como el de ssh-agent.
- Las herramientas que necesitan un servidor de fuera se apagan con variables fijas de cada `exec`: hoy `RUSTC_WRAPPER` y `CARGO_BUILD_RUSTC_WRAPPER` vacías, porque sccache habla por TCP local con su servidor (#221). Se compila sin caché dentro del sandbox; el comando puede pisarlas.
- Cada `exec` lleva `MERLIN_SANDBOX=1`. macOS no deja abrir un sandbox dentro de otro y dentro no hay red local, así que los tests que necesitan una de las dos (los del propio sandbox, git, Melba, los adaptadores HTTP) se saltan y lo dicen. Así `scripts/check.sh` corre entero dentro del sandbox (el `pre-push` de `pr.open`); en el CI y en una terminal esos tests corren completos.
