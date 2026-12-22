//! Tabla `tasks` (ADR-0009).

use crate::error::{db, from_sql, to_sql};
use merlin_domain::{Task, TaskChange, TaskState};
use merlin_ports::PortError;
use rusqlite::{Connection, OptionalExtension, Row, params};

const COLUMNS: &str =
    "id, project, issue, title, url, branch, workspace, state, pr_number, pr_url, updated_ts";

/// Una fila cruda: los enteros y el estado se validan fuera de rusqlite.
type Raw = (Task, i64, String, Option<i64>, Option<String>, i64);

fn raw(r: &Row<'_>) -> rusqlite::Result<Raw> {
    let task = Task {
        id: r.get(0)?,
        project: r.get(1)?,
        issue: 0,
        title: r.get(3)?,
        url: r.get(4)?,
        branch: r.get(5)?,
        workspace: r.get(6)?,
        state: TaskState::Open,
        pr: None,
        updated: 0,
    };
    Ok((task, r.get(2)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?))
}

fn task((mut t, issue, state, pr, pr_url, updated): Raw) -> Result<Task, PortError> {
    t.issue = from_sql(issue, "issue")?;
    t.state = TaskState::parse(&state)
        .ok_or_else(|| PortError::Other(format!("estado de tarea desconocido: {state}")))?;
    t.pr = match (pr, pr_url) {
        (Some(n), Some(url)) => Some((from_sql(n, "PR")?, url)),
        _ => None,
    };
    t.updated = from_sql(updated, "updated_ts")?;
    Ok(t)
}

pub(crate) fn open(conn: &Connection, t: &Task) -> Result<Task, PortError> {
    let issue = to_sql(t.issue, "issue")?;
    let updated = to_sql(t.updated, "updated_ts")?;
    conn.prepare_cached(
        "INSERT INTO tasks (id, project, issue, title, url, branch, workspace, state, updated_ts)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'open', ?8)
         ON CONFLICT (id) DO UPDATE SET
            project = excluded.project, title = excluded.title, url = excluded.url,
            branch = excluded.branch, workspace = excluded.workspace,
            updated_ts = excluded.updated_ts,
            state = CASE state WHEN 'in_review' THEN state ELSE 'open' END",
    )
    .and_then(|mut st| {
        st.execute(params![
            t.id,
            t.project,
            issue,
            t.title,
            t.url,
            t.branch,
            t.workspace,
            updated,
        ])
    })
    .map_err(db)?;
    let sql = format!("SELECT {COLUMNS} FROM tasks WHERE id = ?1");
    conn.prepare_cached(&sql)
        .and_then(|mut st| st.query_row([&t.id], raw).optional())
        .map_err(db)?
        .ok_or_else(|| PortError::Other("la tarea no quedó guardada".into()))
        .and_then(task)
}

pub(crate) fn change(
    conn: &Connection,
    id: &str,
    c: &TaskChange,
    now: u64,
) -> Result<bool, PortError> {
    let now = to_sql(now, "updated_ts")?;
    let n = match c {
        TaskChange::State(s) => conn
            .prepare_cached("UPDATE tasks SET state = ?2, updated_ts = ?3 WHERE id = ?1")
            .and_then(|mut st| st.execute(params![id, s.as_str(), now])),
        TaskChange::PullRequest { number, url } => {
            let number = to_sql(*number, "PR")?;
            conn.prepare_cached(
                "UPDATE tasks SET state = 'in_review', pr_number = ?2, pr_url = ?3,
                    updated_ts = ?4 WHERE id = ?1",
            )
            .and_then(|mut st| st.execute(params![id, number, url, now]))
        }
    };
    n.map(|n| n > 0).map_err(db)
}

pub(crate) fn all(conn: &Connection) -> Result<Vec<Task>, PortError> {
    let sql = format!("SELECT {COLUMNS} FROM tasks ORDER BY updated_ts DESC, id");
    let rows: Vec<Raw> = conn
        .prepare_cached(&sql)
        .and_then(|mut st| st.query_map([], raw)?.collect())
        .map_err(db)?;
    rows.into_iter().map(task).collect()
}
