//! Sandbox nativo de merlin: Seatbelt (`sandbox-exec`) en macOS y bubblewrap
//! en Linux, detrás del puerto [`merlin_ports::Sandbox`].
//!
//! Qué garantiza `exec`:
//! - **Escritura:** solo el workspace y un temporal privado. Dentro del
//!   workspace, las rutas protegidas (`.git/hooks`, `.git/config`,
//!   `merlin.toml`) son de solo lectura: un hook o un `core.fsmonitor`
//!   ejecutaría código fuera del sandbox, y `merlin.toml` es la política de
//!   permisos del propio agente.
//! - **Lectura:** todo, salvo una lista negra de secretos (`~/.ssh`, `~/.aws`…).
//! - **Sockets locales:** en macOS, ni con red completa se alcanzan sockets
//!   unix fuera del workspace. En Linux se ocultan `/tmp`, `/run` y la lista
//!   negra (ssh-agent, gpg-agent, docker.sock), pero un socket en otra ruta
//!   sigue alcanzable: bubblewrap no filtra `connect()`; lo cierra seccomp (#9).
//! - **Red:** ninguna o completa. `NetworkAccess::Hosts` se rechaza hasta que
//!   exista un proxy que filtre por host.
//! - **Entorno:** limpio; no se heredan variables (ni secretos) del daemon.
//! - **Procesos:** cada comando corre en su propio grupo, que se mata entero al
//!   vencer el timeout o si el llamador descarta el futuro.
//!
//! Limitación conocida en Linux: bubblewrap solo puede proteger rutas que ya
//! existen. Si `merlin.toml` no existe, un comando podría crearlo; quien lo
//! cargue debe tratarlo como no confiable. `resolve(…, Write)` sí lo rechaza
//! siempre.

// Los generadores de argumentos son puros: se compilan y prueban en ambas
// plataformas aunque solo uno se use en cada una.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod bwrap;
mod config;
mod exec;
mod native;
mod paths;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod seatbelt;

pub use config::SandboxConfig;
pub use native::NativeSandbox;
