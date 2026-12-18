//! Las tarjetas de Melba (ADR-0018 §10): la sugerencia de revisar, el
//! veredicto en la sesión que hizo el cambio y la revisión entera en la
//! sesión de Melba, con los hallazgos agrupados por severidad.

use super::keys;
use super::render::{Card, usage, wrap};
use super::theme::{Role, Theme};
use super::transcript::{Checked, Found, ReviewCard, ReviewDone, ReviewReport};
use merlin_domain::Severity;
use merlin_domain::settings::Detail;
use merlin_protocol::{CriterionStatus, Verdict};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

/// Las líneas de la tarjeta, de `w` celdas.
pub fn lines(
    r: &ReviewCard,
    w: usize,
    card: Card,
    detail: Detail,
    th: &Theme,
) -> Vec<Line<'static>> {
    let inner = w.saturating_sub(2);
    let (head, role, body) = match r {
        ReviewCard::Suggested { risk, stale, .. } => {
            let mut body = wrap(
                &format!("Riesgo {}: {}.", risk.level.label(), risk.reason),
                inner,
                Style::new(),
            );
            if *stale {
                body.push(stale_line(th));
            } else {
                body.push(keys_line(
                    &[(keys::CTRL_R, "revisa con Melba", Role::You)],
                    card,
                    th,
                ));
            }
            (
                " ◇ Melba sugiere revisar este cambio ".to_owned(),
                Role::Paused,
                body,
            )
        }
        ReviewCard::Summary {
            done,
            review,
            stale,
            ..
        } => {
            let (head, role) = verdict_head(done);
            let mut body = figures(done, th);
            body.extend(cost(done, th));
            body.extend(done.criteria.iter().map(|c| {
                let (mark, text, role) = status(c.status);
                Line::from(vec![
                    Span::styled(format!("C{} ", c.n), th.muted()),
                    Span::styled(format!("{mark} {text}"), th.text(role)),
                ])
            }));
            if detail == Detail::Detailed {
                body.extend(counts(done, inner, th));
                if let Some(s) = review {
                    body.push(Line::styled(format!("sesión de Melba {s}"), th.muted()));
                }
            }
            if *stale {
                body.push(stale_line(th));
            }
            let mut k = vec![(keys::ENTER, "abre la revisión", Role::Merlin)];
            if done.findings + done.suggestions > 0 {
                k.push(("p", "pasa los hallazgos al agente", Role::You));
            }
            body.push(keys_line(&k, card, th));
            (head, role, body)
        }
        ReviewCard::Report(rep) => report(rep, inner, card, detail, th),
    };
    let mut head_st = th.fill(role);
    if card.selected {
        head_st = head_st.add_modifier(Modifier::REVERSED);
    }
    let mut out = vec![Line::from(Span::styled(head, head_st))];
    out.extend(body.into_iter().map(|mut l| {
        l.spans.insert(0, Span::styled("│ ", th.text(role)));
        l
    }));
    out
}

