#![allow(clippy::expect_used)] // tests de integración
//! Tools contra el sandbox real y el artifact store en memoria.

use merlin_ports::fakes::MemArtifactStore;
use merlin_ports::{PortError, ToolContext, ToolOutput, ToolPort};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use merlin_tools::{Builtin, BuiltinTool, builtin_tools};
use pollster::block_on;
use std::path::PathBuf;
use std::sync::Arc;

struct Fx {
    _dir: tempfile::TempDir,
    ws: PathBuf,
    sb: Arc<NativeSandbox>,
    art: Arc<MemArtifactStore>,
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().expect("ws");
    let ws = dir.path().canonicalize().expect("canon");
    std::fs::create_dir_all(ws.join("src")).expect("src");
    std::fs::write(
        ws.join("src/main.rs"),
        "fn main() {\n    println!(\"hola\");\n}\n",
    )
    .expect("main");
    std::fs::write(ws.join("src/lib.rs"), "pub fn suma() {}\n// TODO: hola\n").expect("lib");
    std::fs::write(ws.join("README.md"), "Hola mundo\n").expect("readme");
    std::fs::write(ws.join(".gitignore"), "target/\n").expect("gitignore");
    std::fs::create_dir_all(ws.join("target")).expect("target");
    std::fs::write(ws.join("target/gen.rs"), "hola generado\n").expect("gen");
    let sb = NativeSandbox::new(SandboxConfig::new(&ws, None), None).expect("sandbox");
    Fx {
        _dir: dir,
        ws,
        sb: Arc::new(sb),
        art: Arc::new(MemArtifactStore::default()),
    }
}

impl Fx {
    fn tool(&self, kind: Builtin) -> BuiltinTool<NativeSandbox, MemArtifactStore> {
        BuiltinTool::new(kind, Arc::clone(&self.sb), Arc::clone(&self.art))
    }

    fn run_with(
        &self,
        kind: Builtin,
        args: &str,
        head_bytes: usize,
    ) -> Result<ToolOutput, PortError> {
        let ctx = ToolContext {
            workspace: &self.ws,
            head_bytes,
            timeout_ms: 10_000,
        };
        block_on(self.tool(kind).run(ctx, args))
    }

    fn run(&self, kind: Builtin, args: &str) -> ToolOutput {
        self.run_with(kind, args, 16 * 1024).expect("run")
    }
}

#[test]
fn registra_todas_las_tools_con_su_spec() {
    let f = fx();
    let tools = builtin_tools(Arc::clone(&f.sb), Arc::clone(&f.art));
    let names: Vec<&str> = tools.iter().map(|t| t.spec().name.as_str()).collect();
    assert_eq!(
        names,
        [
            "fs.read",
            "fs.write",
            "fs.edit",
            "grep",
            "glob",
            "shell",
            "shell.net",
            "artifact.read",
            "code.outline"
        ]
    );
}

