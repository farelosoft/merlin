//! Tools que entienden el código (ADR-0017) sobre `merlin-code`.

use crate::args::OutlineArgs;
use crate::output::{blocking, finish, tool_error};
use merlin_code::OutlineCache;
use merlin_ports::{Access, ArtifactStore, PortError, Sandbox, ToolContext, ToolOutput};
use std::sync::LazyLock;

/// Una sola caché por proceso: el daemon la comparte entre sesiones y el
/// tope de memoria es global.
static CACHE: LazyLock<OutlineCache> = LazyLock::new(OutlineCache::default);

pub(crate) async fn outline<S: Sandbox, A: ArtifactStore>(
    sb: &S,
    artifacts: &A,
    ctx: ToolContext<'_>,
    args: OutlineArgs,
) -> Result<ToolOutput, PortError> {
    let path = sb.resolve(&args.path, Access::Read)?;
    let rel = args.path;
    let res = blocking(move || {
        CACHE
            .get(&path, &rel)
            .map(|o| merlin_code::render(&rel, &o))
    })
    .await?;
    match res {
        Ok(text) => finish(artifacts, "code.outline", ctx.head_bytes, text, false).await,
        Err(e) => Ok(tool_error(e.to_string())),
    }
}
