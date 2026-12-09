//! `pr.open`: publicar la rama y abrir su PR sin riesgo (ADR-0021 §3).
//!
//! Lo hace el harness, en este orden, y corta en el primer problema:
//! rama (no la base ni una protegida) → validación de rama, commits, título
//! y cuerpo con la plantilla → `pre-push` del repo sin red ni token → push
//! fijo (nunca forzado) → PR nuevo o el que ya había.

use crate::{Flow, RemoteSlot, lock, output};
use merlin_domain::git_template::{Expected, Vars, Verdict};
use merlin_ports::{CodeHost, NewPullRequest, PortError, ToolOutput, WorkingTree};
use merlin_protocol::Event;
use serde::Deserialize;
use std::sync::Mutex;

/// Ramas a las que `pr.open` nunca empuja, además de la base.
pub const PROTECTED: &[&str] = &["main", "master"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PrArgs {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    scope: Option<String>,
    summary: String,
    body: String,
    #[serde(default)]
    draft: bool,
}

pub(crate) fn parse(json: &str) -> Result<PrArgs, PortError> {
    serde_json::from_str(json).map_err(|e| PortError::Invalid(format!("pr.open: {e}")))
}

fn err(text: impl Into<String>) -> Result<ToolOutput, PortError> {
    Ok(output(text.into(), true))
}

pub(crate) async fn run<W: WorkingTree, H: CodeHost>(
    flow: &Mutex<Flow>,
    tree: &W,
    remote: &RemoteSlot<H>,
    args: PrArgs,
) -> Result<ToolOutput, PortError> {
    let remote = match remote {
        Ok(r) => r,
        Err(why) => return err(format!("no puedo publicar: {why}")),
    };
    let Some(repo) = tree.origin().await? else {
        return err("la carpeta no tiene un remoto `origin` de GitHub");
    };
    let Some(branch) = tree.current_branch().await? else {
        return err("HEAD está suelto: cambia a una rama antes de publicar");
    };
    let base = tree.default_base().await?;
    if branch == base || PROTECTED.contains(&branch.as_str()) {
        return err(format!(
            "no empujo a `{branch}`: es la rama base o está protegida. Trabaja en la rama del issue"
        ));
    }
    let titles = tree.commit_titles(&base).await?;
    if titles.is_empty() {
        return err(format!(
            "`{branch}` no tiene commits nuevos sobre `{base}`: haz antes git.commit"
        ));
    }
    // Título y validación de todo lo que sale, sin red.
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
            summary: Some(args.summary.trim().to_owned()),
            issue: f.issue,
            user: f.user.clone(),
            slug: None,
        };
        let title = match f.profile.pr_title.render(&vars) {
            Ok(t) => t,
            Err(e) => return err(format!("no pude armar el título del PR: {e}")),
        };
        let refs: Vec<&str> = titles.iter().map(String::as_str).collect();
        let expected = Expected {
            user: f.user.as_deref(),
            issue: f.issue,
        };
        match f
            .profile
            .check_push(&branch, &refs, Some((&title, &args.body)), expected)
        {
            Verdict::Block(v) => {
                let list: Vec<String> = v.iter().map(ToString::to_string).collect();
                return err(format!(
                    "no publiqué: {}\nCorrige el título o el cuerpo del PR y vuelve a llamar a pr.open.",
                    list.join("\n")
                ));
            }
            Verdict::Warn(v) => (title, v),
            _ => (title, Vec::new()),
        }
    };
    if let Err(e) = tree.pre_push(&repo).await {
        return match e {
            PortError::Invalid(why) => err(why),
            other => Err(other),
        };
    }
    let sha = match tree.push(&repo, &branch, &remote.auth).await {
        Ok(sha) => sha,
        Err(PortError::Invalid(why)) => return err(why),
        Err(e) => return Err(e),
    };
    {
        let mut f = lock(flow)?;
        f.last_push = Some((repo.clone(), sha.clone()));
        f.emit(Event::Pushed {
            branch: branch.clone(),
            sha: sha.clone(),
        });
    }
    let (pr, updated) = match remote.host.find_pull_request(&repo, &branch).await? {
        Some(pr) => (pr, true),
        None => {
            let new = NewPullRequest {
                head: branch.clone(),
                base: base.clone(),
                title: title.clone(),
                body: args.body.clone(),
                draft: args.draft,
            };
            (remote.host.open_pull_request(&repo, &new).await?, false)
        }
    };
    {
        let mut f = lock(flow)?;
        f.published = true;
        f.emit(Event::PullRequestOpened {
            number: pr.number,
            url: pr.url.clone(),
            draft: args.draft && !updated,
            updated,
        });
    }
    let short = sha.get(..7).unwrap_or(&sha);
    let what = if updated {
        "ya existía: el push se sumó a él (título y cuerpo no cambian)"
    } else {
        "abierto"
    };
    let mut text = format!(
        "push de {branch} ({short}, {} commits)\nPR #{} {what}: {}",
        titles.len(),
        pr.number,
        pr.url
    );
    for w in &warnings {
        text.push_str(&format!("\naviso: {w}"));
    }
    Ok(output(text, false))
}