fn report(
    r: &ReviewReport,
    inner: usize,
    card: Card,
    detail: Detail,
    th: &Theme,
) -> (String, Role, Vec<Line<'static>>) {
    let mut body = Vec::new();
    let mut about = Vec::new();
    if let Some(risk) = &r.risk {
        about.push(format!("riesgo {} ({})", risk.level.label(), risk.reason));
    }
    if let Some((model, note)) = &r.model {
        about.push(format!("modelo {model}"));
        if let Some(n) = note.as_ref().filter(|_| detail == Detail::Detailed) {
            about.push(format!("no se usó lo pedido: {n}"));
        }
    }
    if r.auto {
        about.push("la lanzó merlin solo".into());
    }
    if r.omitted > 0 {
        about.push(format!(
            "{} omitidos (binarios, lockfiles, generados)",
            r.omitted
        ));
    }
    if !about.is_empty() {
        body.extend(wrap(&about.join(" · "), inner, th.muted()));
    }
    let (head, role) = match &r.done {
        None => {
            let n = r.findings.len();
            body.push(Line::styled(
                match n {
                    0 => "buscando cómo romper el cambio…".to_owned(),
                    1 => "1 hallazgo hasta ahora…".to_owned(),
                    _ => format!("{n} hallazgos hasta ahora…"),
                },
                th.text(Role::Merlin),
            ));
            (
                format!(
                    " ◆ Melba revisa {} {} ",
                    r.files,
                    if r.files == 1 { "archivo" } else { "archivos" }
                ),
                Role::Merlin,
            )
        }
        Some(done) => {
            body.extend(figures(done, th));
            body.extend(cost(done, th));
            if detail == Detail::Detailed {
                body.extend(counts(done, inner, th));
            }
            verdict_head(done)
        }
    };
    if !r.criteria.is_empty() {
        body.push(Line::default());
        body.push(Line::styled(
            format!("Criterios de aceptación ({})", r.criteria.len()),
            th.text(Role::Merlin).add_modifier(Modifier::BOLD),
        ));
        for c in &r.criteria {
            body.extend(criterion(c, inner, detail, th));
        }
    }
    // Por severidad, de la más grave; las sugerencias, aparte y al final.
    for sev in [
        Severity::Critical,
        Severity::High,
        Severity::Medium,
        Severity::Low,
    ] {
        let group: Vec<&Found> = r
            .findings
            .iter()
            .filter(|f| !f.outside && f.finding.severity() == sev)
            .collect();
        if group.is_empty() {
            continue;
        }
        body.push(Line::default());
        body.push(Line::styled(
            format!("{} ({})", severity_title(sev), group.len()),
            th.text(severity_role(sev)).add_modifier(Modifier::BOLD),
        ));
        for f in group {
            body.extend(finding(f, inner, detail, th));
        }
    }
    let outside: Vec<&Found> = r.findings.iter().filter(|f| f.outside).collect();
    if !outside.is_empty() {
        body.push(Line::default());
        body.push(Line::styled(
            format!("Sugerencias, fuera del cambio ({})", outside.len()),
            th.text(Role::Read).add_modifier(Modifier::BOLD),
        ));
        for f in outside {
            body.extend(finding(f, inner, detail, th));
        }
    }
    if r.done.is_some() {
        body.push(Line::default());
        let mut k = Vec::new();
        if !r.findings.is_empty() {
            k.push(("p", "pasa los hallazgos al agente", Role::You));
        }
        k.push((keys::CTRL_R, "vuelve a la sesión del cambio", Role::Merlin));
        body.push(keys_line(&k, card, th));
    }
    (head, role, body)
}

/// Marca, palabra y color de un estado de criterio.
fn status(s: CriterionStatus) -> (&'static str, &'static str, Role) {
    match s {
        CriterionStatus::Met => ("✓", "cumple", Role::Done),
        CriterionStatus::Unmet => ("✗", "no cumple", Role::Danger),
        _ => ("?", "sin aclarar", Role::Paused),
    }
}

/// Un criterio: estado; debajo, su texto y, si no se cumple (o en el modo
/// detallado), la evidencia y el porqué.
fn criterion(c: &Checked, inner: usize, detail: Detail, th: &Theme) -> Vec<Line<'static>> {
    let (mark, word, role) = status(c.status);
    let mut out = vec![Line::from(vec![
        Span::styled(format!("{mark} "), th.text(role)),
        Span::styled(format!("C{} {word}", c.n), th.strong()),
    ])];
    let w = inner.saturating_sub(4);
    let pad = |ls: Vec<Line<'static>>| {
        ls.into_iter().map(|mut l| {
            l.spans.insert(0, Span::raw("    "));
            l
        })
    };
    out.extend(pad(wrap(&c.text, w, Style::new())));
    if detail == Detail::Detailed || c.status != CriterionStatus::Met {
        let why = match &c.evidence {
            Some(e) => format!("{e} · {}", c.why),
            None => c.why.clone(),
        };
        out.extend(pad(wrap(&why, w, th.muted())));
    }
    out
}

