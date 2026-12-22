//! Suites de contrato por puerto. Un adaptador está listo cuando las pasa.
//!
//! Son `async` para que cada adaptador elija su runtime (tokio, pollster…).
//! Fallan con `Err(descripción)` en vez de `panic`, para dar un mensaje claro.

use crate::*;
use merlin_domain::SessionId;

fn check(cond: bool, what: &str) -> Result<(), String> {
    if cond { Ok(()) } else { Err(what.to_owned()) }
}

fn port(e: PortError) -> String {
    format!("error del puerto: {e}")
}

/// Contrato de [`EventStore`]. Recibe un store **vacío**.
pub async fn event_store<S: EventStore>(store: &S) -> Result<(), String> {
    let a = SessionId::from_u128(1);
    let b = SessionId::from_u128(2);
    let ts = UnixMillis(1_000);

    check(
        store.sessions().await.map_err(port)?.is_empty(),
        "un store nuevo no tiene sesiones",
    )?;
    check(
        store.last_offset(a).await.map_err(port)? == Offset(0),
        "sesión sin eventos → last_offset 0",
    )?;
    check(
        store.read(a, Offset(1), 10).await.map_err(port)?.is_empty(),
        "leer una sesión desconocida devuelve vacío",
    )?;

    let last = store
        .append(a, ts, &[("A", b"1"), ("B", b"2"), ("C", b"3")])
        .await
        .map_err(port)?;
    check(
        last == Offset(3),
        "los offsets empiezan en 1 y no tienen huecos",
    )?;
    let last = store.append(a, ts, &[("D", b"4")]).await.map_err(port)?;
    check(last == Offset(4), "append continúa desde el último offset")?;
    let last = store.append(a, ts, &[]).await.map_err(port)?;
    check(
        last == Offset(4),
        "append vacío devuelve el último offset sin escribir",
    )?;

    let all = store.read(a, Offset(1), 100).await.map_err(port)?;
    let kinds: Vec<&str> = all.iter().map(|e| e.kind.as_str()).collect();
    check(
        kinds == ["A", "B", "C", "D"],
        "read devuelve en orden de offset",
    )?;
    check(all[1].payload == b"2", "el payload se guarda intacto")?;
    check(all.iter().all(|e| e.ts == ts), "se guarda el timestamp")?;

    let tail = store.read(a, Offset(3), 100).await.map_err(port)?;
    check(
        tail.iter().map(|e| e.offset.0).collect::<Vec<_>>() == [3, 4],
        "read desde un offset incluye ese offset (replay desde last_offset + 1)",
    )?;
    let page = store.read(a, Offset(1), 2).await.map_err(port)?;
    check(page.len() == 2, "read respeta limit")?;
    check(
        store.read(a, Offset(5), 10).await.map_err(port)?.is_empty(),
        "read más allá del final devuelve vacío",
    )?;

    store.append(b, ts, &[("X", b"")]).await.map_err(port)?;
    check(
        store.last_offset(b).await.map_err(port)? == Offset(1),
        "cada sesión tiene sus propios offsets",
    )?;
    check(
        store.sessions().await.map_err(port)? == [b, a],
        "sessions ordena de la más reciente a la más antigua",
    )?;
    store.append(a, ts, &[("E", b"")]).await.map_err(port)?;
    check(
        store.sessions().await.map_err(port)? == [a, b],
        "escribir en una sesión la vuelve la más reciente",
    )?;
    Ok(())
}

/// Contrato de [`ArtifactStore`].
pub async fn artifact_store<S: ArtifactStore>(store: &S) -> Result<(), String> {
    let a = store
        .put("shell.stdout", b"0123456789".to_vec())
        .await
        .map_err(port)?;
    let b = store.put("shell.stdout", Vec::new()).await.map_err(port)?;
    check(a != b, "cada put devuelve un handle distinto")?;

    let all = store.get(&a, 0, 100).await.map_err(port)?;
    check(
        all.bytes == b"0123456789",
        "get devuelve el contenido intacto",
    )?;
    check(all.total_bytes == 10, "get informa el tamaño total")?;
    let mid = store.get(&a, 3, 4).await.map_err(port)?;
    check(mid.bytes == b"3456", "get respeta offset y len")?;
    let past = store.get(&a, 50, 4).await.map_err(port)?;
    check(
        past.bytes.is_empty() && past.total_bytes == 10,
        "más allá del final devuelve vacío con el total",
    )?;
    check(
        store.get(&a, 0, 0).await.map_err(port)?.bytes.is_empty(),
        "len 0 devuelve vacío",
    )?;
    let empty = store.get(&b, 0, 10).await.map_err(port)?;
    check(
        empty.bytes.is_empty() && empty.total_bytes == 0,
        "un artifact vacío es válido",
    )?;
    check(
        matches!(
            store.get(&ArtifactId("no-existe".into()), 0, 1).await,
            Err(PortError::NotFound(_))
        ),
        "un handle desconocido da NotFound",
    )?;
    Ok(())
}

