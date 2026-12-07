//! `merlin-melba`: Melba v0, la revisora adversarial (ADR-0018).
//!
//! Melba revisa el cambio de la rama en una sesión aislada y de solo lectura.
//! Lo determinista lo hace el harness, aquí:
//! - [`package`]: el **paquete de revisión** (diff, base, huella, omitidos),
//!   armado de forma pura sobre lo que devuelve [`ChangeSource`].
//! - [`review`]: validación de cada hallazgo y veredicto por regla.
//! - [`tools`]: `melba.report` y `melba.done`, sobre la revisión compartida.
//! - [`context`]: instrucciones y primer mensaje de la revisión.
//!
//! No conoce SQLite ni el socket: el daemon lo conecta.

pub mod context;
mod diff;
pub mod package;
pub mod review;
pub mod tools;

pub use diff::{FileStatus, Hunk};
pub use package::{
    FileChange, Fingerprint, OmitReason, Omitted, PackageOptions, Prepared, ReviewPackage, build,
};

pub use context::{INSTRUCTIONS, prompt};
pub use review::{Outcome, Report, Review};
pub use tools::{MelbaTool, MelbaToolKind, SessionTool, review_tools};

use merlin_ports::{ArtifactStore, ChangeRequest, ChangeSource, PortError};

/// Tipo del artifact con el diff completo de una revisión grande.
pub const DIFF_ARTIFACT_KIND: &str = "melba.diff";

/// Pide la foto del cambio, arma el paquete y, si el diff es grande, guarda el
/// completo como artifact para que Melba lo lea por tramos.
pub async fn prepare<C: ChangeSource, A: ArtifactStore>(
    changes: &C,
    artifacts: &A,
    req: &ChangeRequest,
    opts: PackageOptions,
) -> Result<Prepared, PortError> {
    let snap = changes.snapshot(req).await?;
    let mut prepared = build(&snap, opts);
    if let Prepared::Ready(p) = &mut prepared
        && p.large
    {
        let id = artifacts
            .put(DIFF_ARTIFACT_KIND, p.diff.clone().into_bytes())
            .await?;
        p.artifact = Some(id);
    }
    Ok(prepared)
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_ports::fakes::{FakeChangeSource, MemArtifactStore};
    use pollster::block_on;

    #[test]
    fn diff_grande_queda_como_artifact_y_el_chico_no() {
        let body: String = (0..2000).map(|i| format!("+l{i}\n")).collect();
        let src = FakeChangeSource::with_diff(&format!(
            "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1,2000 @@\n{body}"
        ));
        let arts = MemArtifactStore::default();
        let req = ChangeRequest::new(None, None);
        let small = PackageOptions {
            window_tokens: 8_000,
        };
        let p = match block_on(prepare(&src, &arts, &req, small)).expect("prepare") {
            Prepared::Ready(p) => Some(p),
            Prepared::NoChanges { .. } => None,
        }
        .expect("cambios");
        let id = p.artifact.clone().expect("artifact");
        let chunk = block_on(arts.get(&id, 0, usize::MAX)).expect("get");
        assert_eq!(chunk.bytes, p.diff.as_bytes());

        let big = PackageOptions {
            window_tokens: 1_000_000,
        };
        let p = match block_on(prepare(&src, &arts, &req, big)).expect("prepare") {
            Prepared::Ready(p) => Some(p),
            Prepared::NoChanges { .. } => None,
        }
        .expect("cambios");
        assert_eq!(p.artifact, None);
    }

    #[test]
    fn errores_del_puerto_pasan_tal_cual() {
        let mut src = FakeChangeSource::with_diff("");
        src.branches.clear();
        let err = block_on(prepare(
            &src,
            &MemArtifactStore::default(),
            &ChangeRequest::new(None, None),
            PackageOptions {
                window_tokens: 8_000,
            },
        ));
        assert!(matches!(err, Err(PortError::NotFound(m)) if m.contains("--base")));
    }
}
