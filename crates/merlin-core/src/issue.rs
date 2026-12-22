//! Empezar una sesión desde un issue (ADR-0021 §7): lo determinista lo hace
//! el harness antes de que el modelo vea nada. Exige la carpeta limpia, lee
//! el issue, arma el nombre de la rama con la plantilla (ADR-0015) y la crea
//! desde la base. Devuelve los eventos para la sesión y el primer mensaje.

use merlin_domain::git_template::GitProfile;
use merlin_ports::{BranchSwitch, Issue, IssueTracker, PortError, RepoRef, WorkingTree};
use merlin_protocol::Event;

/// Archivos sucios que se nombran en el error; el resto se cuenta.
const SHOW_DIRTY: usize = 10;

#[derive(Debug, thiserror::Error)]
pub enum IssueError {
    #[error("la carpeta no tiene un remoto `origin` de GitHub: no sé de qué repo es el issue")]
    NoRepo,
    #[error("{}", dirty_message(.0))]
    Dirty(Vec<String>),
    #[error("la plantilla de ramas no sirve para este issue: {0}")]
    Template(String),
    #[error(transparent)]
    Port(#[from] PortError),
}

fn dirty_message(files: &[String]) -> String {
    let mut shown: Vec<&str> = files.iter().take(SHOW_DIRTY).map(String::as_str).collect();
    let more = files.len().saturating_sub(SHOW_DIRTY);
    if more > 0 {
        shown.push("…");
    }
    let tail = if more > 0 {
        format!(" ({more} más)")
    } else {
        String::new()
    };
    format!(
        "la carpeta tiene cambios sin commit: {}{tail}. Haz commit o stash antes de empezar desde un issue; no creé la rama",
        shown.join(", ")
    )
}

/// Lo que dejó listo el harness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueStart {
    pub repo: RepoRef,
    pub issue: Issue,
    pub branch: BranchSwitch,
    /// `{user}` con el que se armó la rama.
    pub user: String,
    /// Archivos sin rastrear que quedaron en la carpeta: no bloquean.
    pub untracked: Vec<String>,
}

/// Cómo empieza el primer mensaje de una sesión desde un issue.
pub(crate) const PROMPT_HEAD: &str = "Trabaja en el issue #";

/// El issue como dato para el modelo: qué trabajar, enlace y cuerpo. `repo`
/// es `dueño/nombre`.
pub fn issue_text(number: u64, repo: &str, title: &str, url: &str, body: &str) -> String {
    let body = body.trim();
    let body = if body.is_empty() {
        "(el issue no tiene descripción)"
    } else {
        body
    };
    format!("{PROMPT_HEAD}{number} de {repo}: {title}\n{url}\n\n{body}")
}

/// Lo que pide el primer mensaje de una HU sin refinar (ADR-0023 §0).
pub const DEFINE: &str = "Antes de construir, acordemos los criterios (fase Definir: por ahora solo puedes leer). Lee la HU, su padre y el ADR/HLD que enlaza; contrasta lo que pide con el código. Después hazle a la persona preguntas concretas, cada una con tu propuesta, y llama a criteria.propose con criterios medibles (verificables con evidencia en el cambio), el alcance y las decisiones. Si la persona corrige, ajusta y vuelve a proponer. Cuando apruebe, se habilita escribir.";

impl IssueStart {
    /// La marca de la HU si ya está refinada: marca válida y etiqueta
    /// `refinada` (ADR-0023 §0). Entonces no pasa por Definir.
    pub fn refined(&self) -> Option<merlin_domain::refine::Mark> {
        let labeled = self
            .issue
            .labels
            .iter()
            .any(|l| l == merlin_domain::refine::LABEL);
        labeled
            .then(|| merlin_domain::refine::agreed(&self.issue.body))
            .flatten()
    }

    /// Empieza en Definir: la HU no está refinada.
    pub fn defining(&self) -> bool {
        self.refined().is_none()
    }