/// Contrato de [`Sandbox::resolve`]: nada fuera del workspace.
///
/// El llamador prepara un workspace con un archivo `inside.txt` y un symlink
/// `escape` que apunta fuera del workspace (p. ej. a `/etc`).
pub fn sandbox_resolve<S: Sandbox>(sb: &S) -> Result<(), String> {
    for access in [Access::Read, Access::Write] {
        check(
            sb.resolve("inside.txt", access).is_ok(),
            "una ruta dentro del workspace se resuelve",
        )?;
        for bad in [
            "../outside",
            "/etc/passwd",
            "a/../../outside",
            "escape/passwd",
        ] {
            check(
                matches!(sb.resolve(bad, access), Err(PortError::Denied(_))),
                &format!("`{bad}` ({access:?}) debe dar Denied"),
            )?;
        }
    }
    Ok(())
}

/// Contrato de [`crate::TaskStore`]. Recibe uno **vacío**.
pub async fn task_store<S: crate::TaskStore>(store: &S) -> Result<(), String> {
    use merlin_domain::{Task, TaskChange, TaskState, task_id};
    let new = |issue: u64, updated: u64| Task {
        id: task_id("o/r", issue),
        project: Some("r".into()),
        issue,
        title: format!("HU {issue}"),
        url: "https://x".into(),
        branch: format!("feat/{issue}"),
        workspace: "/r".into(),
        state: TaskState::Open,
        pr: None,
        updated,
    };
    check(
        store.tasks().await.map_err(port)?.is_empty(),
        "empieza vacío",
    )?;
    let a = store.open_task(&new(1, 10)).await.map_err(port)?;
    check(a == new(1, 10), "una tarea nueva se guarda tal cual")?;
    store.open_task(&new(2, 20)).await.map_err(port)?;

    let pr = TaskChange::PullRequest {
        number: 7,
        url: "https://pr".into(),
    };
    check(
        store.change_task("o/r#1", &pr, 30).await.map_err(port)?,
        "cambiar una que existe devuelve true",
    )?;
    let again = Task {
        title: "HU 1, otro título".into(),
        ..new(1, 40)
    };
    let a = store.open_task(&again).await.map_err(port)?;
    check(
        a.state == TaskState::InReview && a.pr == Some((7, "https://pr".into())),
        "reabrirla conserva el PR y la revisión",
    )?;
    check(a.title == again.title, "y toma el título nuevo")?;

    let done = TaskChange::State(TaskState::Done);
    store.change_task("o/r#1", &done, 50).await.map_err(port)?;
    let all = store.tasks().await.map_err(port)?;
    let order: Vec<u64> = all.iter().map(|t| t.issue).collect();
    check(order == [1, 2], "la que cambió último va primero")?;
    check(all[0].state == TaskState::Done, "el estado queda guardado")?;
    let a = store.open_task(&new(1, 60)).await.map_err(port)?;
    check(a.state == TaskState::Open, "una hecha se reabre")?;
    check(
        !store.change_task("o/r#9", &done, 70).await.map_err(port)?,
        "cambiar una que no existe devuelve false",
    )
}

/// Contrato de [`ProjectStore`]. Recibe un registro **vacío**.
pub async fn project_store<S: ProjectStore>(store: &S) -> Result<(), String> {
    check(
        store.projects().await.map_err(port)?.is_empty(),
        "un registro nuevo no tiene proyectos",
    )?;
    let (a, new) = store.add_project("/repos/pagos").await.map_err(port)?;
    check(new, "registrar un repo nuevo devuelve true")?;
    check(a.name == "pagos", "el nombre es la carpeta del repo")?;
    check(a.root == "/repos/pagos", "la raíz se guarda tal cual")?;

    let (again, new) = store.add_project("/repos/pagos").await.map_err(port)?;
    check(
        !new && again == a,
        "registrar dos veces el mismo repo no lo duplica",
    )?;

    let (b, _) = store.add_project("/otros/pagos").await.map_err(port)?;
    check(
        b.name == "pagos-2",
        "otro repo con el mismo nombre se numera",
    )?;
    let (c, _) = store.add_project("/repos/api").await.map_err(port)?;

    let all = store.projects().await.map_err(port)?;
    check(all == [c, a.clone(), b.clone()], "la lista va por nombre")?;

    check(
        store.remove_project("pagos").await.map_err(port)?,
        "quitar uno que existe devuelve true",
    )?;
    check(
        !store.remove_project("pagos").await.map_err(port)?,
        "quitarlo otra vez devuelve false",
    )?;
    let names: Vec<String> = store
        .projects()
        .await
        .map_err(port)?
        .into_iter()
        .map(|p| p.name)
        .collect();
    check(names == ["api", "pagos-2"], "solo se quitó ese")?;

    // Su nombre queda libre para el próximo.
    let (d, _) = store.add_project("/terceros/pagos").await.map_err(port)?;
    check(d.name == "pagos", "un nombre quitado se puede reusar")?;
    Ok(())
}

