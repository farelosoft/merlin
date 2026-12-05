//! Un solo daemon por directorio de merlin: `flock` exclusivo sobre
//! `merlind.lock`. El kernel lo suelta cuando el proceso muere, así que un
//! daemon caído nunca deja un lock pegado.

use anyhow::{Context, Result};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, Write};
use std::path::Path;

#[derive(Debug)]
pub enum Acquired {
    /// Mientras el `File` viva, nadie más toma el lock.
    Mine(File),
    /// Otro daemon lo tiene; su pid, si se pudo leer.
    Busy { pid: Option<u32> },
}

pub fn acquire(path: &Path) -> Result<Acquired> {
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .with_context(|| format!("abriendo {}", path.display()))?;
    match f.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            let mut s = String::new();
            let pid = f
                .read_to_string(&mut s)
                .ok()
                .and_then(|_| s.trim().parse().ok());
            return Ok(Acquired::Busy { pid });
        }
        Err(TryLockError::Error(e)) => {
            return Err(e).with_context(|| format!("tomando el lock {}", path.display()));
        }
    }
    // El pid es solo informativo (para el mensaje del segundo daemon).
    f.set_len(0)?;
    f.rewind()?;
    write!(f, "{}", std::process::id())?;
    Ok(Acquired::Mine(f))
}