    /// `IssueLoaded`, `BranchCreated` y, si la HU ya está refinada,
    /// `CriteriaAgreed` con quién y cuándo aprobó (de su marca).
    pub fn events(&self) -> Vec<Event> {
        let mut out = vec![
            Event::IssueLoaded {
                repo: format!("{}/{}", self.repo.owner, self.repo.name),
                number: self.issue.number,
                title: self.issue.title.clone(),
                url: self.issue.url.clone(),
                body: Some(self.issue.body.clone()),
            },
            Event::BranchCreated {
                name: self.branch.name.clone(),
                base: self.branch.base.clone(),
                existed: self.branch.existed,
            },
        ];
        if let Some(mark) = self.refined() {
            out.push(Event::CriteriaAgreed {
                criteria: merlin_domain::refine::agreed_texts(&self.issue.body),
                scope: String::new(),
                decisions: Vec::new(),
                issue: Some(self.issue.number),
                approved_by: mark.by,
                at: merlin_domain::refine::ms_of(&mark.date).unwrap_or(0),
            });
        }
        out
    }

    /// El primer mensaje: el issue tal cual, con dónde se trabaja.
    pub fn prompt(&self) -> String {
        let rama = if self.branch.existed {
            format!("Sigues en la rama `{}`, que ya existía.", self.branch.name)
        } else {
            format!(
                "Estás en la rama `{}`, recién creada desde `{}`.",
                self.branch.name, self.branch.base
            )
        };
        let issue = issue_text(
            self.issue.number,
            &format!("{}/{}", self.repo.owner, self.repo.name),
            &self.issue.title,
            &self.issue.url,
            &self.issue.body,
        );
        let mut out = format!("{issue}\n\n{rama}");
        if !self.untracked.is_empty() {
            let shown: Vec<&str> = self
                .untracked
                .iter()
                .take(SHOW_DIRTY)
                .map(String::as_str)
                .collect();
            let more = self.untracked.len().saturating_sub(SHOW_DIRTY);
            let more = if more > 0 {
                format!(" y {more} más")
            } else {
                String::new()
            };
            out.push_str(&format!(
                "\n\nAviso: hay archivos sin seguimiento que no son del issue: {}{more}. No los incluyas en los commits.",
                shown.join(", ")
            ));
        }
        if self.defining() {
            out.push_str("\n\n");
            out.push_str(DEFINE);
        }
        out
    }
}

/// El `{type}` de la rama: por las etiquetas del issue o el principio del
/// título; si no dice nada, `feat`. Siempre uno de `types`.
pub fn branch_kind(issue: &Issue, types: &[String]) -> String {
    let by_label = issue.labels.iter().find_map(|l| {
        Some(match l.to_lowercase().as_str() {
            "bug" | "fix" => "fix",
            "documentation" | "docs" => "docs",
            "refactor" => "refactor",
            "performance" | "perf" => "perf",
            "test" | "tests" => "test",
            "ci" => "ci",
            "chore" => "chore",
            _ => return None,
        })
    });
    let title = issue.title.to_lowercase();
    let by_title = [
        ("bug", "fix"),
        ("fix", "fix"),
        ("docs", "docs"),
        ("perf", "perf"),
        ("refactor", "refactor"),
        ("test", "test"),
        ("ci", "ci"),
        ("chore", "chore"),
        ("spike", "docs"),
    ]
    .into_iter()
    .find(|(p, _)| {
        title
            .strip_prefix(p)
            .is_some_and(|rest| rest.starts_with([':', '(', ' ']))
    })
    .map(|(_, k)| k);
    let want = by_label.or(by_title).unwrap_or("feat");
    if types.iter().any(|t| t == want) {
        want.to_owned()
    } else {
        types.first().cloned().unwrap_or_else(|| want.to_owned())
    }
}