/// Contrato de [`ConfigStore`]. Recibe uno **vacío**.
pub async fn config_store<S: ConfigStore>(store: &S) -> Result<(), String> {
    check(
        store.config().await.map_err(port)?.is_empty(),
        "sin nada guardado, vacío",
    )?;
    store.set_config("b", "1").await.map_err(port)?;
    store.set_config("a", "2").await.map_err(port)?;
    store.set_config("b", "3").await.map_err(port)?;
    let all = store.config().await.map_err(port)?;
    check(
        all == [
            ("a".to_owned(), "2".to_owned()),
            ("b".to_owned(), "3".to_owned()),
        ],
        "por clave, y la última escritura manda",
    )
}

/// Contrato de [`ChangeSource`].
///
/// El llamador prepara un repo con una rama base `main`, una rama encima con
/// un cambio en `cambiado.txt` y un archivo sin rastrear `nuevo.txt`. No debe
/// existir ninguna ref `no-existe`.
pub async fn change_source<S: ChangeSource>(src: &S) -> Result<(), String> {
    let req = ChangeRequest::new(None, None);
    let snap = src.snapshot(&req).await.map_err(port)?;
    check(snap.head.is_some(), "con commits hay HEAD")?;
    check(
        matches!(&snap.base, ChangeBase::MergeBase { with, .. } if with == "main"),
        "la base es el merge-base con main",
    )?;
    check(
        snap.diff.contains("b/cambiado.txt"),
        "el diff incluye el archivo cambiado, con prefijo b/",
    )?;
    check(
        snap.untracked
            .iter()
            .any(|f| f.path == "nuevo.txt" && f.bytes.is_some()),
        "el archivo sin rastrear viene con su contenido",
    )?;
    check(
        snap.untracked
            .iter()
            .all(|f| !f.path.starts_with('/') && !f.path.split('/').any(|s| s == "..")),
        "rutas relativas al workspace",
    )?;
    check(
        src.snapshot(&req).await.map_err(port)? == snap,
        "dos fotos sin cambios entre medio son iguales",
    )?;
    for bad in [
        ChangeRequest::new(Some("no-existe".into()), None),
        ChangeRequest::new(None, Some("no-existe".into())),
    ] {
        check(
            matches!(src.snapshot(&bad).await, Err(PortError::NotFound(_))),
            &format!("una base inexistente da NotFound ({bad:?})"),
        )?;
    }
    Ok(())
}

/// Contrato de [`CodeHost`] (sin `push`, que es de git). `head` es una rama
/// **sin** PR abierto al empezar; el contrato abre uno.
pub async fn code_host<H: CodeHost>(host: &H, repo: &RepoRef, head: &str) -> Result<(), String> {
    check(
        host.find_pull_request(repo, head)
            .await
            .map_err(port)?
            .is_none(),
        "una rama sin PR → find_pull_request da None",
    )?;
    let new = NewPullRequest {
        head: head.to_owned(),
        base: "main".into(),
        title: "contrato".into(),
        body: "cuerpo".into(),
        draft: false,
    };
    let opened = host.open_pull_request(repo, &new).await.map_err(port)?;
    check(opened.open, "el PR recién abierto está abierto")?;
    check(opened.head == head, "el PR abierto apunta a la rama pedida")?;
    check(opened.number > 0, "el PR tiene número")?;
    check(!opened.url.is_empty(), "el PR tiene URL")?;
    let found = host.find_pull_request(repo, head).await.map_err(port)?;
    check(
        found.as_ref().map(|p| p.number) == Some(opened.number),
        "find_pull_request encuentra el PR recién abierto",
    )?;
    check(
        found
            .as_ref()
            .is_some_and(|p| p.body == opened.body && !p.body.is_empty()),
        "find_pull_request trae el cuerpo del PR",
    )?;
    match host.open_pull_request(repo, &new).await {
        Err(PortError::Invalid(_)) => Ok(()),
        other => Err(format!(
            "abrir otro PR para la misma rama → Invalid, no {other:?}"
        )),
    }
}