#[cfg(test)]
mod tests {
    use crate::{Flow, FlowKind, FlowTool, Remote, SharedFlow};
    use merlin_domain::git_template::GitProfile;
    use merlin_ports::fakes::{FakeCodeHost, FakeTree};
    use merlin_ports::{GitAuth, ToolContext, ToolOutput, ToolPort};
    use merlin_protocol::Event;
    use pollster::block_on;
    use std::path::Path;
    use std::sync::Arc;

    const BODY: &str = "Closes #167\n\n## Qué cambia\nAlgo.\n\n## Criterios de aceptación → tests\n- x\n\n## Validación\n- check.sh\n";

    struct Fx {
        flow: SharedFlow,
        tree: Arc<FakeTree>,
        host: Arc<Remote<FakeCodeHost>>,
    }

    fn fx() -> Fx {
        let tree = Arc::new(FakeTree::default());
        tree.branches
            .lock()
            .expect("lock")
            .push("yo/feat/167-pr-open".into());
        *tree.current.lock().expect("lock") = "yo/feat/167-pr-open".into();
        tree.commits.lock().expect("lock").push((
            vec!["a.rs".into()],
            "feat(flow): pr.open (#167)".into(),
            String::new(),
        ));
        Fx {
            flow: Flow::new(
                GitProfile::default(),
                Some("yo".into()),
                Some(167),
                Vec::new(),
            )
            .shared(),
            tree,
            host: Arc::new(Remote {
                host: FakeCodeHost::default(),
                auth: GitAuth::new("AUTHORIZATION: basic eA=="),
            }),
        }
    }

    impl Fx {
        fn tool(&self) -> FlowTool<FakeTree, FakeCodeHost> {
            FlowTool::new(
                FlowKind::PrOpen,
                Arc::clone(&self.flow),
                Arc::clone(&self.tree),
                Ok(Arc::clone(&self.host)),
            )
            .expect("tool")
        }

        fn open(&self, body: &str) -> ToolOutput {
            let args = serde_json::json!({
                "type": "feat", "scope": "flow", "summary": "pr.open", "body": body
            })
            .to_string();
            let ctx = ToolContext {
                workspace: Path::new("/ws"),
                head_bytes: 4096,
                timeout_ms: 1000,
            };
            block_on(self.tool().run(ctx, &args)).expect("run")
        }
    }

    #[test]
    fn publica_abre_el_pr_y_despues_no_lo_duplica() {
        let f = fx();
        assert!(!f.tool().granted("{}"), "el primero pregunta");
        let o = f.open(BODY);
        assert!(!o.is_error, "{}", o.head);
        assert!(o.head.contains("PR #1 abierto"), "{}", o.head);
        let pushes = f.tree.pushes.lock().expect("lock").clone();
        assert_eq!(
            pushes,
            [(
                "farelosoft/merlin".to_owned(),
                "yo/feat/167-pr-open".to_owned(),
                "AUTHORIZATION: basic eA==".to_owned()
            )]
        );
        assert!(f.tool().granted("{}"), "los siguientes no preguntan");
        let o = f.open(BODY);
        assert!(o.head.contains("PR #1 ya existía"), "{}", o.head);
        let kinds: Vec<&str> = f
            .flow
            .lock()
            .expect("lock")
            .take_events()
            .iter()
            .map(Event::kind)
            .collect();
        assert_eq!(
            kinds,
            ["Pushed", "PullRequestOpened", "Pushed", "PullRequestOpened"]
        );
    }

