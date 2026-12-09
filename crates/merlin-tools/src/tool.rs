use crate::args::{self, ArtifactArgs, parse};
use crate::output::{finish, tool_error};
use crate::spec::Builtin;
use crate::{code, fs, search, shell};
use merlin_ports::{
    ArtifactId, ArtifactStore, PortError, Sandbox, ToolContext, ToolOutput, ToolPort, ToolSpec,
};
use std::fmt;
use std::sync::Arc;

/// Una tool nativa lista para registrar en el núcleo.
pub struct BuiltinTool<S, A> {
    kind: Builtin,
    spec: ToolSpec,
    sandbox: Arc<S>,
    artifacts: Arc<A>,
}

impl<S, A> fmt::Debug for BuiltinTool<S, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BuiltinTool")
            .field("name", &self.spec.name)
            .finish_non_exhaustive()
    }
}

impl<S, A> BuiltinTool<S, A> {
    pub fn new(kind: Builtin, sandbox: Arc<S>, artifacts: Arc<A>) -> Self {
        Self {
            kind,
            spec: kind.spec(),
            sandbox,
            artifacts,
        }
    }

    pub fn kind(&self) -> Builtin {
        self.kind
    }
}

/// Todas las tools nativas sobre el mismo sandbox y artifact store.
pub fn builtin_tools<S, A>(sandbox: Arc<S>, artifacts: Arc<A>) -> Vec<BuiltinTool<S, A>> {
    Builtin::ALL
        .into_iter()
        .map(|k| BuiltinTool::new(k, Arc::clone(&sandbox), Arc::clone(&artifacts)))
        .collect()
}

impl<S: Sandbox, A: ArtifactStore> ToolPort for BuiltinTool<S, A> {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn paths(&self, args_json: &str) -> Result<Vec<String>, PortError> {
        args::paths(self.kind, args_json)
    }

    async fn run(&self, ctx: ToolContext<'_>, args_json: &str) -> Result<ToolOutput, PortError> {
        let (sb, art) = (&*self.sandbox, &*self.artifacts);
        let k = self.kind;
        match k {
            Builtin::FsRead => fs::read(sb, art, ctx, parse(k, args_json)?).await,
            Builtin::FsWrite => fs::write(sb, parse(k, args_json)?).await,
            Builtin::FsEdit => fs::edit(sb, parse(k, args_json)?).await,
            Builtin::Grep => search::grep(sb, art, ctx, parse(k, args_json)?).await,
            Builtin::Glob => search::glob(sb, art, ctx, parse(k, args_json)?).await,
            Builtin::Shell => shell::run(sb, art, ctx, parse(k, args_json)?, false).await,
            Builtin::ShellNet => shell::run(sb, art, ctx, parse(k, args_json)?, true).await,
            Builtin::ArtifactRead => artifact_read(art, ctx, parse(k, args_json)?).await,
            Builtin::CodeOutline => code::outline(sb, art, ctx, parse(k, args_json)?).await,
        }
    }
}

async fn artifact_read<A: ArtifactStore>(
    artifacts: &A,
    ctx: ToolContext<'_>,
    args: ArtifactArgs,
) -> Result<ToolOutput, PortError> {
    let id = ArtifactId(args.id);
    let offset = args.offset.unwrap_or(0);
    // Nunca más que head_bytes por llamada: el contexto del modelo manda.
    let limit = args
        .limit
        .unwrap_or(ctx.head_bytes)
        .clamp(1, ctx.head_bytes.max(1));
    let chunk = match artifacts.get(&id, offset, limit).await {
        Ok(c) => c,
        Err(PortError::NotFound(_)) => {
            return Ok(tool_error(format!("no existe el artifact {}", id.0)));
        }
        Err(e) => return Err(e),
    };
    let next = offset.saturating_add(chunk.bytes.len() as u64);
    let mut text = String::from_utf8_lossy(&chunk.bytes).into_owned();
    if next < chunk.total_bytes {
        text.push_str(&format!(
            "\n[… quedan {} bytes; sigue con offset={next}]",
            chunk.total_bytes - next
        ));
    } else if chunk.bytes.is_empty() {
        text = format!("[fin: el artifact tiene {} bytes]", chunk.total_bytes);
    }
    // El tramo ya está acotado por `limit`: no se vuelve a guardar como artifact.
    finish(artifacts, "artifact.read", usize::MAX, text, false).await
}
