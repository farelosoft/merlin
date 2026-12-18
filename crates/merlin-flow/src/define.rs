//! `criteria.propose` (ADR-0023 §0, HU #243): el agente propone los
//! criterios de la HU y la persona los aprueba, corrige o salta. La tool
//! solo corre si la persona aprobó (siempre pregunta: `HUMAN_ONLY`); corregir
//! es negarla con un texto, que le llega al modelo, y saltar lo resuelve el
//! cliente con [`crate::Flow::skip`].
//!
//! Al aprobar: `CriteriaAgreed`, se habilita construir y el harness deja la
//! HU refinada en el tracker ([`crate::refine`]). El modelo no manda ni
//! recibe el cuerpo del issue.

use crate::{Flow, RemoteSlot, lock, output, refine};
use merlin_domain::refine::Agreement;
use merlin_ports::{IssueTracker, PortError, ToolOutput, WorkingTree};
use serde::Deserialize;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProposeArgs {
    pub criteria: Vec<String>,
    pub scope: String,
    #[serde(default)]
    pub decisions: Vec<String>,
    /// Lo que la persona ve junto a la propuesta; la tool no lo usa.
    #[serde(default)]
    #[allow(dead_code)]
    pub questions: Vec<String>,
}

pub(crate) fn parse(json: &str) -> Result<ProposeArgs, PortError> {
    let a: ProposeArgs = serde_json::from_str(json)
        .map_err(|e| PortError::Invalid(format!("criteria.propose: {e}")))?;
    let criteria: Vec<String> = a
        .criteria
        .iter()
        .map(|c| c.trim().to_owned())
        .filter(|c| !c.is_empty())
        .collect();
    if criteria.is_empty() {
        return Err(PortError::Invalid(
            "criteria.propose: hace falta al menos un criterio".into(),
        ));
    }
    Ok(ProposeArgs { criteria, ..a })
}

pub(crate) async fn run<W: WorkingTree, H: IssueTracker>(
    flow: &Mutex<Flow>,
    tree: &W,
    remote: &RemoteSlot<H>,
    args: ProposeArgs,
) -> Result<ToolOutput, PortError> {
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    let (issue, by, in_batch) = {
        let mut f = lock(flow)?;
        if !f.defining() || f.batch().is_some_and(|b| b.current().is_none()) {
            return Ok(output(
                "los criterios ya están acordados: no hay nada que proponer".into(),
                true,
            ));
        }
        let by = f.user.clone().unwrap_or_else(|| "persona".into());
        f.agree(
            args.criteria.clone(),
            args.scope.clone(),
            args.decisions.clone(),
            by.clone(),
            at,
        );
        (f.issue, by, f.batch().is_some())
    };
    let n = args.criteria.len();
    let crits = if n == 1 { "criterio" } else { "criterios" };
    let mut text = if in_batch {
        format!("la persona aprobó {n} {crits} de esta HU")
    } else {
        format!("la persona aprobó {n} {crits}: ya puedes escribir, hacer commits y publicar")
    };
    let Some(number) = issue else {
        return Ok(output(text, false));
    };
    let (refined, complete) = match (remote, tree.origin().await) {
        (Ok(r), Ok(Some(repo))) => {
            let date = merlin_domain::refine::date_of(at);
            let a = Agreement {
                criteria: &args.criteria,
                scope: &args.scope,
                decisions: &args.decisions,
                by: &by,
                date: &date,
            };
            let r = refine::refine_issue(&r.host, &repo, number, &a).await;
            (r.summary(), r.pending.is_empty())
        }
        (Err(why), _) => (format!("issue #{number} sin refinar: {why}"), false),
        (_, Ok(None)) => (
            format!("issue #{number} sin refinar: la carpeta no tiene `origin`"),
            false,
        ),
        (_, Err(e)) => (format!("issue #{number} sin refinar: {e}"), false),
    };
    text.push('\n');
    text.push_str(&refined);
    let next = lock(flow)?.close_current(crate::batch::Outcome::Refined {
        summary: refined,
        complete,
    });
    if let Some(next) = next {
        text.push_str("\n\n");
        text.push_str(&next);
    }
    Ok(output(text, false))
}