/// Un hallazgo: dónde, qué lo dispara y qué falla.
fn finding(f: &Found, inner: usize, detail: Detail, th: &Theme) -> Vec<Line<'static>> {
    let x = &f.finding;
    let mut out = vec![Line::from(vec![
        Span::styled("• ", th.text(severity_role(x.severity()))),
        Span::styled(x.location().to_string(), th.strong()),
    ])];
    let w = inner.saturating_sub(4);
    let pad = |lines: Vec<Line<'static>>| {
        lines.into_iter().map(|mut l| {
            l.spans.insert(0, Span::raw("    "));
            l
        })
    };
    let (when, fails) = match detail {
        Detail::Simple => ("Si ", "falla: "),
        Detail::Detailed => ("disparador: ", "falla: "),
    };
    out.extend(pad(wrap(
        &format!("{when}{}", x.trigger()),
        w,
        Style::new(),
    )));
    out.extend(pad(wrap(
        &format!("{fails}{}", x.failure()),
        w,
        th.text(Role::Danger),
    )));
    if detail == Detail::Detailed
        && let Some(r) = x.repro()
    {
        out.extend(pad(wrap(&format!("repro: {r}"), w, th.muted())));
    }
    out
}

fn verdict_head(d: &ReviewDone) -> (String, Role) {
    let (text, role) = match d.verdict {
        Verdict::Rejected => ("✗ Melba rechaza el cambio", Role::Danger),
        Verdict::WithObservations => ("⚠ Melba: con observaciones", Role::Paused),
        Verdict::NoFindings => ("✓ Melba: sin hallazgos", Role::Done),
        Verdict::Superficial => (
            "◌ Melba: revisión superficial, no leyó lo cambiado",
            Role::Paused,
        ),
        _ => ("Melba terminó", Role::Merlin),
    };
    let tail = if d.incomplete { " (incompleta)" } else { "" };
    (format!(" {text}{tail} "), role)
}

/// Las cifras grandes: hallazgos, sugerencias y cuánto leyó.
fn figures(d: &ReviewDone, th: &Theme) -> Vec<Line<'static>> {
    let big = |n: u32, one: &str, many: &str, r: Role| {
        vec![
            Span::styled(n.to_string(), th.text(r).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!(" {}   ", if n == 1 { one } else { many }),
                th.muted(),
            ),
        ]
    };
    let mut spans = big(
        d.findings,
        "hallazgo",
        "hallazgos",
        if d.findings > 0 {
            Role::Danger
        } else {
            Role::Done
        },
    );
    if d.suggestions > 0 {
        spans.extend(big(d.suggestions, "sugerencia", "sugerencias", Role::Read));
    }
    spans.push(Span::styled(
        format!("leyó {} de {} archivos", d.files_read, d.files_changed),
        th.muted(),
    ));
    vec![Line::from(spans)]
}

/// Lo que costó: en US$ cuando el monitor lo calcule; mientras, en tokens.
fn cost(d: &ReviewDone, th: &Theme) -> Option<Line<'static>> {
    let text = match (d.cost_micro_usd, d.usage) {
        (Some(c), _) => format!(
            "costo {}",
            merlin_domain::format_usd(merlin_domain::MicroUsd(c))
        ),
        (None, Some(u)) => format!("costo {}", usage(&u)),
        (None, None) => return None,
    };
    Some(Line::styled(text, th.text(Role::Files)))
}

/// Lo que el harness no dejó pasar.
fn counts(d: &ReviewDone, inner: usize, th: &Theme) -> Vec<Line<'static>> {
    if d.rejected + d.discarded == 0 {
        return Vec::new();
    }
    wrap(
        &format!(
            "{} reportes rechazados (archivo o línea que no existen) · {} descartados (fuera del cambio o pasado el tope)",
            d.rejected, d.discarded
        ),
        inner,
        th.muted(),
    )
}

fn stale_line(th: &Theme) -> Line<'static> {
    Line::styled(
        "⚠ desactualizada: el cambio siguió después de esta revisión",
        th.text(Role::Paused),
    )
}

