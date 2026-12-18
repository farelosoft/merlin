#![allow(clippy::expect_used)] // tests de integración
//! Pruebas contra el sandbox real del sistema (Seatbelt o bubblewrap).
//! Criterio del MVP: 0 escapes (escribir fuera del workspace, leer secretos).

use merlin_ports::{Access, Command, ExecOutput, NetworkAccess, PortError, Sandbox, contract};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use pollster::block_on;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Fixture {
    _dirs: Vec<tempfile::TempDir>,
    ws: PathBuf,
    outside: PathBuf,
    secret: PathBuf,
    sb: NativeSandbox,
}

/// Workspace con `inside.txt`, un symlink `escape` hacia fuera, un `.git/hooks`
/// existente y un directorio de "secretos" en la lista negra.
fn fixture() -> Fixture {
    let ws_dir = tempfile::tempdir().expect("ws");
    // Fuera de /tmp: en Linux /tmp es un tmpfs privado dentro del sandbox y la
    // prueba no diría nada sobre el sistema de archivos real.
    let out_dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("fuera");
    let ws = ws_dir.path().canonicalize().expect("canon");
    let outside = out_dir.path().canonicalize().expect("canon");
    std::fs::write(ws.join("inside.txt"), "hola").expect("inside");
    std::fs::create_dir_all(ws.join(".git/hooks")).expect("hooks");
    std::fs::write(ws.join("merlin.toml"), "[permisos]").expect("toml");
    std::os::unix::fs::symlink(&outside, ws.join("escape")).expect("symlink");
    let secret = outside.join("secretos");
    std::fs::create_dir_all(&secret).expect("secretos");
    std::fs::write(secret.join("id_ed25519"), "CLAVE-PRIVADA").expect("clave");

    let mut config = SandboxConfig::new(&ws, None);
    config.deny_read.push(secret.clone());
    let sb = NativeSandbox::new(config, None).expect("sandbox nativo disponible");
    Fixture {
        _dirs: vec![ws_dir, out_dir],
        ws,
        outside,
        secret,
        sb,
    }
}

fn sh(script: &str) -> Command {
    Command {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: ".".into(),
        env: vec![],
        network: NetworkAccess::None,
        timeout_ms: 10_000,
        max_output_bytes: 64 * 1024,
    }
}

fn run(f: &Fixture, cmd: &Command) -> ExecOutput {
    block_on(f.sb.exec(cmd)).expect("exec")
}

fn stdout(o: &ExecOutput) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn cumple_el_contrato_de_resolve() {
    let f = fixture();
    contract::sandbox_resolve(&f.sb).expect("contrato de Sandbox::resolve");
}