    #[test]
    fn no_empuja_a_la_base_ni_a_una_protegida() {
        let f = fx();
        for b in ["main", "master"] {
            *f.tree.current.lock().expect("lock") = b.into();
            let o = f.open(BODY);
            assert!(o.is_error && o.head.contains("no empujo"), "{}", o.head);
        }
        assert!(f.tree.pushes.lock().expect("lock").is_empty());
    }

    #[test]
    fn cuerpo_sin_la_plantilla_no_publica() {
        let f = fx();
        let o = f.open("solo texto");
        assert!(o.is_error && o.head.contains("Closes #167"), "{}", o.head);
        assert!(f.tree.pushes.lock().expect("lock").is_empty());
    }

    #[test]
    fn el_pre_push_que_rechaza_corta_antes_del_push() {
        let f = fx();
        *f.tree.reject_push.lock().expect("lock") = Some("tests rojos".into());
        let o = f.open(BODY);
        assert!(o.is_error && o.head.contains("tests rojos"), "{}", o.head);
        assert!(f.tree.pushes.lock().expect("lock").is_empty());
    }

    #[test]
    fn sin_commits_o_sin_token_lo_dice() {
        let f = fx();
        f.tree.commits.lock().expect("lock").clear();
        let o = f.open(BODY);
        assert!(o.is_error && o.head.contains("git.commit"), "{}", o.head);
        let t: FlowTool<FakeTree, FakeCodeHost> = FlowTool::new(
            FlowKind::PrOpen,
            Arc::clone(&f.flow),
            Arc::clone(&f.tree),
            Err("conecta GitHub con `merlin github connect`".into()),
        )
        .expect("tool");
        let ctx = ToolContext {
            workspace: Path::new("/ws"),
            head_bytes: 4096,
            timeout_ms: 1000,
        };
        let args = r#"{"type":"feat","summary":"x","body":"y"}"#;
        let o = block_on(t.run(ctx, args)).expect("run");
        assert!(
            o.is_error && o.head.contains("merlin github connect"),
            "{}",
            o.head
        );
    }

    #[test]
    fn ci_status_y_rerun_sobre_el_ultimo_push() {
        use merlin_ports::{CheckConclusion, CheckRun, CheckStatus};
        let f = fx();
        let ctx = ToolContext {
            workspace: Path::new("/ws"),
            head_bytes: 4096,
            timeout_ms: 1000,
        };
        let tool = |k| {
            FlowTool::new(
                k,
                Arc::clone(&f.flow),
                Arc::clone(&f.tree),
                Ok(Arc::clone(&f.host)),
            )
            .expect("tool")
        };
        let o = block_on(tool(FlowKind::CiStatus).run(ctx, "{}")).expect("run");
        assert!(o.is_error && o.head.contains("pr.open"), "{}", o.head);
        assert!(!f.open(BODY).is_error);
        let sha = format!("{:040x}", 1);
        f.host.host.ci.checks.lock().expect("lock").insert(
            sha,
            vec![
                CheckRun {
                    id: 7,
                    name: "test".into(),
                    status: CheckStatus::Completed,
                    conclusion: Some(CheckConclusion::Failure),
                },
                CheckRun {
                    id: 8,
                    name: "fmt".into(),
                    status: CheckStatus::Completed,
                    conclusion: Some(CheckConclusion::Success),
                },
            ],
        );
        f.host.host.ci.logs.lock().expect("lock").insert(
            7,
            "compilando…\nerror: falló a_rs::suma\ntoken ghp_abcdefghijklmnopqrstuvwxyz0123456789"
                .into(),
        );
        let o = block_on(tool(FlowKind::CiStatus).run(ctx, "{}")).expect("run");
        assert!(
            o.head
                .starts_with("0000000: 1 ok · 1 fallaron (test) · 0 en curso"),
            "{}",
            o.head
        );
        assert!(
            o.head.contains("--- cola del log de test ---"),
            "{}",
            o.head
        );
        assert!(o.head.contains("falló a_rs::suma"), "{}", o.head);
        assert!(
            !o.head.contains("ghp_abcdef"),
            "el log sale redactado: {}",
            o.head
        );
        let o = block_on(tool(FlowKind::CiRerun).run(ctx, r#"{"check_id":7}"#)).expect("run");
        assert!(!o.is_error, "{}", o.head);
        assert_eq!(f.host.host.ci.reruns(), [7]);
    }
}
