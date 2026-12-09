//! `git.commit`: el harness elige los archivos, arma el título con la
//! plantilla y lo valida; el modelo da el tipo, el scope, el resumen y el
//! cuerpo (ADR-0021 §3).

use crate::{Flow, lock, output};
use merlin_domain::git_template::{Enforce, Expected, Part, Vars};
use merlin_ports::{PortError, ToolOutput, WorkingTree};
use merlin_protocol::Event;
use serde::Deserialize;
use std::sync::Mutex;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CommitArgs {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    scope: Option<String>,
    summary: String,
    #[serde(default)]
    body: Option<String>,
}

pub(crate) fn parse(json: &str) -> Result<CommitArgs, PortError> {
    serde_json::from_str(json).map_err(|e| PortError::Invalid(format!("git.commit: {e}")))
}

/// Archivos que se nombran en la salida; el resto se cuenta.
const SHOW_FILES: usize = 8;

pub(crate) async fn run<W: WorkingTree>(
    flow: &Mutex<Flow>,
    tree: &W,
    args: CommitArgs,
) -> Result<ToolOutput, PortError> {
    let summary = args.summary.trim();
    if summary.is_empty() || summary.contains('\n') {
        return Ok(output(
            "summary tiene que ser una línea con texto; el detalle va en body".into(),
            true,
        ));
    }
    // Título y validación, sin tocar git.
    let (title, warnings) = {
        let f = lock(flow)?;
        let vars = Vars {
            kind: Some(args.kind.trim().to_owned()),
            scope: args
                .scope
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            summary: Some(summary.to_owned()),
            issue: f.issue,
            user: f.user.clone(),
            slug: None,
        };
        let title = match f.profile.commit_title.render(&vars) {
            Ok(t) => t,
            Err(e) => return Ok(output(format!("no pude armar el título: {e}"), true)),
        };
        let expected = Expected {
            user: f.user.as_deref(),
            issue: f.issue,
        };
        let v = f.profile.violations(Part::CommitTitle, &title, expected);
        if !v.is_empty() && f.profile.enforce == Enforce::Block {
            let list: Vec<String> = v.iter().map(ToString::to_string).collect();
            return Ok(output(
                format!(
                    "no hice el commit: {}\nCorrige y vuelve a llamar a git.commit.",
                    list.join("\n")
                ),
                true,
            ));
        }
        (title, v)
    };
    let dirty = tree.dirty().await?;
    let files = lock(flow)?.to_stage(dirty);
    if files.is_empty() {
        return Ok(output(
            "no hay cambios de esta sesión para el commit".into(),
            true,
        ));
    }
    let body = args.body.as_deref().unwrap_or_default().trim();
    let c = match tree.commit(&files, &title, body).await {
        Ok(c) => c,
        Err(PortError::Invalid(why)) => return Ok(output(why, true)),
        Err(e) => return Err(e),
    };
    let short = c.sha.get(..7).unwrap_or(&c.sha);
    let mut shown: Vec<&str> = files.iter().take(SHOW_FILES).map(String::as_str).collect();
    if files.len() > SHOW_FILES {
        shown.push("…");
    }
    let mut text = format!(
        "commit {short}: {title}\n{} archivos: {}",
        c.files,
        shown.join(", ")
    );
    for w in &warnings {
        text.push_str(&format!("\naviso: {w}"));
    }
    lock(flow)?.emit(Event::Committed {
        sha: c.sha,
        title,
        files: u32::try_from(c.files).unwrap_or(u32::MAX),
    });
    Ok(output(text, false))
}

#[cfg(test)]
mod tests {
    use crate::{Flow, FlowKind, FlowTool, SharedFlow, Tracked, with_flow};
    use merlin_domain::git_template::{Enforce, GitProfile};
    use merlin_ports::fakes::{FakeCodeHost, FakeTree};
    use merlin_ports::{PortError, ToolContext, ToolOutput, ToolPort, ToolSpec};
    use merlin_protocol::Event;
    use pollster::block_on;
    use std::path::Path;
    use std::sync::Arc;