/// Las teclas de la tarjeta; sin el cursor encima, cómo llegar a ella.
fn keys_line(k: &[(&str, &str, Role)], card: Card, th: &Theme) -> Line<'static> {
    let mut spans = Vec::new();
    let only_global = k.iter().all(|(key, ..)| key.starts_with(keys::CTRL_R));
    if !card.selected && !only_global {
        spans.push(Span::styled(format!("{} elige · ", keys::TAB), th.muted()));
    }
    for (i, (key, what, role)) in k.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(" · ", th.muted()));
        }
        spans.push(Span::styled(
            (*key).to_owned(),
            th.text(*role).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(format!(" {what}"), th.muted()));
    }
    Line::from(spans)
}

fn severity_title(s: Severity) -> &'static str {
    match s {
        Severity::Critical => "Críticos",
        Severity::High => "Altos",
        Severity::Medium => "Medios",
        Severity::Low => "Bajos",
    }
}

fn severity_role(s: Severity) -> Role {
    match s {
        Severity::Critical | Severity::High => Role::Danger,
        Severity::Medium => Role::Paused,
        Severity::Low => Role::Read,
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::super::app::tests::{screen, text_of};
    use super::super::app::{Action, App};
    use super::super::transcript::tests::{frames, text, turn};
    use merlin_domain::melba::{Risk, RiskAssessment};
    use merlin_domain::settings::Detail;
    use merlin_domain::{Finding, Location, SessionId, Severity, Usage};
    use merlin_protocol::wire::{ClientMsg, ServerMsg};
    use merlin_protocol::{
        CriterionResult, CriterionStatus, Event, FindingFlag, SessionRole, Verdict,
    };
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    const ORIGIN: u128 = 1;
    const MELBA: u128 = 2;

    fn sid(n: u128) -> SessionId {
        SessionId::from_u128(n)
    }

    fn started(melba: bool) -> Event {
        Event::SessionStarted {
            protocol: 1,
            workspace: "/repos/pagos".into(),
            provider: "falso".into(),
            model: "falso-1".into(),
            project: None,
            task: None,
            work_window: None,
            window_clamped_from: None,
            role: melba.then_some(SessionRole::Melba),
            parent: melba.then(|| sid(ORIGIN).to_string()),
        }
    }

    fn found(id: u32, path: &str, line: u32, sev: Severity, outside: bool) -> Event {
        Event::MelbaFinding {
            id,
            finding: Finding::new(
                Location::new(path, line).expect("loc"),
                sev,
                &format!("disparador {id}"),
                &format!("falla {id}"),
                Some("cargo test"),
            )
            .expect("finding"),
            flags: if outside {
                vec![FindingFlag::OutsideDiff]
            } else {
                Vec::new()
            },
        }
    }

    fn finished(verdict: Verdict, findings: u32, suggestions: u32, review: bool) -> Event {
        Event::ReviewFinished {
            verdict,
            findings,
            suggestions,
            files_read: 2,
            files_changed: 3,
            rejected: 1,
            discarded: 0,
            incomplete: false,
            cost_micro_usd: None,
            review_session: review.then(|| sid(MELBA).to_string()),
            diff_hash: Some("h1".into()),
            usage: Some(Usage {
                input: 12_000,
                output: 300,
                cache_read: 0,
                cache_write: 0,
            }),
            criteria: Vec::new(),
        }
    }

    fn app(session: u128, events: Vec<Event>, detail: Detail) -> App {
        let mut app = App::new(sid(session));
        app.detail = detail;
        for mut f in frames(events) {
            f.session = sid(session);
            app.on_server(ServerMsg::Event(f));
        }
        app
    }

    fn review_events(n: u32) -> Vec<Event> {
        let mut evs = vec![
            started(true),
            Event::ReviewStarted {
                base: "abc".into(),
                head: Some("def".into()),
                diff_hash: "h1".into(),
                files: vec!["src/a.rs".into(), "src/b.rs".into(), "src/c.rs".into()],
                omitted: Vec::new(),
                risk: Some(Box::new(RiskAssessment {
                    level: Risk::High,
                    reason: "toca `src/auth/a.rs`".into(),
                })),
                model: None,
                auto: false,
            },
        ];
        let sevs = [Severity::Low, Severity::High, Severity::Medium];
        for i in 1..=n {
            let sev = sevs[(i as usize) % 3];
            evs.push(found(i, "src/a.rs", i * 3, sev, false));
        }
        evs
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    fn la_revision_agrupa_por_severidad_y_las_sugerencias_van_aparte() {
        for detail in [Detail::Simple, Detail::Detailed] {
            let mut evs = review_events(0);
            evs.extend([
                found(1, "src/a.rs", 3, Severity::Low, false),
                found(2, "src/b.rs", 9, Severity::High, false),
                found(3, "src/z.rs", 1, Severity::Critical, true),
                // Fusionado: reemplaza al 1 con su nueva severidad.
                found(1, "src/a.rs", 4, Severity::Medium, false),
                finished(Verdict::Rejected, 2, 1, false),
            ]);
            let mut app = app(MELBA, evs, detail);
            let s = text_of(&screen(&mut app, 100, 50));
            assert!(s.contains("✗ Melba rechaza el cambio"), "{s}");
            assert!(s.contains("Melba · revisión"), "{s}");
            let pos = |t: &str| s.find(t).unwrap_or_else(|| panic!("{t} en\n{s}"));
            assert!(pos("Altos (1)") < pos("Medios (1)"));
            assert!(pos("Medios (1)") < pos("Sugerencias, fuera del cambio (1)"));
            assert!(pos("src/b.rs:9") < pos("src/a.rs:4"));
            assert!(pos("Sugerencias, fuera") < pos("src/z.rs:1"));
            assert!(!s.contains("src/a.rs:3"), "el fusionado reemplaza: {s}");
            assert!(!s.contains("Bajos"), "{s}");
            assert!(s.contains("costo 12,0k entrada"), "{s}");
            assert!(s.contains("p pasa los hallazgos"), "{s}");
            assert_eq!(
                detail == Detail::Detailed,
                s.contains("repro: cargo test"),
                "{s}"
            );
        }
    }

    fn checked(n: u32, status: CriterionStatus, evidence: Option<u32>, why: &str) -> Event {
        Event::CriterionChecked {
            n,
            text: format!("texto del criterio {n}"),
            status,
            evidence: evidence.map(|l| Location::new("src/a.rs", l).expect("loc")),
            why: why.into(),
        }
    }

    #[test]
    fn una_linea_por_criterio_con_evidencia_si_no_se_cumple() {
        for detail in [Detail::Simple, Detail::Detailed] {
            let mut evs = review_events(0);
            evs.extend([
                checked(2, CriterionStatus::Unmet, None, "falta el caso 413"),
                checked(1, CriterionStatus::Unclear, None, "no lo vi"),
                // Repetir reemplaza.
                checked(1, CriterionStatus::Met, Some(30), "mapea el 413"),
                finished(Verdict::Rejected, 0, 0, false),
            ]);
            let mut app = app(MELBA, evs, detail);
            let s = text_of(&screen(&mut app, 100, 50));
            let pos = |t: &str| s.find(t).unwrap_or_else(|| panic!("{t} en\n{s}"));
            assert!(s.contains("Criterios de aceptación (2)"), "{s}");
            assert!(pos("✓ C1 cumple") < pos("✗ C2 no cumple"));
            assert!(pos("texto del criterio 2") < pos("falta el caso 413"));
            assert!(!s.contains("no lo vi"), "repetir reemplaza: {s}");
            assert_eq!(
                detail == Detail::Detailed,
                s.contains("src/a.rs:30 · mapea el 413"),
                "{s}"
            );
        }
    }

    #[test]
    fn en_el_origen_el_estado_de_cada_criterio() {
        let mut fin = finished(Verdict::WithObservations, 0, 0, true);
        if let Event::ReviewFinished { criteria, .. } = &mut fin {
            *criteria = vec![
                CriterionResult {
                    n: 1,
                    status: CriterionStatus::Met,
                },
                CriterionResult {
                    n: 2,
                    status: CriterionStatus::Unclear,
                },
            ];
        }
        let mut app = origin(vec![fin]);
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(s.contains("C1 ✓ cumple"), "{s}");
        assert!(s.contains("C2 ? sin aclarar"), "{s}");
    }

    #[test]
    fn mientras_revisa_cuenta_lo_que_va_encontrando() {
        let mut app = app(MELBA, review_events(2), Detail::Simple);
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(s.contains("◆ Melba revisa 3 archivos"), "{s}");
        assert!(s.contains("riesgo alto (toca `src/auth/a.rs`)"), "{s}");
        assert!(s.contains("2 hallazgos hasta ahora"), "{s}");
    }

    fn origin(extra: Vec<Event>) -> App {
        let mut evs = vec![started(false)];
        evs.extend(turn("arregla el cobro", vec![text("listo")]));
        evs.extend(extra);
        app(ORIGIN, evs, Detail::Simple)
    }

    #[test]
    fn en_la_sesion_de_origen_el_veredicto_y_si_quedo_desactualizado() {
        let mut app = origin(vec![finished(Verdict::Rejected, 2, 1, true)]);
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(s.contains("✗ Melba rechaza el cambio"), "{s}");
        assert!(s.contains("2 hallazgos"), "{s}");
        assert!(s.contains("1 sugerencia "), "{s}");
        assert!(s.contains("leyó 2 de 3 archivos"), "{s}");
        assert!(s.contains("costo 12,0k entrada"), "{s}");
        assert!(!s.contains("desactualizada"), "{s}");

        let mut app = origin(vec![
            Event::ChangeMeasured {
                diff_hash: Some("h1".into()),
            },
            finished(Verdict::Rejected, 2, 1, true),
            Event::ChangeMeasured {
                diff_hash: Some("h2".into()),
            },
        ]);
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(s.contains("desactualizada"), "{s}");

        // Volver al mismo cambio la deja vigente otra vez.
        let mut app = origin(vec![
            finished(Verdict::Rejected, 2, 1, true),
            Event::ChangeMeasured { diff_hash: None },
            Event::ChangeMeasured {
                diff_hash: Some("h1".into()),
            },
        ]);
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(!s.contains("desactualizada"), "{s}");
    }

    #[test]
    fn ctrl_r_pide_la_revision_y_la_abre_en_su_sesion() {
        let mut app = origin(Vec::new());
        assert_eq!(
            app.on_key(ctrl('r')),
            Some(Action::Send(ClientMsg::StartReview {
                workspace: "/repos/pagos".into(),
                parent: Some(sid(ORIGIN)),
                base: None,
                focus: None,
            }))
        );
        app.on_server(ServerMsg::ReviewCreated {
            session: Some(sid(MELBA)),
            note: None,
        });
        assert_eq!(app.take_switch(), Some(sid(MELBA)));
        // Recién creada: tiene agente aunque la lista no la traiga todavía.
        app.switch_to(sid(MELBA));
        assert!(app.transcript.agent_live);

        // Sin nada que revisar, la nota y ningún cambio de sesión.
        let mut app = origin(Vec::new());
        app.on_key(ctrl('r'));
        app.on_server(ServerMsg::ReviewCreated {
            session: None,
            note: Some("no hay cambios que revisar".into()),
        });
        assert_eq!(app.take_switch(), None);
        let s = text_of(&screen(&mut app, 100, 20));
        assert!(s.contains("no hay cambios que revisar"), "{s}");
    }

    #[test]
    fn desde_la_tarjeta_se_abre_la_revision_y_se_pasan_los_hallazgos() {
        let mut app = origin(vec![finished(Verdict::Rejected, 2, 0, true)]);
        app.on_key(key(KeyCode::Tab));
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Some(Action::Switch(sid(MELBA)))
        );
        // El cursor sigue en la tarjeta: `p` pasa los hallazgos.
        assert_eq!(
            app.on_key(key(KeyCode::Char('p'))),
            Some(Action::Send(ClientMsg::PassFindings { review: sid(MELBA) }))
        );
        let s = text_of(&screen(&mut app, 100, 20));
        assert!(s.contains("hallazgos enviados al agente"), "{s}");
        // Sin cursor en una revisión, `p` escribe.
        assert_eq!(app.on_key(key(KeyCode::Char('p'))), None);
        let s = text_of(&screen(&mut app, 100, 20));
        assert!(s.contains("│p "), "{s}");
    }

    #[test]
    fn una_revision_desactualizada_pide_confirmar_antes_de_pasarla() {
        let mut app = origin(vec![
            finished(Verdict::Rejected, 2, 0, true),
            Event::ChangeMeasured {
                diff_hash: Some("h2".into()),
            },
        ]);
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.on_key(key(KeyCode::Char('p'))), None);
        let s = text_of(&screen(&mut app, 120, 20));
        assert!(s.contains("p otra vez"), "{s}");
        assert_eq!(
            app.on_key(key(KeyCode::Char('p'))),
            Some(Action::Send(ClientMsg::PassFindings { review: sid(MELBA) }))
        );
    }

    #[test]
    fn sin_hallazgos_no_hay_nada_que_pasar() {
        let mut app = origin(vec![finished(Verdict::NoFindings, 0, 0, true)]);
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.on_key(key(KeyCode::Char('p'))), None);
        let s = text_of(&screen(&mut app, 100, 20));
        assert!(s.contains("✓ Melba: sin hallazgos"), "{s}");
        assert!(s.contains("no tiene hallazgos para pasar"), "{s}");
    }

    #[test]
    fn la_sugerencia_es_una_tarjeta_que_lanza_la_revision() {
        let mut app = origin(vec![Event::ReviewSuggested {
            risk: Box::new(RiskAssessment {
                level: Risk::Medium,
                reason: "más de 150 líneas cambiadas".into(),
            }),
            diff_hash: "h1".into(),
        }]);
        let s = text_of(&screen(&mut app, 100, 20));
        assert!(s.contains("◇ Melba sugiere revisar este cambio"), "{s}");
        assert!(
            s.contains("Riesgo medio: más de 150 líneas cambiadas."),
            "{s}"
        );
        app.on_key(key(KeyCode::Tab));
        assert!(matches!(
            app.on_key(key(KeyCode::Enter)),
            Some(Action::Send(ClientMsg::StartReview { parent: Some(p), .. })) if p == sid(ORIGIN)
        ));
    }

    #[test]
    fn en_la_sesion_de_melba_ctrl_r_y_enter_vuelven_al_cambio() {
        let mut evs = review_events(1);
        evs.push(finished(Verdict::WithObservations, 1, 0, false));
        let mut app = app(MELBA, evs, Detail::Simple);
        assert_eq!(app.on_key(ctrl('r')), Some(Action::Switch(sid(ORIGIN))));
        app.on_key(key(KeyCode::Tab));
        assert_eq!(
            app.on_key(key(KeyCode::Char('p'))),
            Some(Action::Send(ClientMsg::PassFindings { review: sid(MELBA) }))
        );
        app.on_key(key(KeyCode::Tab));
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Some(Action::Switch(sid(ORIGIN)))
        );
    }

    fn cuadro_con_20_hallazgos(detail: Detail) -> f64 {
        let mut evs = review_events(20);
        evs.push(finished(Verdict::Rejected, 20, 0, false));
        let mut app = app(MELBA, evs, detail);
        let mut term =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 60)).expect("terminal");
        let t = std::time::Instant::now();
        term.draw(|f| app.draw(f)).expect("draw");
        t.elapsed().as_secs_f64() * 1000.0
    }

    /// `cargo test --release -p merlin bench_ -- --ignored --nocapture`
    #[test]
    #[ignore = "medición, no prueba"]
    #[allow(clippy::print_stderr)]
    fn bench_cuadro_con_revision_de_20_hallazgos() {
        for detail in [Detail::Simple, Detail::Detailed] {
            let ms = cuadro_con_20_hallazgos(detail);
            eprintln!("revisión con 20 hallazgos ({detail:?}): {ms:.2} ms (presupuesto 16 ms)");
            assert!(ms < 16.0);
        }
    }
}
