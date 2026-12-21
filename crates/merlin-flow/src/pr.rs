//! `pr.open`: publicar la rama y abrir su PR sin riesgo (ADR-0021 §3).
//!
//! Lo hace el harness, en este orden, y corta en el primer problema:
//! rama (no la base ni una protegida) → validación de rama, commits, título
//! y cuerpo con la plantilla → `pre-push` del repo sin red ni token → push
//! fijo (nunca forzado) → PR nuevo o el que ya había.

use crate::{Flow, RemoteSlot, criteria, lock, output};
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
    // La huella se mide antes de tomar el lock: es git, puede tardar. Sin
    // una revisión de Melba de este cambio no se publica (#261), y con ella
    // el harness escribe las casillas de criterios (ADR-0023 §5).
    let now = tree.change_hash().await.ok();
    let has_criteria = !lock(flow)?.criteria.is_empty();
    let (body, unverified) = write_criteria(flow, &args.body, now.as_deref())?;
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
            .check_push(&branch, &refs, Some((&title, &body)), expected)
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
    // Lo barato primero: el título y el cuerpo se corrigen sin esperar a
    // Melba.
    if let Some(why) = review_gate(flow, now.as_deref())? {
        return err(why);
    }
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
    // El PR que ya existía conserva su cuerpo (alguien pudo editarlo): solo
    // se reescribe su sección de criterios.
    let mut rewrote = false;
    let (pr, updated) = match remote.host.find_pull_request(&repo, &branch).await? {
        Some(pr) => {
            if has_criteria {
                let (fresh, _) = write_criteria(flow, &pr.body, now.as_deref())?;
                if fresh.trim_end() != pr.body.trim_end() {
                    remote
                        .host
                        .update_pull_request_body(&repo, pr.number, &fresh)
                        .await?;
                    rewrote = true;
                }
            }
            (pr, true)
        }
        None => {
            let new = NewPullRequest {
                head: branch.clone(),
                base: base.clone(),
                title: title.clone(),
                body: body.clone(),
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
    let what = match (updated, rewrote) {
        (true, true) => {
            "ya existía: el push se sumó a él y se reescribieron sus casillas de criterios (el resto del título y del cuerpo no cambia)"
        }
        (true, false) => "ya existía: el push se sumó a él (título y cuerpo no cambian)",
        _ => "abierto",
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
    if unverified {
        text.push_str("\nlos criterios no se verificaron: pide una revisión con Melba");
    }
    Ok(output(text, false))
}

/// Lo que Melba pide antes de publicar (#261): `None` si se puede. Sin una
/// revisión de la huella de ahora, la pide (el daemon la lanza al terminar
/// el turno y le cuenta el resultado al agente); si la revisión rechazó el
/// cambio, dice por qué.
fn review_gate(flow: &Mutex<Flow>, now: Option<&str>) -> Result<Option<String>, PortError> {
    let mut f = lock(flow)?;
    let Some(now) = now else {
        return Ok(Some(
            "no pude medir el cambio para saber si Melba lo revisó: no publico. Revisa que la carpeta sea un repo git".into(),
        ));
    };
    if f.waived.as_deref() == Some(now) {
        return Ok(None);
    }
    match &f.review {
        Some(r) if r.hash.as_deref() == Some(now) => Ok(r.blocked.as_ref().map(|why| {
            format!(
                "Melba rechazó este cambio: no publico.\n{why}\nCorrige lo que dice, haz git.commit y vuelve a llamar a pr.open: el cambio nuevo se revisa solo."
            )
        })),
        _ => {
            let already = f.reviewing;
            f.asked = Some(now.to_owned());
            Ok(Some(format!(
                "esperando la revisión de Melba: no publico un cambio sin revisar. {} Termina el turno ahora y no vuelvas a llamar a pr.open: cuando Melba termine, te llega su resultado y sigues desde ahí.",
                if already {
                    "Melba ya lo está revisando."
                } else {
                    "Al terminar este turno, Melba revisa el cambio."
                }
            )))
        }
    }
}

/// El cuerpo con la sección de criterios escrita desde la revisión, si su
/// huella es `now` (ADR-0023 §5). Sin huella medida, nada queda verificado.
fn write_criteria(
    flow: &Mutex<Flow>,
    body: &str,
    now: Option<&str>,
) -> Result<(String, bool), PortError> {
    let f = lock(flow)?;
    let review = f
        .review
        .as_ref()
        .filter(|r| now.is_some() && r.hash.as_deref() == now)
        .map(|r| r.criteria.as_slice());
    let (heading, next) = criteria::template_headings(&f.profile.pr_body);
    let w = criteria::write(body, &f.criteria, review, &heading, next.as_deref());
    Ok((w.body, w.unverified))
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
        let mut flow = Flow::new(
            GitProfile::default(),
            Some("yo".into()),
            Some(167),
            Vec::new(),
        );
        // Una revisión de Melba al día y sin rechazo: lo de siempre.
        flow.note_review(Some("h0".into()), Vec::new(), None);
        Fx {
            flow: flow.shared(),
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

    fn with_criteria(f: &Fx) {
        use merlin_domain::criteria::Criterion;
        f.flow.lock().expect("lock").set_criteria(vec![
            Criterion {
                n: 1,
                text: "C1. Abre el PR.".into(),
            },
            Criterion {
                n: 2,
                text: "C2. Con la fixture.".into(),
            },
        ]);
    }

    fn review(f: &Fx, hash: &str) {
        use merlin_domain::Location;
        use merlin_protocol::{CriterionResult, CriterionStatus};
        f.flow.lock().expect("lock").note_review(
            Some(hash.into()),
            vec![
                CriterionResult {
                    evidence: Some(Location::new("src/pr.rs", 40).expect("loc")),
                    why: "abre".into(),
                    ..CriterionResult::new(1, CriterionStatus::Met)
                },
                CriterionResult {
                    why: "arma el error a mano".into(),
                    ..CriterionResult::new(2, CriterionStatus::Unclear)
                },
            ],
            None,
        );
    }

    const MARKED: &str = "Closes #167\n\n## Qué cambia\nAlgo.\n\n## Criterios de aceptación → tests\n- [x] C1 hecho\n- [x] C2 hecho\n\n## Validación\n- [x] check.sh\n";

    fn published(f: &Fx) -> String {
        f.host.host.opened().pop().expect("PR abierto").body
    }

    #[test]
    fn con_la_revision_al_dia_el_harness_escribe_las_casillas() {
        let f = fx();
        with_criteria(&f);
        review(&f, "h0");
        let o = f.open(MARKED);
        assert!(!o.is_error, "{}", o.head);
        assert!(!o.head.contains("no se verificaron"), "{}", o.head);
        let body = published(&f);
        assert!(
            body.contains(
                "## Criterios de aceptación → tests\n- [x] C1. Abre el PR. (src/pr.rs:40)\n- [ ] C2. Con la fixture. · sin evidencia: arma el error a mano\n\n## Validación\n- [x] check.sh"
            ),
            "{body}"
        );
        assert!(!body.contains("C1 hecho"), "{body}");
    }

    /// Sin revisión de Melba de la huella de ahora.
    fn unreviewed() -> Fx {
        let f = fx();
        f.flow.lock().expect("lock").review = None;
        f
    }

    #[test]
    fn sin_revision_o_de_otro_cambio_no_publica_y_la_pide() {
        for hash in [None, Some("otro")] {
            let f = unreviewed();
            if let Some(h) = hash {
                review(&f, h);
            }
            let o = f.open(BODY);
            assert!(o.is_error, "{}", o.head);
            assert!(
                o.head.contains("esperando la revisión de Melba")
                    && o.head.contains("no vuelvas a llamar a pr.open"),
                "{}",
                o.head
            );
            assert!(f.tree.pushes.lock().expect("lock").is_empty(), "no empujó");
            assert!(f.host.host.opened().is_empty(), "no abrió el PR");
            // El daemon toma la huella pedida una sola vez y queda esperando
            // el resultado para contárselo al agente.
            let mut flow = f.flow.lock().expect("lock");
            assert_eq!(flow.take_asked().as_deref(), Some("h0"));
            assert_eq!(flow.take_asked(), None);
            assert!(flow.note_review(Some("h0".into()), Vec::new(), None));
            assert!(!flow.note_review(Some("h0".into()), Vec::new(), None));
        }
    }

    #[test]
    fn con_una_revision_en_curso_dice_que_melba_ya_revisa() {
        let f = unreviewed();
        f.flow.lock().expect("lock").reviewing();
        let o = f.open(BODY);
        assert!(
            o.is_error && o.head.contains("Melba ya lo está revisando"),
            "{}",
            o.head
        );
    }

    #[test]
    fn con_la_revision_al_dia_publica_y_si_rechazo_dice_por_que() {
        let f = unreviewed();
        f.flow.lock().expect("lock").note_review(
            Some("h0".into()),
            Vec::new(),
            Some("[high] src/a.rs:3 · se ignora el error".into()),
        );
        let o = f.open(BODY);
        assert!(o.is_error, "{}", o.head);
        assert!(
            o.head.contains("Melba rechazó este cambio") && o.head.contains("se ignora el error"),
            "{}",
            o.head
        );
        assert!(f.tree.pushes.lock().expect("lock").is_empty());
        // Corregido y revisado otra vez sin rechazo: publica.
        *f.tree.change_hash.lock().expect("lock") = "h1".into();
        let o = f.open(BODY);
        assert!(o.head.contains("esperando la revisión"), "{}", o.head);
        f.flow
            .lock()
            .expect("lock")
            .note_review(Some("h1".into()), Vec::new(), None);
        let o = f.open(BODY);
        assert!(
            !o.is_error && o.head.contains("PR #1 abierto"),
            "{}",
            o.head
        );
    }

    #[test]
    fn un_cambio_que_melba_no_puede_revisar_se_publica() {
        let f = unreviewed();
        assert!(f.open(BODY).is_error);
        let asked = f.flow.lock().expect("lock").take_asked().expect("pedida");
        f.flow.lock().expect("lock").waive_review(asked);
        let o = f.open(BODY);
        assert!(!o.is_error, "{}", o.head);
    }

    #[test]
    fn el_cuerpo_mal_armado_se_dice_antes_de_esperar_a_melba() {
        let f = unreviewed();
        let o = f.open("solo texto");
        assert!(o.is_error && o.head.contains("Closes #167"), "{}", o.head);
        assert_eq!(f.flow.lock().expect("lock").take_asked(), None);
    }

    #[test]
    fn la_revision_de_antes_del_commit_vale_si_el_contenido_es_el_mismo() {
        // La huella es del contenido: el commit no la cambia (lo prueba
        // `GitTree::change_hash` en merlin-git); aquí, que se compare la
        // huella y no `HEAD`.
        let f = fx();
        with_criteria(&f);
        review(&f, "h0");
        f.tree.commits.lock().expect("lock").push((
            vec!["b.rs".into()],
            "feat(flow): otro (#167)".into(),
            String::new(),
        ));
        let o = f.open(MARKED);
        assert!(!o.head.contains("no se verificaron"), "{}", o.head);
        assert!(published(&f).contains("- [x] C1. Abre el PR."));
        // Si el contenido cambió después de la revisión, ya no vale.
        let g = fx();
        with_criteria(&g);
        review(&g, "h0");
        *g.tree.change_hash.lock().expect("lock") = "h1".into();
        assert!(
            g.open(MARKED)
                .head
                .contains("esperando la revisión de Melba")
        );
    }

    #[test]
    fn con_el_pr_abierto_reescribe_solo_las_casillas_de_su_cuerpo() {
        let f = fx();
        with_criteria(&f);
        // Primero con una revisión que no respondió los criterios: salen
        // sin verificar.
        let o = f.open(MARKED);
        assert!(!o.is_error, "{}", o.head);
        let first = f.host.host.body_of(1).expect("PR");
        assert!(
            first.contains("C1. Abre el PR. · sin evidencia: sin verificar"),
            "{first}"
        );
        // Alguien edita el PR en GitHub; el cuerpo que manda el modelo
        // después no lo pisa.
        let edited = f
            .host
            .host
            .body_of(1)
            .expect("PR")
            .replace("Algo.", "Algo, editado a mano.");
        block_on(merlin_ports::CodeHost::update_pull_request_body(
            &f.host.host,
            &merlin_ports::RepoRef {
                owner: "farelosoft".into(),
                name: "merlin".into(),
            },
            1,
            &edited,
        ))
        .expect("editar");
        review(&f, "h0");
        let o = f.open(MARKED);
        assert!(
            o.head
                .contains("se reescribieron sus casillas de criterios"),
            "{}",
            o.head
        );
        let body = f.host.host.body_of(1).expect("PR");
        assert!(body.contains("Algo, editado a mano."), "{body}");
        assert!(
            body.contains("- [x] C1. Abre el PR. (src/pr.rs:40)"),
            "{body}"
        );
        assert!(!body.contains("(sin verificar)"), "{body}");
        // Otra vez con lo mismo: no hay nada que reescribir.
        let o = f.open(MARKED);
        assert!(
            o.head.contains("(título y cuerpo no cambian)"),
            "{}",
            o.head
        );
    }

    #[test]
    fn sin_criterios_la_seccion_queda_como_la_escribio_el_modelo() {
        let f = fx();
        let o = f.open(MARKED);
        assert!(!o.head.contains("no se verificaron"), "{}", o.head);
        assert_eq!(published(&f), MARKED);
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