/// Deja todo listo para trabajar el issue `number`: carpeta limpia, issue
/// leído y rama creada (o retomada). Si algo falla, no se cambió de rama.
pub async fn start_from_issue<W: WorkingTree, I: IssueTracker>(
    tree: &W,
    issues: &I,
    profile: &GitProfile,
    user: &str,
    kind: Option<&str>,
    number: u64,
) -> Result<IssueStart, IssueError> {
    let repo = tree.origin().await?.ok_or(IssueError::NoRepo)?;
    // Primero lo local: sin red no se pierde tiempo si la carpeta está sucia.
    // Los sin rastrear (`.idea/`, notas) no se pierden al cambiar de rama:
    // solo se avisan. Si la rama nueva pisara alguno, `git switch` se niega.
    let untracked = tree.untracked().await?;
    let dirty: Vec<String> = tree
        .dirty()
        .await?
        .into_iter()
        .filter(|f| !untracked.contains(f))
        .collect();
    if !dirty.is_empty() {
        return Err(IssueError::Dirty(dirty));
    }
    let issue = issues.issue(&repo, number).await?;
    let kind = match kind {
        Some(k) if profile.types.iter().any(|t| t == k) => k.to_owned(),
        Some(k) => {
            return Err(IssueError::Template(format!(
                "el tipo `{k}` no está en la lista ({})",
                profile.types.join(", ")
            )));
        }
        None => branch_kind(&issue, &profile.types),
    };
    let name = profile
        .branch_name(user, &kind, number, &issue.title)
        .map_err(|e| IssueError::Template(e.to_string()))?;
    let base = tree.default_base().await?;
    let branch = tree.switch_branch(&name, &base).await?;
    Ok(IssueStart {
        repo,
        issue,
        branch,
        user: user.to_owned(),
        untracked,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_ports::fakes::{FakeIssues, FakeTree};
    use pollster::block_on;

    fn issue(n: u64, title: &str, labels: &[&str]) -> Issue {
        Issue {
            number: n,
            title: title.into(),
            body: "Como persona…\n\n## Criterios\n- [ ] algo".into(),
            labels: labels.iter().map(|l| (*l).into()).collect(),
            open: true,
            url: format!("https://github.com/farelosoft/merlin/issues/{n}"),
            parent: None,
        }
    }

    fn issues(list: &[Issue]) -> FakeIssues {
        let f = FakeIssues::default();
        for i in list {
            f.issues.lock().expect("lock").insert(i.number, i.clone());
        }
        f
    }

    #[test]
    fn crea_la_rama_con_la_plantilla_y_arma_el_mensaje() {
        let tree = FakeTree::default();
        let tracker = issues(&[issue(165, "HU: empezar una sesión desde un issue", &[])]);
        let s = block_on(start_from_issue(
            &tree,
            &tracker,
            &GitProfile::default(),
            "victorfrl",
            None,
            165,
        ))
        .expect("start");
        assert_eq!(
            s.branch.name,
            "victorfrl/feat/165-hu-empezar-una-sesion-desde-un-issue"
        );
        assert_eq!(s.branch.base, "main");
        assert!(!s.branch.existed);
        assert_eq!(*tree.current.lock().expect("lock"), s.branch.name);
        let p = s.prompt();
        assert!(
            p.starts_with("Trabaja en el issue #165 de farelosoft/merlin: HU: empezar"),
            "{p}"
        );
        assert!(p.contains("## Criterios"), "{p}");
        assert!(p.contains("recién creada desde `main`"), "{p}");
        let kinds: Vec<_> = s.events().iter().map(Event::kind).collect();
        assert_eq!(kinds, ["IssueLoaded", "BranchCreated"]);
        // El cuerpo va como dato (ADR-0023 §1): de ahí salen los criterios.
        let evs = s.events();
        assert_eq!(merlin_protocol::criteria_of(&evs).len(), 1);
        // Sin refinar: empieza en Definir y el mensaje lo pide (ADR-0023 §0).
        assert!(s.defining());
        assert!(p.ends_with(DEFINE), "{p}");
    }

    #[test]
    fn una_hu_refinada_entra_directo_con_quien_y_cuando_aprobo() {
        use merlin_domain::refine::{Agreement, body};
        let crit = vec!["Exporta a CSV.".to_owned(), "Con encabezados.".to_owned()];
        let (refined, _) = body(
            "Como persona…",
            &Agreement {
                criteria: &crit,
                scope: "",
                decisions: &[],
                by: "fabio",
                date: "2026-12-18",
            },
        );
        let mut i = issue(243, "HU: refinar", &["refinada"]);
        i.body = refined;
        let start = |i: &Issue| {
            block_on(start_from_issue(
                &FakeTree::default(),
                &issues(std::slice::from_ref(i)),
                &GitProfile::default(),
                "yo",
                None,
                243,
            ))
            .expect("start")
        };
        let s = start(&i);
        assert!(!s.defining());
        assert!(!s.prompt().contains(DEFINE));
        let evs = s.events();
        assert!(
            matches!(evs.last(), Some(Event::CriteriaAgreed { criteria, approved_by, at, .. })
            if *criteria == crit && approved_by == "fabio" && *at == 1_797_552_000_000)
        );
        // Sin la etiqueta, o con los criterios editados a mano, no cuenta.
        let mut sin_etiqueta = i.clone();
        sin_etiqueta.labels.clear();
        assert!(start(&sin_etiqueta).defining());
        let mut editada = i.clone();
        editada.body = editada.body.replace("Exporta a CSV.", "Exporta a TSV.");
        assert!(start(&editada).defining());
    }

    #[test]
    fn carpeta_sucia_no_crea_la_rama_y_dice_que_hay() {
        let tree = FakeTree::default();
        *tree.dirty.lock().expect("lock") = (0..12).map(|i| format!("f{i}.rs")).collect();
        let tracker = issues(&[issue(1, "x", &[])]);
        let e = block_on(start_from_issue(
            &tree,
            &tracker,
            &GitProfile::default(),
            "yo",
            None,
            1,
        ))
        .expect_err("sucia");
        let msg = e.to_string();
        assert!(
            msg.contains("f0.rs, f1.rs") && msg.contains("(2 más)"),
            "{msg}"
        );
        assert_eq!(*tree.current.lock().expect("lock"), "main");
        assert_eq!(tree.branches.lock().expect("lock").len(), 1);
    }

    #[test]
    fn sin_seguimiento_no_bloquea_y_se_avisa() {
        // #207: `.idea/` del IDE no frena; un cambio rastreado sí.
        let tree = FakeTree::default();
        *tree.dirty.lock().expect("lock") = vec![".idea/".into()];
        *tree.untracked.lock().expect("lock") = vec![".idea/".into()];
        let tracker = issues(&[issue(1, "x", &[])]);
        let p = GitProfile::default();
        let s = block_on(start_from_issue(&tree, &tracker, &p, "yo", None, 1)).expect("start");
        assert_eq!(s.untracked, [".idea/"]);
        assert!(
            s.prompt()
                .contains("sin seguimiento que no son del issue: .idea/")
        );
        *tree.current.lock().expect("lock") = "main".into();
        tree.dirty.lock().expect("lock").push("src/a.rs".into());
        let e = block_on(start_from_issue(&tree, &tracker, &p, "yo", None, 1)).expect_err("sucia");
        let msg = e.to_string();
        assert!(msg.contains("src/a.rs") && !msg.contains(".idea/"), "{msg}");
    }

    #[test]
    fn errores_sin_repo_issue_inexistente_y_tipo_raro() {
        let mut tree = FakeTree::default();
        let tracker = issues(&[issue(1, "x", &[])]);
        let p = GitProfile::default();
        let e = block_on(start_from_issue(&tree, &tracker, &p, "yo", None, 2)).expect_err("no hay");
        assert!(matches!(e, IssueError::Port(PortError::NotFound(_))), "{e}");
        let e = block_on(start_from_issue(
            &tree,
            &tracker,
            &p,
            "yo",
            Some("feature"),
            1,
        ))
        .expect_err("tipo");
        assert!(e.to_string().contains("feature"), "{e}");
        tree.origin = None;
        let e =
            block_on(start_from_issue(&tree, &tracker, &p, "yo", None, 1)).expect_err("sin repo");
        assert!(matches!(e, IssueError::NoRepo));
    }

    #[test]
    fn retoma_la_rama_si_ya_existe() {
        let tree = FakeTree::default();
        tree.branches
            .lock()
            .expect("lock")
            .push("yo/fix/3-bug-se-cae".into());
        let tracker = issues(&[issue(3, "Bug: se cae", &[])]);
        let s = block_on(start_from_issue(
            &tree,
            &tracker,
            &GitProfile::default(),
            "yo",
            None,
            3,
        ))
        .expect("start");
        assert!(s.branch.existed);
        assert!(s.prompt().contains("que ya existía"));
    }

    #[test]
    fn tipo_por_etiqueta_o_titulo() {
        let types = GitProfile::default().types;
        let k = |t: &str, l: &[&str]| branch_kind(&issue(1, t, l), &types);
        assert_eq!(k("HU: algo", &[]), "feat");
        assert_eq!(k("algo", &["bug"]), "fix");
        assert_eq!(k("Bug: se cae", &[]), "fix");
        assert_eq!(k("docs(design): x", &[]), "docs");
        assert_eq!(k("Spike: medir", &[]), "docs");
        assert_eq!(k("perf(gemini): x", &["enhancement"]), "perf");
        assert_eq!(k("Fixture nueva", &[]), "feat", "«Fixture» no es fix");
        // Un tipo que el perfil no tiene cae en el primero de la lista.
        assert_eq!(
            branch_kind(&issue(1, "Bug: x", &[]), &["feat".into()]),
            "feat"
        );
    }
}
