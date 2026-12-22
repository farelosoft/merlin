//! Persistencia de merlin sobre un solo archivo SQLite en modo WAL.
//!
//! - **Escrituras:** un hilo dueño de la conexión de escritura, alimentado por
//!   una cola acotada. Al haber un único escritor, `append` es atómico y los
//!   offsets no tienen huecos sin pelear por locks.
//! - **Lecturas:** hilos con conexiones de solo lectura; en WAL no bloquean al
//!   escritor ni lo esperan.
//! - **Async sin runtime:** los métodos encolan un trabajo y esperan la
//!   respuesta por un oneshot, así que nunca bloquean el hilo del llamador y el
//!   crate no depende de tokio.
//!
//! Si el llamador descarta el futuro de un `append` ya encolado, la escritura
//! se confirma igual: el evento queda en el store aunque nadie lea el offset.

mod error;
mod schema;
mod store;
mod tasks;
mod usage;

pub use store::{Monitor, SqliteStore};
pub use usage::{GroupBy, StepRow, UsageDb, UsageRow};