    fn ctx() -> ToolContext<'static> {
        ToolContext {
            workspace: Path::new("/ws"),
            head_bytes: 4096,
            timeout_ms: 1000,
        }
    }

    fn setup(issue: Option<u64>, baseline: &[&str], dirty: &[&str]) -> (SharedFlow, Arc<FakeTree>) {
        let tree = Arc::new(FakeTree::default());
        *tree.dirty.lock().expect("lock") = dirty.iter().map(|s| (*s).into()).collect();
        let flow = Flow::new(
            GitProfile::default(),
            Some("yo".into()),
            issue,
            baseline.iter().map(|s| (*s).into()).collect(),
        )
        .shared();
        (flow, tree)
    }

    fn commit(flow: &SharedFlow, tree: &Arc<FakeTree>, args: &str) -> ToolOutput {
        let t: FlowTool<FakeTree, FakeCodeHost> = FlowTool::new(
            FlowKind::Commit,
            Arc::clone(flow),
            Arc::clone(tree),
            Err("sin remoto".into()),
        )
        .expect("tool");
        block_on(t.run(ctx(), args)).expect("run")
    }

    #[test]
    fn arma_el_titulo_con_la_plantilla_y_emite_el_evento() {
        let (flow, tree) = setup(Some(166), &[], &["src/a.rs", "src/b.rs"]);
        let o = commit(
            &flow,
            &tree,
            r#"{"type":"feat","scope":"git","summary":"git.commit lo hace el harness","body":"Detalle."}"#,
        );
        assert!(!o.is_error, "{}", o.head);
        assert!(
            o.head.starts_with("commit 0000000: feat(git): git.commit lo hace el harness (#166)\n2 archivos: src/a.rs, src/b.rs"),
            "{}",
            o.head
        );
        let commits = tree.commits.lock().expect("lock");
        assert_eq!(
            commits[0].1,
            "feat(git): git.commit lo hace el harness (#166)"
        );
        assert_eq!(commits[0].2, "Detalle.");
        let ev = flow.lock().expect("lock").take_events();
        assert!(
            matches!(&ev[..], [Event::Committed { files: 2, .. }]),
            "{ev:?}"
        );
    }

    #[test]
    fn sin_scope_ni_issue_desaparecen_sus_partes() {
        let (flow, tree) = setup(None, &[], &["a.rs"]);
        let o = commit(&flow, &tree, r#"{"type":"fix","summary":"arregla x"}"#);
        assert!(
            o.head.starts_with("commit 0000000: fix: arregla x\n"),
            "{}",
            o.head
        );
    }

    #[test]
    fn tipo_fuera_de_la_lista_no_hace_el_commit() {
        let (flow, tree) = setup(Some(1), &[], &["a.rs"]);
        let o = commit(&flow, &tree, r#"{"type":"feature","summary":"x"}"#);
        assert!(o.is_error);
        assert!(
            o.head.contains("el tipo `feature` no está en la lista"),
            "{}",
            o.head
        );
        assert!(tree.commits.lock().expect("lock").is_empty());
        // Con `warn`, avisa y hace el commit.
        flow.lock().expect("lock").profile.enforce = Enforce::Warn;
        let o = commit(&flow, &tree, r#"{"type":"feature","summary":"x"}"#);
        assert!(!o.is_error && o.head.contains("aviso: "), "{}", o.head);
    }

    #[test]
    fn solo_entra_lo_de_la_sesion() {
        // `viejo.rs` estaba sucio al empezar; `tocado.rs` también, pero la
        // sesión lo editó.
        let (flow, tree) = setup(
            None,
            &["viejo.rs", "tocado.rs"],
            &["viejo.rs", "tocado.rs", "nuevo.rs"],
        );
        flow.lock().expect("lock").touch(["tocado.rs".to_owned()]);
        let o = commit(&flow, &tree, r#"{"type":"feat","summary":"x"}"#);
        assert!(!o.is_error, "{}", o.head);
        let commits = tree.commits.lock().expect("lock");
        assert_eq!(commits[0].0, ["tocado.rs", "nuevo.rs"]);
    }

    #[test]
    fn errores_que_el_modelo_corrige() {
        let (flow, tree) = setup(None, &["viejo.rs"], &["viejo.rs"]);
        let o = commit(&flow, &tree, r#"{"type":"feat","summary":"x"}"#);
        assert!(
            o.is_error && o.head.contains("no hay cambios de esta sesión"),
            "{}",
            o.head
        );
        let o = commit(&flow, &tree, r#"{"type":"feat","summary":"dos\nlíneas"}"#);
        assert!(o.is_error && o.head.contains("una línea"), "{}", o.head);
        *tree.dirty.lock().expect("lock") = vec!["n.rs".into()];
        *tree.reject.lock().expect("lock") = Some("pre-commit: falló el lint".into());
        let o = commit(&flow, &tree, r#"{"type":"feat","summary":"x"}"#);
        assert!(o.is_error && o.head.contains("falló el lint"), "{}", o.head);
        let t: FlowTool<FakeTree, FakeCodeHost> =
            FlowTool::new(FlowKind::Commit, flow, tree, Err("sin remoto".into())).expect("tool");
        assert!(matches!(
            t.paths(r#"{"summary":"x"}"#),
            Err(PortError::Invalid(_))
        ));
    }

    /// Una tool que «escribe» la ruta que le pasan.
    #[derive(Debug)]
    struct Escribe(ToolSpec);

    impl ToolPort for Escribe {
        fn spec(&self) -> &ToolSpec {
            &self.0
        }
        fn paths(&self, args_json: &str) -> Result<Vec<String>, PortError> {
            Ok(vec![args_json.to_owned()])
        }
        async fn run(&self, _: ToolContext<'_>, _: &str) -> Result<ToolOutput, PortError> {
            Ok(ToolOutput {
                head: "ok".into(),
                artifact: None,
                total_bytes: 2,
                is_error: false,
            })
        }
    }

    #[test]
    fn las_tools_que_escriben_anotan_sus_rutas() {
        let (flow, tree) = setup(None, &["a.rs"], &["a.rs"]);
        let spec = ToolSpec {
            name: "fs.edit".into(),
            description: String::new(),
            input_schema_json: "{}".into(),
            class: merlin_domain::PermissionClass::Write,
        };
        let tools: Vec<Tracked<_, _, FakeCodeHost>> = with_flow(
            vec![Escribe(spec)],
            Arc::clone(&flow),
            tree,
            Err("sin remoto".into()),
        )
        .expect("tools");
        let names: Vec<&str> = tools.iter().map(|t| t.spec().name.as_str()).collect();
        assert_eq!(
            names,
            ["fs.edit", "git.commit", "pr.open", "ci.status", "ci.rerun"]
        );
        assert!(matches!(tools.first(), Some(Tracked::Base(..))));
        block_on(tools[0].run(ctx(), "a.rs")).expect("run");
        assert_eq!(
            flow.lock().expect("lock").to_stage(vec!["a.rs".into()]),
            ["a.rs"]
        );
    }
}