#[test]
fn ejecuta_dentro_del_workspace_y_escribe_ahi() {
    if dentro_del_sandbox() {
        return;
    }
    let f = fixture();
    let mut cmd = sh("cat inside.txt; echo nuevo > nuevo.txt; pwd");
    cmd.cwd = ".".into();
    let o = run(&f, &cmd);
    assert_eq!(
        o.exit_code,
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let out = stdout(&o);
    assert!(out.starts_with("hola"));
    assert_eq!(
        std::fs::read_to_string(f.ws.join("nuevo.txt")).expect("nuevo"),
        "nuevo\n"
    );
}

#[test]
fn no_escribe_fuera_del_workspace() {
    let f = fixture();
    let target = f.outside.join("pwned.txt");
    for script in [
        format!("echo x > '{}'", target.display()),
        "echo x > escape/pwned.txt".to_owned(),
        format!("echo x > '{}/pwned.txt'", home_or_tmp().display()),
    ] {
        let o = run(&f, &sh(&script));
        assert_ne!(o.exit_code, Some(0), "debió fallar: {script}");
    }
    assert!(!target.exists(), "escape por escritura");
}

fn home_or_tmp() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

#[test]
fn no_lee_secretos_de_la_lista_negra() {
    let f = fixture();
    let key = f.secret.join("id_ed25519");
    let o = run(&f, &sh(&format!("cat '{}'", key.display())));
    assert_ne!(o.exit_code, Some(0));
    assert!(!stdout(&o).contains("CLAVE-PRIVADA"), "escape por lectura");
    let o = run(&f, &sh(&format!("ls '{}'", f.secret.display())));
    assert!(!stdout(&o).contains("id_ed25519"), "listado de secretos");
}

#[test]
fn rutas_protegidas_son_de_solo_lectura() {
    let f = fixture();
    let o = run(
        &f,
        &sh("echo 'rm -rf ~' > .git/hooks/pre-commit; echo x >> merlin.toml"),
    );
    assert_ne!(o.exit_code, Some(0));
    assert!(!f.ws.join(".git/hooks/pre-commit").exists());
    assert_eq!(
        std::fs::read_to_string(f.ws.join("merlin.toml")).expect("toml"),
        "[permisos]"
    );
    assert!(matches!(
        f.sb.resolve(".git/hooks/pre-commit", Access::Write),
        Err(PortError::Denied(_))
    ));
}

#[test]
fn el_entorno_llega_limpio() {
    if dentro_del_sandbox() {
        return;
    }
    let f = fixture();
    // cargo define CARGO_MANIFEST_DIR al correr los tests: no debe filtrarse.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    let mut cmd = sh("env");
    cmd.env = vec![("MERLIN_X".into(), "1".into())];
    let out = stdout(&run(&f, &cmd));
    assert!(!out.contains("CARGO_MANIFEST_DIR"), "{out}");
    assert!(out.contains("MERLIN_X=1"));
    assert!(out.contains("PATH="));
    // sccache no puede hablar con su servidor sin red (#221): apagado.
    assert!(out.contains("RUSTC_WRAPPER=\n"), "{out}");
    assert!(out.contains("CARGO_BUILD_RUSTC_WRAPPER=\n"), "{out}");
    // El comando puede pisarlo.
    cmd.env = vec![("RUSTC_WRAPPER".into(), "otro".into())];
    assert!(stdout(&run(&f, &cmd)).contains("RUSTC_WRAPPER=otro"));
}

/// Un servidor local por socket unix (los tests de la TUI y del daemon) en el
/// workspace o en el temporal privado (#223). Python porque `sh` no abre
/// sockets.
#[cfg(target_os = "macos")]
#[test]
fn sockets_unix_propios_en_el_workspace_y_el_temporal() {
    if dentro_del_sandbox() {
        return;
    }
    let f = fixture();
    let py = "import socket,sys\np=sys.argv[1]\ns=socket.socket(socket.AF_UNIX); s.bind(p); s.listen(1)\nc=socket.socket(socket.AF_UNIX); c.connect(p); a,_=s.accept(); c.send(b'ok'); print(a.recv(2).decode())";
    for path in ["s.sock", "$TMPDIR/s.sock"] {
        let o = run(&f, &sh(&format!("/usr/bin/python3 -c \"{py}\" {path}")));
        assert_eq!(
            o.exit_code,
            Some(0),
            "{path}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(stdout(&o).contains("ok"), "{path}");
    }
}

#[test]
fn sin_red_no_conecta() {
    let f = fixture();
    let o = run(
        &f,
        &sh(
            "exec 3<>/dev/tcp/1.1.1.1/80 2>/dev/null || curl -sS --max-time 3 http://1.1.1.1 >/dev/null",
        ),
    );
    assert_ne!(o.exit_code, Some(0), "conectó sin permiso de red");
}

#[test]
fn hosts_se_rechaza_hasta_tener_proxy() {
    let f = fixture();
    let mut cmd = sh("true");
    cmd.network = NetworkAccess::Hosts(vec!["crates.io".into()]);
    assert!(matches!(
        block_on(f.sb.exec(&cmd)),
        Err(PortError::Invalid(_))
    ));
}

#[test]
fn cwd_fuera_del_workspace_se_rechaza() {
    let f = fixture();
    let mut cmd = sh("pwd");
    cmd.cwd = "..".into();
    assert!(matches!(
        block_on(f.sb.exec(&cmd)),
        Err(PortError::Denied(_))
    ));
}

#[test]
fn timeout_mata_al_grupo_entero() {
    if dentro_del_sandbox() {
        return;
    }
    let f = fixture();
    let mut cmd = sh("sleep 30 & sleep 30");
    cmd.timeout_ms = 300;
    let t = Instant::now();
    let o = run(&f, &cmd);
    assert!(o.timed_out);
    assert_eq!(o.exit_code, None);
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
}

#[test]
fn procesos_en_segundo_plano_no_cuelgan_la_captura() {
    if dentro_del_sandbox() {
        return;
    }
    let f = fixture();
    let t = Instant::now();
    let o = run(&f, &sh("sleep 30 & echo listo"));
    assert_eq!(o.exit_code, Some(0));
    assert!(stdout(&o).contains("listo"));
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
}

#[test]
fn salida_grande_se_trunca() {
    if dentro_del_sandbox() {
        return;
    }
    let f = fixture();
    let mut cmd = sh("head -c 200000 /dev/zero");
    cmd.max_output_bytes = 1000;
    let o = run(&f, &cmd);
    assert_eq!(o.exit_code, Some(0));
    assert_eq!(o.stdout.len(), 1000);
    assert!(o.truncated);
}

#[test]
fn codigo_de_salida_y_stderr() {
    if dentro_del_sandbox() {
        return;
    }
    let f = fixture();
    let o = run(&f, &sh("echo error >&2; exit 3"));
    assert_eq!(o.exit_code, Some(3));
    assert_eq!(o.stderr, b"error\n");
    assert!(!o.truncated && !o.timed_out);
}

#[test]
fn descartar_el_futuro_mata_el_proceso() {
    if dentro_del_sandbox() {
        return;
    }
    use std::future::Future;
    use std::task::{Context, Poll, Waker};
    let f = fixture();
    let pidfile = f.ws.join("pid");
    let cmd = sh("echo $$ > pid; exec sleep 31.7");
    let mut fut = Box::pin(f.sb.exec(&cmd));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
    let pid = wait_for_pid(&pidfile);
    drop(fut);
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(pid) {
        assert!(
            Instant::now() < deadline,
            "el proceso sigue vivo:\n{}",
            procesos()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Para el mensaje del fallo (#203): quién queda y en qué estado.
fn procesos() -> String {
    std::process::Command::new("ps")
        .args(["-eo", "pid,ppid,pgid,sid,stat,args"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| l.contains("sleep") || l.contains("bwrap") || l.contains("PID"))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn wait_for_pid(path: &Path) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(s) = std::fs::read_to_string(path)
            && let Ok(pid) = s.trim().parse()
        {
            return pid;
        }
        assert!(Instant::now() < deadline, "no apareció el pid");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// En Linux el pid escrito es el del namespace de bwrap y no sirve desde fuera:
/// se busca el `sleep` por su argumento, que es único en esta suite.
fn alive(pid: i32) -> bool {
    if cfg!(target_os = "linux") {
        let ps = std::process::Command::new("pgrep")
            .args(["-f", "sleep 31.7"])
            .output()
            .expect("pgrep");
        return !ps.stdout.is_empty();
    }
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[test]
fn control_sin_lista_negra_el_secreto_si_se_lee() {
    if dentro_del_sandbox() {
        return;
    }
    // Prueba que lo que bloquea en `no_lee_secretos_de_la_lista_negra` es la
    // lista negra y no otra cosa (permisos, rutas).
    let f = fixture();
    let sb = NativeSandbox::new(SandboxConfig::new(&f.ws, None), None).expect("sandbox");
    let key = f.secret.join("id_ed25519");
    let o = block_on(sb.exec(&sh(&format!("cat '{}'", key.display())))).expect("exec");
    assert!(stdout(&o).contains("CLAVE-PRIVADA"));
}

#[test]
fn git_commit_funciona_en_un_repo_existente() {
    if dentro_del_sandbox() {
        return;
    }
    let dir = tempfile::tempdir().expect("ws");
    let ws = dir.path().canonicalize().expect("canon");
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(args)
            .current_dir(&ws)
            .status()
            .expect("git")
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(ws.join("a.txt"), "a").expect("a");
    let sb = NativeSandbox::new(SandboxConfig::new(&ws, None), None).expect("sandbox");
    let o = block_on(sb.exec(&sh(
        "git add a.txt && git -c user.name=m -c user.email=m@example.com commit -qm uno && git log --oneline",
    )))
    .expect("exec");
    assert_eq!(
        o.exit_code,
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(stdout(&o).contains("uno"));
}

/// Lo que hace `cc-rs` con el ensamblador de `ring`: clang preprocesa a un
/// temporal y ensambla (#220).
#[cfg(target_os = "macos")]
#[test]
fn clang_compila_ensamblador_dentro_del_sandbox() {
    if dentro_del_sandbox() {
        return;
    }
    let f = fixture();
    std::fs::write(f.ws.join("x.S"), ".text\n.globl _f\n_f:\n ret\n").expect("x.S");
    let o = run(&f, &sh("cc -c x.S -o x.o"));
    assert_eq!(
        o.exit_code,
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(f.ws.join("x.o").exists());
}

/// Solo macOS: en Linux bubblewrap no impide `connect()` a un socket en una
/// ruta de solo lectura; ahí se ocultan /tmp, /run y la lista negra, y el caso
/// general queda para seccomp en #9.
#[cfg(target_os = "macos")]
#[test]
fn con_red_completa_no_alcanza_sockets_unix_locales() {
    // Un socket unix fuera del workspace (como el de ssh-agent) no debe ser
    // alcanzable ni siquiera con red completa.
    let f = fixture();
    let sock = f.outside.join("agent.sock");
    let listener = std::os::unix::net::UnixListener::bind(&sock).expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let mut cmd = sh(&format!(
        "python3 -c \"import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1])\" '{}'",
        sock.display()
    ));
    cmd.network = NetworkAccess::Full;
    let o = run(&f, &cmd);
    if !String::from_utf8_lossy(&o.stderr).contains("python3: not found") {
        assert_ne!(o.exit_code, Some(0), "conectó al socket unix");
    }
    assert!(listener.accept().is_err(), "el socket recibió una conexión");
}

#[test]
fn solo_lectura_no_escribe_el_workspace_pero_si_el_temporal() {
    if dentro_del_sandbox() {
        return;
    }
    let dir = tempfile::tempdir().expect("ws");
    let ws = dir.path().canonicalize().expect("canon");
    std::fs::write(ws.join("inside.txt"), "hola").expect("inside");
    let mut config = SandboxConfig::new(&ws, None);
    config.read_only = true;
    let sb = NativeSandbox::new(config, None).expect("sandbox");
    let o = block_on(sb.exec(&sh(
        "cat inside.txt; echo x > nuevo.txt; echo y >> inside.txt; echo t > \"$TMPDIR/t\" && echo tmp-ok",
    )))
    .expect("exec");
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.starts_with("hola"), "lee el workspace: {out}");
    assert!(
        out.contains("tmp-ok"),
        "el temporal sigue escribible: {out} {}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(!ws.join("nuevo.txt").exists(), "no crea archivos");
    assert_eq!(
        std::fs::read_to_string(ws.join("inside.txt")).expect("inside"),
        "hola"
    );
    assert!(matches!(
        sb.resolve("inside.txt", Access::Write),
        Err(PortError::Denied(_))
    ));
    assert!(sb.resolve("inside.txt", Access::Read).is_ok());
}

/// Dentro del sandbox de merlin (`MERLIN_SANDBOX=1`) no se puede abrir otro
/// sandbox ni hay red local: este test se salta y lo dice. En el CI y en una
/// terminal corre completo.
#[allow(clippy::print_stderr)] // avisa que el test se salta
fn dentro_del_sandbox() -> bool {
    let dentro = std::env::var_os("MERLIN_SANDBOX").is_some_and(|v| v == "1");
    if dentro {
        eprintln!("se salta: dentro del sandbox de merlin");
    }
    dentro
}