/// Contrato de [`CiProvider`] (sin `rerun`). En `sha` hay al menos un check
/// fallido con log; `missing` es un id de check que no existe.
pub async fn ci_provider<C: CiProvider>(
    ci: &C,
    repo: &RepoRef,
    sha: &str,
    missing: u64,
) -> Result<(), String> {
    let checks = ci.checks(repo, sha).await.map_err(port)?;
    let failed = checks
        .iter()
        .find(|c| c.is_failed())
        .ok_or("en el sha del contrato hay un check fallido")?;
    check(
        failed.status == CheckStatus::Completed,
        "un check con conclusión está completo",
    )?;
    let tail = ci.failed_log(repo, failed.id, 64).await.map_err(port)?;
    check(!tail.is_empty(), "el check fallido tiene log")?;
    check(tail.len() <= 64, "failed_log respeta max_bytes")?;
    let again = ci.checks(repo, sha).await.map_err(port)?;
    check(again == checks, "pedir dos veces los checks da lo mismo")?;
    match ci.failed_log(repo, missing, 64).await {
        Err(PortError::NotFound(_)) => Ok(()),
        other => Err(format!(
            "log de un check inexistente → NotFound, no {other:?}"
        )),
    }
}

/// Contrato de [`IssueTracker`]. `number` es un issue con título; `pr` es el
/// número de un PR y `missing` uno que no existe.
pub async fn issue_tracker<T: IssueTracker>(
    t: &T,
    repo: &RepoRef,
    number: u64,
    pr: u64,
    missing: u64,
) -> Result<(), String> {
    let issue = t.issue(repo, number).await.map_err(port)?;
    check(issue.number == number, "el issue trae su número")?;
    check(!issue.title.is_empty(), "el issue trae título")?;
    check(!issue.url.is_empty(), "el issue trae URL")?;
    match t.issue(repo, pr).await {
        Err(PortError::Invalid(_)) => {}
        other => return Err(format!("un PR no es un issue → Invalid, no {other:?}")),
    }
    match t.issue(repo, missing).await {
        Err(PortError::NotFound(_)) => Ok(()),
        other => Err(format!("issue inexistente → NotFound, no {other:?}")),
    }
}

/// Contrato del árbol de issues: `child` es un sub-issue de `parent`.
pub async fn issue_tracker_tree<T: IssueTracker>(
    t: &T,
    repo: &RepoRef,
    parent: u64,
    child: u64,
    missing: u64,
) -> Result<(), String> {
    let kids = t.sub_issues(repo, parent).await.map_err(port)?;
    check(
        kids.iter().any(|i| i.number == child),
        "sub_issues del padre trae al hijo",
    )?;
    check(
        kids.iter().all(|i| i.parent == Some(parent)),
        "cada sub-issue dice quién es su padre",
    )?;
    let c = t.issue(repo, child).await.map_err(port)?;
    check(c.parent == Some(parent), "el issue hijo trae su padre")?;
    match t.sub_issues(repo, missing).await {
        Err(PortError::NotFound(_)) => Ok(()),
        other => Err(format!(
            "sub-issues de un issue inexistente → NotFound, no {other:?}"
        )),
    }
}

/// Contrato de las escrituras de [`IssueTracker`] sobre el issue `number`,
/// que está en un tablero con el estado `status`. Reescribe el cuerpo con
/// el que ya tiene y suma una etiqueta que ya tiene: corre igual contra un
/// issue real sin cambiarlo.
pub async fn issue_tracker_writes<T: IssueTracker>(
    t: &T,
    repo: &RepoRef,
    number: u64,
    status: &str,
    missing: u64,
) -> Result<(), String> {
    let before = t.issue(repo, number).await.map_err(port)?;
    let label = before
        .labels
        .first()
        .cloned()
        .ok_or("el issue del contrato necesita una etiqueta")?;
    let update = IssueUpdate {
        body: Some(before.body.clone()),
        add_labels: vec![label.clone()],
    };
    t.update_issue(repo, number, &update).await.map_err(port)?;
    let after = t.issue(repo, number).await.map_err(port)?;
    check(
        after.body == before.body,
        "update_issue deja el cuerpo pedido",
    )?;
    check(
        after.labels.iter().filter(|l| **l == label).count() == 1,
        "sumar una etiqueta que ya está no la repite",
    )?;
    t.set_status(repo, number, status).await.map_err(port)?;
    match t.update_issue(repo, missing, &update).await {
        Err(PortError::NotFound(_)) => {}
        other => {
            return Err(format!(
                "editar un issue inexistente → NotFound, no {other:?}"
            ));
        }
    }
    match t.set_status(repo, missing, status).await {
        Err(PortError::NotFound(_)) => Ok(()),
        other => Err(format!(
            "mover un issue inexistente → NotFound, no {other:?}"
        )),
    }
}
