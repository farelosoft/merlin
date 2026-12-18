//! Formas de la API REST que usa el adaptador (solo los campos que lee) y su
//! paso a los tipos de los puertos.

use merlin_ports::{CheckConclusion, CheckRun, CheckStatus, Issue, PullRequest};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
pub struct User {
    pub login: String,
}

#[derive(Debug, Serialize)]
pub struct PullBody<'a> {
    pub body: &'a str,
}

#[derive(Debug, Serialize)]
pub struct NewPull<'a> {
    pub title: &'a str,
    pub head: &'a str,
    pub base: &'a str,
    pub body: &'a str,
    pub draft: bool,
}

#[derive(Debug, Deserialize)]
pub struct Pull {
    pub number: u64,
    pub html_url: String,
    pub state: String,
    pub head: PullHead,
    /// `null` si el PR no tiene cuerpo.
    #[serde(default)]
    pub body: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PullHead {
    #[serde(rename = "ref")]
    pub branch: String,
    pub sha: String,
}

impl From<Pull> for PullRequest {
    fn from(p: Pull) -> Self {
        PullRequest {
            number: p.number,
            url: p.html_url,
            head: p.head.branch,
            head_sha: p.head.sha,
            open: p.state == "open",
            body: p.body.unwrap_or_default(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CheckRuns {
    pub total_count: usize,
    pub check_runs: Vec<Check>,
}

#[derive(Debug, Deserialize)]
pub struct Check {
    pub id: u64,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
}

pub fn check_run(c: Check) -> CheckRun {
    let status = match c.status.as_str() {
        "completed" => CheckStatus::Completed,
        "in_progress" => CheckStatus::InProgress,
        // queued, waiting, requested, pending
        _ => CheckStatus::Queued,
    };
    let conclusion = c.conclusion.as_deref().map(|s| match s {
        "success" => CheckConclusion::Success,
        "failure" | "action_required" | "startup_failure" => CheckConclusion::Failure,
        "cancelled" => CheckConclusion::Cancelled,
        "skipped" => CheckConclusion::Skipped,
        "timed_out" => CheckConclusion::TimedOut,
        // neutral, stale y lo que GitHub agregue
        _ => CheckConclusion::Neutral,
    });
    CheckRun {
        id: c.id,
        name: c.name,
        status: if conclusion.is_some() {
            CheckStatus::Completed
        } else {
            status
        },
        conclusion,
    }
}

#[derive(Debug, Deserialize)]
pub struct IssueBody {
    pub number: u64,
    pub title: String,
    pub body: Option<String>,
    pub state: String,
    pub html_url: String,
    #[serde(default)]
    pub labels: Vec<Label>,
    /// Presente si el número es de un PR.
    pub pull_request: Option<serde_json::Value>,
    /// `…/issues/N` del issue padre, si es un sub-issue.
    #[serde(default)]
    pub parent_issue_url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Label {
    pub name: String,
}

impl From<IssueBody> for Issue {
    fn from(i: IssueBody) -> Self {
        Issue {
            number: i.number,
            title: i.title,
            body: i.body.unwrap_or_default(),
            labels: i.labels.into_iter().map(|l| l.name).collect(),
            open: i.state == "open",
            url: i.html_url,
            parent: i
                .parent_issue_url
                .as_deref()
                .and_then(|u| u.rsplit('/').next())
                .and_then(|n| n.parse().ok()),
        }
    }
}

/// Cuerpo de un error de la API.
#[derive(Debug, Deserialize)]
pub struct ApiError {
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub errors: Vec<ApiErrorItem>,
}

#[derive(Debug, Deserialize)]
pub struct ApiErrorItem {
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub field: Option<String>,
}

impl ApiError {
    /// El mensaje general más el detalle de cada error.
    pub fn text(&self) -> String {
        let details: Vec<String> = self
            .errors
            .iter()
            .filter_map(|e| {
                e.message.clone().or_else(|| match (&e.field, &e.code) {
                    (Some(f), Some(c)) => Some(format!("{f}: {c}")),
                    _ => None,
                })
            })
            .collect();
        if details.is_empty() {
            self.message.clone()
        } else {
            format!("{}: {}", self.message, details.join("; "))
        }
    }
}

/// Respuesta de GraphQL.
#[derive(Debug, Deserialize)]
pub struct GraphQl<T> {
    pub data: Option<T>,
    #[serde(default)]
    pub errors: Vec<GraphQlError>,
}

#[derive(Debug, Deserialize)]
pub struct GraphQlError {
    pub message: String,
    #[serde(rename = "type")]
    pub kind: Option<String>,
}

/// Los tableros donde está el issue, con su campo «Status».
pub const ITEMS_QUERY: &str = "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){issue(number:$number){projectItems(first:20){nodes{id project{id field(name:\"Status\"){... on ProjectV2SingleSelectField{id options{id name}}}}}}}}}";

/// Cambia el estado de un item de un tablero.
pub const SET_STATUS: &str = "mutation($project:ID!,$item:ID!,$field:ID!,$option:String!){updateProjectV2ItemFieldValue(input:{projectId:$project,itemId:$item,fieldId:$field,value:{singleSelectOptionId:$option}}){projectV2Item{id}}}";

#[derive(Debug, Deserialize)]
pub struct ItemsData {
    pub repository: Option<ItemsRepo>,
}

#[derive(Debug, Deserialize)]
pub struct ItemsRepo {
    pub issue: Option<ItemsIssue>,
}

#[derive(Debug, Deserialize)]
pub struct ItemsIssue {
    #[serde(rename = "projectItems")]
    pub project_items: Nodes<ProjectItem>,
}

#[derive(Debug, Deserialize)]
pub struct Nodes<T> {
    #[serde(default = "Vec::new")]
    pub nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
pub struct ProjectItem {
    pub id: String,
    pub project: ItemProject,
}

#[derive(Debug, Deserialize)]
pub struct ItemProject {
    pub id: String,
    /// `None` si el tablero no tiene un campo «Status» de opciones.
    pub field: Option<StatusField>,
}

#[derive(Debug, Deserialize)]
pub struct StatusField {
    pub id: String,
    pub options: Vec<StatusOption>,
}

#[derive(Debug, Deserialize)]
pub struct StatusOption {
    pub id: String,
    pub name: String,
}
