//! El proceso con un `claude` falso (un script): el CI no gasta cuota.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use merlin_model_claude_cli::ClaudeCli;
use merlin_ports::{Content, Message, ModelPort, ModelRequest, PortError, Role, StopReason};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn fake(dir: &Path, body: &str) -> ClaudeCli {
    let bin = dir.join("claude");
    // Se escribe aparte y se renombra: evita «Text file busy» en Linux.
    let tmp = dir.join("claude.tmp");
    std::fs::write(&tmp, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&tmp, &bin).unwrap();
    ClaudeCli::with_bin(bin)
}

fn req(model: &str) -> ModelRequest {
    ModelRequest {
        model: model.into(),
        system: vec![],
        tools: vec![],
        messages: vec![Message {
            role: Role::User,
            content: vec![Content::Text {
                text: "hola".into(),
                signature: None,
            }],
        }],
        max_tokens: 100,
        thinking_tokens: None,
    }
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/accion.ndjson")
}

#[test]
fn corre_sin_tools_ni_configuracion_y_lee_la_respuesta() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().display();
    let m = fake(
        dir.path(),
        &format!(
            "for a in \"$@\"; do echo \"[$a]\"; done > '{d}/args'\ncat > '{d}/stdin'\ncat '{}'",
            fixture().display()
        ),
    );
    let mut sink = Vec::new();
    let r = pollster::block_on(m.complete(&req("claude-cli/sonnet"), &mut sink)).unwrap();
    assert_eq!(r.stop, StopReason::ToolUse);
    let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
    assert!(args.contains("[--model]\n[sonnet]\n"), "{args}");
    assert!(args.contains("[--tools]\n[]\n[--safe-mode]\n[--strict-mcp-config]"));
    let stdin = std::fs::read_to_string(dir.path().join("stdin")).unwrap();
    assert!(stdin.contains("hola"));
}

#[test]
fn soltar_el_futuro_mata_el_proceso() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let m = fake(
        dir.path(),
        &format!("echo $$ > '{}'\nexec sleep 60", pid_file.display()),
    );
    let r = req("sonnet");
    let mut sink: Vec<String> = Vec::new();
    {
        let mut fut = Box::pin(m.complete(&r, &mut sink));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        wait_until(|| std::fs::read_to_string(&pid_file).is_ok_and(|s| s.ends_with('\n')));
    }
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    wait_until(|| {
        !std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    });
}

fn wait_until(ok: impl Fn() -> bool) {
    let t = Instant::now();
    while !ok() {
        assert!(t.elapsed() < Duration::from_secs(20), "se agotó la espera");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn si_muere_sin_responder_dice_por_que() {
    let dir = tempfile::tempdir().unwrap();
    let m = fake(dir.path(), "echo 'opción desconocida' >&2\nexit 1");
    let err = pollster::block_on(m.complete(&req("sonnet"), &mut Vec::new())).unwrap_err();
    assert!(
        matches!(&err, PortError::Unavailable(s) if s.contains("opción desconocida")),
        "{err}"
    );
}

#[test]
fn binario_ausente_y_modelo_que_parece_opcion() {
    let m = ClaudeCli::with_bin("/no/existe/claude");
    let err = pollster::block_on(m.complete(&req("sonnet"), &mut Vec::new())).unwrap_err();
    assert!(matches!(err, PortError::NotFound(_)));
    let err = pollster::block_on(m.complete(&req("--bare"), &mut Vec::new())).unwrap_err();
    assert!(matches!(err, PortError::Invalid(_)));
}