#[test]
fn fs_read_numera_y_pagina() {
    let f = fx();
    let o = f.run(Builtin::FsRead, r#"{"path":"src/main.rs"}"#);
    assert!(!o.is_error);
    assert_eq!(
        o.head,
        "     1\tfn main() {\n     2\t    println!(\"hola\");\n     3\t}\n"
    );
    let o = f.run(
        Builtin::FsRead,
        r#"{"path":"src/main.rs","offset":2,"limit":1}"#,
    );
    assert!(o.head.starts_with("     2\t"), "{}", o.head);
    assert!(o.head.contains("offset=3"), "{}", o.head);
}

#[test]
fn fs_read_errores_que_el_modelo_puede_corregir() {
    let f = fx();
    std::fs::write(f.ws.join("bin.dat"), [0u8, 1, 2]).expect("bin");
    for (args, msg) in [
        (r#"{"path":"no-existe.txt"}"#, "no-existe.txt"),
        (r#"{"path":"src"}"#, "directorio"),
        (r#"{"path":"bin.dat"}"#, "binario"),
    ] {
        let o = f.run(Builtin::FsRead, args);
        assert!(o.is_error && o.head.contains(msg), "{args}: {}", o.head);
    }
}

#[test]
fn fs_read_fuera_del_workspace_es_denied() {
    let f = fx();
    for args in [r#"{"path":"../x"}"#, r#"{"path":"/etc/passwd"}"#] {
        assert!(matches!(
            f.run_with(Builtin::FsRead, args, 100),
            Err(PortError::Denied(_))
        ));
    }
}

#[test]
fn salida_grande_va_por_handle_y_se_lee_con_artifact_read() {
    let f = fx();
    let big: String = (0..500).map(|i| format!("línea {i}\n")).collect();
    std::fs::write(f.ws.join("big.txt"), &big).expect("big");
    let o = f
        .run_with(Builtin::FsRead, r#"{"path":"big.txt"}"#, 200)
        .expect("read");
    let id = o.artifact.clone().expect("artifact");
    assert!(o.head.len() < 400, "{}", o.head.len());
    assert!(o.head.contains(&format!("artifact.read id={}", id.0)));
    let args = format!(r#"{{"id":"{}","offset":0,"limit":50}}"#, id.0);
    let chunk = f
        .run_with(Builtin::ArtifactRead, &args, 200)
        .expect("artifact.read");
    assert!(chunk.head.starts_with("     1\tlínea 0"), "{}", chunk.head);
    assert!(chunk.head.contains("sigue con offset=50"), "{}", chunk.head);
    // limit nunca supera head_bytes.
    let args = format!(r#"{{"id":"{}","limit":100000}}"#, id.0);
    let chunk = f
        .run_with(Builtin::ArtifactRead, &args, 200)
        .expect("artifact.read");
    assert!(chunk.head.len() < 300);
    let o = f.run(Builtin::ArtifactRead, r#"{"id":"mem-99"}"#);
    assert!(o.is_error);
}

#[test]
fn fs_write_crea_directorios_y_reemplaza() {
    let f = fx();
    let o = f.run(
        Builtin::FsWrite,
        r#"{"path":"nuevo/dir/a.txt","content":"uno"}"#,
    );
    assert!(!o.is_error && o.head.contains("creado"), "{}", o.head);
    let o = f.run(
        Builtin::FsWrite,
        r#"{"path":"nuevo/dir/a.txt","content":"dos"}"#,
    );
    assert!(o.head.contains("reemplazado"), "{}", o.head);
    assert_eq!(
        std::fs::read_to_string(f.ws.join("nuevo/dir/a.txt")).expect("a"),
        "dos"
    );
}

#[test]
fn fs_write_no_toca_rutas_protegidas_ni_fuera() {
    let f = fx();
    for args in [
        r#"{"path":"merlin.toml","content":"x"}"#,
        r#"{"path":".git/hooks/pre-commit","content":"x"}"#,
        r#"{"path":"../fuera.txt","content":"x"}"#,
    ] {
        assert!(
            matches!(
                f.run_with(Builtin::FsWrite, args, 100),
                Err(PortError::Denied(_))
            ),
            "{args}"
        );
    }
    assert!(!f.ws.join("merlin.toml").exists());
}

#[test]
fn fs_edit_exige_fragmento_unico() {
    let f = fx();
    std::fs::write(f.ws.join("e.txt"), "a b a").expect("e");
    let o = f.run(
        Builtin::FsEdit,
        r#"{"path":"e.txt","old_string":"a","new_string":"z"}"#,
    );
    assert!(o.is_error && o.head.contains("2 veces"), "{}", o.head);
    let o = f.run(
        Builtin::FsEdit,
        r#"{"path":"e.txt","old_string":"b","new_string":"y"}"#,
    );
    assert!(!o.is_error, "{}", o.head);
    let o = f.run(
        Builtin::FsEdit,
        r#"{"path":"e.txt","old_string":"a","new_string":"z","replace_all":true}"#,
    );
    assert!(o.head.contains("2 reemplazos"), "{}", o.head);
    assert_eq!(
        std::fs::read_to_string(f.ws.join("e.txt")).expect("e"),
        "z y z"
    );
    for args in [
        r#"{"path":"e.txt","old_string":"nada","new_string":"x"}"#,
        r#"{"path":"e.txt","old_string":"","new_string":"x"}"#,
        r#"{"path":"no.txt","old_string":"a","new_string":"x"}"#,
    ] {
        assert!(f.run(Builtin::FsEdit, args).is_error, "{args}");
    }
}

/// #209: el caso real de la corrida de #169 (gpt-oss copió la numeración
/// de fs.read, con el tab perdido) y la forma con tab.
#[test]
fn fs_edit_tolera_los_numeros_de_linea_de_fs_read() {
    let f = fx();
    let src =
        "fn f(s: u16) {\n    match s {\n            404 => uno(),\n        _ => dos(),\n    }\n}\n";
    std::fs::write(f.ws.join("m.rs"), src).expect("m");
    let args = serde_json::json!({
        "path": "m.rs",
        "old_string": "3            404 => uno(),",
        "new_string": "            404 => tres(),",
    });
    let o = f.run(Builtin::FsEdit, &args.to_string());
    assert!(!o.is_error, "{}", o.head);
    let out = std::fs::read_to_string(f.ws.join("m.rs")).expect("m");
    assert!(out.contains("            404 => tres(),\n"), "{out}");
    // Con tab y en varias líneas; new_string también numerado.
    let args = serde_json::json!({
        "path": "m.rs",
        "old_string": "     4\t        _ => dos(),\n     5\t    }",
        "new_string": "     4\t        _ => cuatro(),\n     5\t    }",
    });
    let o = f.run(Builtin::FsEdit, &args.to_string());
    assert!(!o.is_error, "{}", o.head);
    let out = std::fs::read_to_string(f.ws.join("m.rs")).expect("m");
    assert!(out.contains("        _ => cuatro(),\n    }\n}"), "{out}");
}

#[test]
fn fs_edit_que_no_encuentra_dice_la_linea_parecida() {
    let f = fx();
    let args = serde_json::json!({
        "path": "src/main.rs",
        "old_string": "println!(\"hola\");  // otro",
        "new_string": "x",
    });
    let o = f.run(Builtin::FsEdit, &args.to_string());
    assert!(o.is_error);
    assert!(o.head.contains("la línea 2 se parece"), "{}", o.head);
    assert!(o.head.contains("sin los números de línea"), "{}", o.head);
}

/// #210: en la corrida de #169 el modelo repitió `from_http(` 5 veces.
#[test]
fn grep_con_regex_invalido_busca_el_texto_literal() {
    let f = fx();
    std::fs::write(f.ws.join("src/e.rs"), "let e = from_http(a, b);\n").expect("e");
    let o = f.run(Builtin::Grep, r#"{"pattern":"from_http("}"#);
    assert!(!o.is_error, "{}", o.head);
    assert!(
        o.head.starts_with("[«from_http(» no es un regex válido"),
        "{}",
        o.head
    );
    assert!(
        o.head.contains("src/e.rs:1:let e = from_http(a, b);"),
        "{}",
        o.head
    );
    // Con literal explícito no hay aviso, y un regex válido se busca como
    // texto: `.` no es comodín.
    let o = f.run(Builtin::Grep, r#"{"pattern":"from_http(","literal":true}"#);
    assert!(o.head.starts_with("src/e.rs:1:"), "{}", o.head);
    let o = f.run(Builtin::Grep, r#"{"pattern":"e.rs","literal":true}"#);
    assert_eq!(o.head, "sin coincidencias");
}

#[test]
fn grep_respeta_gitignore_y_filtra_por_glob() {
    let f = fx();
    let o = f.run(Builtin::Grep, r#"{"pattern":"hola"}"#);
    assert!(o.head.contains("src/main.rs:2:"), "{}", o.head);
    assert!(o.head.contains("src/lib.rs:2:"), "{}", o.head);
    assert!(!o.head.contains("target/"), "ignora .gitignore: {}", o.head);
    let o = f.run(
        Builtin::Grep,
        r#"{"pattern":"HOLA","case_insensitive":true,"glob":"**/*.md"}"#,
    );
    assert_eq!(o.head, "README.md:1:Hola mundo\n");
    let o = f.run(Builtin::Grep, r#"{"pattern":"hola","max_results":1}"#);
    assert!(
        o.head
            .contains("[… 1 coincidencias más en 1 archivos. Todas: artifact.read id="),
        "{}",
        o.head
    );
    assert_eq!(
        f.run(Builtin::Grep, r#"{"pattern":"zzz"}"#).head,
        "sin coincidencias"
    );
    // Un regex inválido ya no es error: se busca literal (#210).
    let o = f.run(Builtin::Grep, r#"{"pattern":"("}"#);
    assert!(o.head.contains("se buscó como texto literal"), "{}", o.head);
}

#[test]
fn grep_y_glob_no_siguen_symlinks_hacia_fuera() {
    let f = fx();
    let out = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("fuera");
    std::fs::write(out.path().join("secreto.rs"), "hola secreto").expect("secreto");
    std::os::unix::fs::symlink(out.path(), f.ws.join("link")).expect("dir link");
    std::os::unix::fs::symlink(out.path().join("secreto.rs"), f.ws.join("src/s.rs"))
        .expect("file link");
    let o = f.run(Builtin::Grep, r#"{"pattern":"secreto"}"#);
    assert_eq!(o.head, "sin coincidencias");
    let o = f.run(Builtin::Glob, r#"{"pattern":"**/*.rs"}"#);
    assert!(
        !o.head.contains("secreto") && !o.head.contains("s.rs"),
        "{}",
        o.head
    );
}

#[test]
fn glob_lista_ordenado_y_relativo_al_workspace() {
    let f = fx();
    let o = f.run(Builtin::Glob, r#"{"pattern":"**/*.rs"}"#);
    assert_eq!(o.head, "src/lib.rs\nsrc/main.rs");
    let o = f.run(Builtin::Glob, r#"{"pattern":"*.rs","path":"src"}"#);
    assert_eq!(o.head, "src/lib.rs\nsrc/main.rs");
    let o = f.run(Builtin::Glob, r#"{"pattern":"*.rs"}"#);
    assert_eq!(o.head, "sin coincidencias", "* no cruza directorios");
}

#[test]
fn shell_corre_sin_red_en_el_workspace() {
    if dentro_del_sandbox() {
        return;
    }
    let f = fx();
    let o = f.run(Builtin::Shell, r#"{"command":"ls src && echo err >&2"}"#);
    assert!(!o.is_error, "{}", o.head);
    assert_eq!(o.head, "lib.rs\nmain.rs\n[stderr]\nerr\n[exit 0]");
    let o = f.run(Builtin::Shell, r#"{"command":"exit 4"}"#);
    assert!(o.is_error && o.head.ends_with("[exit 4]"));
    let o = f.run(Builtin::Shell, r#"{"command":"pwd","cwd":"src"}"#);
    assert!(
        o.head.starts_with(&format!("{}/src", f.ws.display())),
        "{}",
        o.head
    );
}

#[test]
fn shell_timeout_lo_acota_el_harness() {
    if dentro_del_sandbox() {
        return;
    }
    let f = fx();
    let ctx = ToolContext {
        workspace: &f.ws,
        head_bytes: 1000,
        timeout_ms: 300,
    };
    // Pide 60 s, pero el harness da 300 ms.
    let o = block_on(
        f.tool(Builtin::Shell)
            .run(ctx, r#"{"command":"sleep 5","timeout_ms":60000}"#),
    )
    .expect("run");
    assert!(
        o.is_error && o.head.contains("timeout tras 300 ms"),
        "{}",
        o.head
    );
}

#[test]
fn shell_no_acepta_parametro_de_red() {
    let f = fx();
    assert!(matches!(
        f.run_with(
            Builtin::Shell,
            r#"{"command":"true","network":"full"}"#,
            100
        ),
        Err(PortError::Invalid(_))
    ));
}

#[test]
fn paths_para_la_politica() {
    let f = fx();
    let t = f.tool(Builtin::FsEdit);
    assert_eq!(
        t.paths(r#"{"path":"./src/../src/a.rs","old_string":"a","new_string":"b"}"#)
            .expect("paths"),
        ["src/a.rs"]
    );
}

#[test]
fn fs_read_cuenta_el_total_sin_salto_final() {
    let f = fx();
    std::fs::write(f.ws.join("n.txt"), "a\nb\nc").expect("n");
    let o = f.run(Builtin::FsRead, r#"{"path":"n.txt","limit":1}"#);
    assert!(o.head.contains("líneas 2-3 sin mostrar"), "{}", o.head);
    let o = f.run(Builtin::FsRead, r#"{"path":"n.txt","offset":3}"#);
    assert_eq!(o.head, "     3\tc\n");
    let o = f.run(Builtin::FsRead, r#"{"path":"n.txt","offset":9}"#);
    assert!(o.head.contains("tiene 3 líneas"), "{}", o.head);
}

#[test]
fn escritura_atomica_conserva_permisos_y_no_deja_temporales() {
    use std::os::unix::fs::PermissionsExt;
    let f = fx();
    let script = f.ws.join("run.sh");
    std::fs::write(&script, "echo uno\n").expect("script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    f.run(
        Builtin::FsEdit,
        r#"{"path":"run.sh","old_string":"uno","new_string":"dos"}"#,
    );
    f.run(
        Builtin::FsWrite,
        r#"{"path":"run.sh","content":"echo tres\n"}"#,
    );
    let mode = std::fs::metadata(&script)
        .expect("meta")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o755, "sigue siendo ejecutable");
    assert_eq!(
        std::fs::read_to_string(&script).expect("leer"),
        "echo tres\n"
    );
    let leftovers: Vec<_> = std::fs::read_dir(&f.ws)
        .expect("dir")
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with(".merlin-"))
        .collect();
    assert!(leftovers.is_empty(), "temporales: {leftovers:?}");
}

#[test]
fn grep_agrupa_corta_y_deja_todo_en_un_artifact() {
    let f = fx();
    let many: String = (1..=30).map(|i| format!("hola {i}\n")).collect();
    std::fs::write(f.ws.join("src/muchas.rs"), &many).expect("write");
    let largo = format!("hola {}\n", "x".repeat(500));
    std::fs::write(f.ws.join("src/larga.rs"), &largo).expect("write");
    let o = f.run(Builtin::Grep, r#"{"pattern":"hola","glob":"src/**"}"#);
    let h = &o.head;
    // Una sola coincidencia: ruta:línea:texto, como siempre.
    assert!(h.contains("src/lib.rs:2:// TODO: hola\n"), "{h}");
    // Varias: la ruta una vez y debajo las líneas, con el tope por archivo.
    assert!(
        h.contains("src/muchas.rs (10 de 30)\n 1:hola 1\n 2:hola 2\n"),
        "{h}"
    );
    assert!(!h.contains(" 11:hola 11"), "{h}");
    // La línea larga se corta con «…».
    let larga = h
        .lines()
        .find(|l| l.starts_with("src/larga.rs:1:"))
        .expect("larga");
    assert!(larga.ends_with('…') && larga.len() < 260, "{larga}");
    // El pie dice cuánto falta y dónde está todo.
    let id = h
        .split("artifact.read id=")
        .nth(1)
        .and_then(|r| r.strip_suffix(']'))
        .expect("handle");
    assert!(h.contains("[… 20 coincidencias más en 1 archivos."), "{h}");
    let all = f.run(
        Builtin::ArtifactRead,
        &format!(r#"{{"id":"{id}","limit":100000}}"#),
    );
    assert!(
        all.head.contains("src/muchas.rs:30:hola 30"),
        "{}",
        all.head
    );
    // Solo rutas.
    let o = f.run(
        Builtin::Grep,
        r#"{"pattern":"hola","glob":"src/**","files_only":true}"#,
    );
    assert_eq!(
        o.head,
        "src/larga.rs (1)\nsrc/lib.rs (1)\nsrc/main.rs (1)\nsrc/muchas.rs (30)\n"
    );
    // Más por archivo si se pide.
    let o = f.run(
        Builtin::Grep,
        r#"{"pattern":"hola","glob":"src/muchas.rs","max_per_file":50}"#,
    );
    assert!(
        o.head.contains(" 30:hola 30") && !o.head.contains("más en"),
        "{}",
        o.head
    );
}

#[test]
fn code_outline_da_el_esqueleto_y_errores_claros() {
    let f = fx();
    std::fs::write(
        f.ws.join("src/agente.rs"),
        "/// Un agente.\npub struct Agente;\n\nimpl Agente {\n    /// Corre.\n    pub fn correr(&self) -> u8 {\n        1\n    }\n}\n",
    )
    .expect("write");
    let o = f.run(Builtin::CodeOutline, r#"{"path":"src/agente.rs"}"#);
    assert!(!o.is_error, "{}", o.head);
    let want = "src/agente.rs · Rust · 9 líneas · 3 definiciones\n\
                2-2  pub struct Agente  // Un agente.\n\
                4-9  impl Agente\n  \
                6-8  pub fn correr(&self) -> u8  // Corre.\n";
    assert_eq!(o.head, want);
    let o = f.run(Builtin::CodeOutline, r#"{"path":"README.md"}"#);
    assert!(o.is_error && o.head.contains("fs.read"), "{}", o.head);
    let o = f.run(Builtin::CodeOutline, r#"{"path":"no-existe.rs"}"#);
    assert!(o.is_error, "{}", o.head);
    assert!(matches!(
        f.run_with(Builtin::CodeOutline, r#"{"path":"../fuera.rs"}"#, 1024),
        Err(PortError::Denied(_))
    ));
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
