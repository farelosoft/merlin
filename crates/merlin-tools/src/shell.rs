//! `shell` (sin red) y `shell.net` (red completa): `/bin/sh -c` en el sandbox.

use crate::args::ShellArgs;
use crate::output::finish;
use merlin_ports::{
    ArtifactStore, Command, ExecOutput, NetworkAccess, PortError, Sandbox, ToolContext, ToolOutput,
};

/// Captura por stream; lo que exceda se descarta (y se avisa).
const MAX_STREAM_BYTES: usize = 4 * 1024 * 1024;

pub(crate) async fn run<S: Sandbox, A: ArtifactStore>(
    sb: &S,
    artifacts: &A,
    ctx: ToolContext<'_>,
    args: ShellArgs,
    network: bool,
) -> Result<ToolOutput, PortError> {
    // El modelo puede pedir menos tiempo que el máximo del harness, nunca más.
    let timeout_ms = args
        .timeout_ms
        .map_or(ctx.timeout_ms, |t| t.min(ctx.timeout_ms))
        .max(1);
    let cmd = Command {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), args.command],
        cwd: args.cwd.unwrap_or_else(|| ".".into()),
        env: vec![],
        network: if network {
            NetworkAccess::Full
        } else {
            NetworkAccess::None
        },
        timeout_ms,
        max_output_bytes: MAX_STREAM_BYTES,
    };
    let out = sb.exec(&cmd).await?;
    let is_error = out.timed_out || out.exit_code != Some(0);
    let kind = if network { "shell.net" } else { "shell" };
    finish(
        artifacts,
        kind,
        ctx.head_bytes,
        render(&out, timeout_ms),
        is_error,
    )
    .await
}

/// stdout, luego stderr marcado, y una línea final con el resultado.
fn render(out: &ExecOutput, timeout_ms: u64) -> String {
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.stderr.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str("[stderr]\n");
        text.push_str(&String::from_utf8_lossy(&out.stderr));
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    match (out.timed_out, out.exit_code) {
        (true, _) => text.push_str(&format!(
            "[timeout tras {timeout_ms} ms; proceso terminado]"
        )),
        (false, Some(code)) => text.push_str(&format!("[exit {code}]")),
        (false, None) => text.push_str("[terminado por una señal]"),
    }
    if out.truncated {
        text.push_str(&format!(
            "\n[salida recortada a {MAX_STREAM_BYTES} bytes por stream]"
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_junta_streams_y_resultado() {
        let out = ExecOutput {
            exit_code: Some(2),
            stdout: b"a".to_vec(),
            stderr: b"b\n".to_vec(),
            truncated: true,
            timed_out: false,
        };
        let text = render(&out, 10);
        assert!(text.starts_with("a\n[stderr]\nb\n[exit 2]"), "{text}");
        assert!(text.contains("recortada"));
        let t = render(
            &ExecOutput {
                exit_code: None,
                stdout: vec![],
                stderr: vec![],
                truncated: false,
                timed_out: true,
            },
            300,
        );
        assert_eq!(t, "[timeout tras 300 ms; proceso terminado]");
    }
}
