//! Las casillas de criterios del cuerpo del PR (ADR-0023 §5). Las escribe
//! el harness desde la revisión de Melba, no el modelo: un `[x]` tiene que
//! venir con evidencia en el cambio.

use merlin_domain::criteria::Criterion;
use merlin_protocol::{CriterionResult, CriterionStatus};

/// El título de la sección, si la plantilla no trae uno.
pub const HEADING: &str = "## Criterios de aceptación → tests";
/// Lo que lleva una casilla que nadie verificó.
pub const UNVERIFIED: &str = "(sin verificar)";

/// El cuerpo con la sección de criterios escrita por el harness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub body: String,
    /// No había revisión al día: las casillas quedaron sin marcar.
    pub unverified: bool,
}

/// El título de la sección de criterios en la plantilla del cuerpo, y el
/// título que le sigue (para insertar la sección antes de él si falta).
pub fn template_headings(template: &str) -> (String, Option<String>) {
    let heads: Vec<&str> = template
        .lines()
        .map(str::trim_end)
        .filter(|l| l.starts_with('#'))
        .collect();
    match heads.iter().position(|h| is_criteria_heading(h)) {
        Some(i) => (
            heads[i].to_owned(),
            heads.get(i + 1).map(|h| (*h).to_owned()),
        ),
        None => (HEADING.to_owned(), None),
    }
}

/// Reescribe la sección de criterios de `body`.
///
/// - Sin criterios en la sesión: el cuerpo queda igual.
/// - Con `review` (la revisión de la huella de ahora): un renglón por
///   criterio, en el orden de la lista; lo que hubiera se reemplaza.
/// - Sin revisión al día: toda casilla marcada de la sección pasa a `[ ]`
///   con «(sin verificar)».
///
/// Si la sección falta, se agrega antes de `next` (el título que le sigue
/// en la plantilla) o al final.
pub fn write(
    body: &str,
    criteria: &[Criterion],
    review: Option<&[CriterionResult]>,
    heading: &str,
    next: Option<&str>,
) -> Written {
    if criteria.is_empty() {
        return Written {
            body: body.to_owned(),
            unverified: false,
        };
    }
    let lines: Vec<&str> = body.lines().collect();
    let section = find_section(&lines);
    let fresh: Vec<String> = match review {
        Some(results) => criteria.iter().map(|c| line(c, results)).collect(),
        None => criteria
            .iter()
            .map(|c| format!("- [ ] {} {UNVERIFIED}", c.text))
            .collect(),
    };
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + fresh.len() + 2);
    match section {
        Some((head, end)) => {
            out.extend(lines[..=head].iter().map(|l| (*l).to_owned()));
            match review {
                Some(_) => {
                    out.extend(fresh);
                    if end < lines.len() {
                        out.push(String::new());
                    }
                }
                None => out.extend(lines[head + 1..end].iter().map(|l| uncheck(l))),
            }
            out.extend(lines[end..].iter().map(|l| (*l).to_owned()));
        }
        None => {
            let at = next
                .and_then(|n| lines.iter().position(|l| l.trim_end() == n))
                .unwrap_or(lines.len());
            out.extend(lines[..at].iter().map(|l| (*l).to_owned()));
            if out.last().is_some_and(|l| !l.trim().is_empty()) {
                out.push(String::new());
            }
            out.push(heading.to_owned());
            out.extend(fresh);
            out.push(String::new());
            out.extend(lines[at..].iter().map(|l| (*l).to_owned()));
        }
    }
    let mut body = out.join("\n");
    body.push('\n');
    Written {
        body,
        unverified: review.is_none(),
    }
}

fn is_criteria_heading(l: &str) -> bool {
    l.starts_with('#') && l.to_lowercase().contains("criterios de aceptación")
}

fn level(l: &str) -> Option<usize> {
    let n = l.chars().take_while(|c| *c == '#').count();
    (n > 0 && l[n..].starts_with(' ')).then_some(n)
}

/// `(título, fin)`: el renglón del título de la sección y el primero que ya
/// no es de ella (otro título del mismo nivel o más alto, o el final).
/// Los títulos dentro de un bloque de código no cuentan.
fn find_section(lines: &[&str]) -> Option<(usize, usize)> {
    let mut fence = false;
    let mut start: Option<(usize, usize)> = None;
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        let Some(lv) = level(l) else { continue };
        match start {
            None if is_criteria_heading(l) => start = Some((i, lv)),
            Some((h, hl)) if lv <= hl => return Some((h, i)),
            _ => {}
        }
    }
    start.map(|(h, _)| (h, lines.len()))
}

fn line(c: &Criterion, results: &[CriterionResult]) -> String {
    let Some(r) = results.iter().find(|r| r.n == c.n) else {
        return format!("- [ ] {} · sin evidencia: {}", c.text, "sin verificar");
    };
    match (r.status, &r.evidence) {
        (CriterionStatus::Met, Some(e)) => format!("- [x] {} ({e})", c.text),
        // Un `met` sin evidencia no pasa la validación; por las dudas.
        (CriterionStatus::Met, None) => format!("- [ ] {} · sin evidencia: {}", c.text, r.why),
        (CriterionStatus::Unmet, _) => format!("- [ ] {} · no se cumple: {}", c.text, r.why),
        _ => format!("- [ ] {} · sin evidencia: {}", c.text, r.why),
    }
}

/// `- [x] algo` → `- [ ] algo (sin verificar)`; lo demás queda igual.
fn uncheck(l: &str) -> String {
    let indent = l.len() - l.trim_start().len();
    let t = &l[indent..];
    for bullet in ["- ", "* ", "+ "] {
        if let Some(rest) = t.strip_prefix(bullet)
            && let Some(text) = rest
                .strip_prefix("[x]")
                .or_else(|| rest.strip_prefix("[X]"))
        {
            return format!(
                "{}{bullet}[ ]{} {UNVERIFIED}",
                &l[..indent],
                text.trim_end()
            );
        }
    }
    l.to_owned()
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use merlin_domain::Location;

    fn crit() -> Vec<Criterion> {
        vec![
            Criterion {
                n: 1,
                text: "C1. Mapea el 413.".into(),
            },
            Criterion {
                n: 2,
                text: "C2. Test con la fixture.".into(),
            },
            Criterion {
                n: 3,
                text: "C3. Docs.".into(),
            },
        ]
    }

    fn results() -> Vec<CriterionResult> {
        vec![
            CriterionResult {
                evidence: Some(Location::new("src/error.rs", 30).expect("loc")),
                why: "lo mapea".into(),
                ..CriterionResult::new(1, CriterionStatus::Met)
            },
            CriterionResult {
                why: "el test arma el error a mano".into(),
                ..CriterionResult::new(2, CriterionStatus::Unmet)
            },
            CriterionResult {
                why: "no encontré la guía".into(),
                ..CriterionResult::new(3, CriterionStatus::Unclear)
            },
        ]
    }

    const BODY: &str = "Closes #7\n\n## Qué cambia\nAlgo.\n\n## Criterios de aceptación → tests\n- [x] todo listo\n- [x] tests\n\n## Validación\n- [x] check.sh\n";

    #[test]
    fn con_revision_el_harness_escribe_la_seccion() {
        let r = results();
        let w = write(BODY, &crit(), Some(&r), HEADING, Some("## Validación"));
        assert!(!w.unverified);
        assert_eq!(
            w.body,
            "Closes #7\n\n## Qué cambia\nAlgo.\n\n## Criterios de aceptación → tests\n\
             - [x] C1. Mapea el 413. (src/error.rs:30)\n\
             - [ ] C2. Test con la fixture. · no se cumple: el test arma el error a mano\n\
             - [ ] C3. Docs. · sin evidencia: no encontré la guía\n\
             \n## Validación\n- [x] check.sh\n"
        );
    }

    #[test]
    fn sin_revision_desmarca_solo_esa_seccion() {
        let w = write(BODY, &crit(), None, HEADING, Some("## Validación"));
        assert!(w.unverified);
        assert!(
            w.body
                .contains("- [ ] todo listo (sin verificar)\n- [ ] tests (sin verificar)\n"),
            "{}",
            w.body
        );
        assert!(
            w.body.contains("## Validación\n- [x] check.sh"),
            "{}",
            w.body
        );
    }

    #[test]
    fn sin_criterios_no_toca_nada() {
        let w = write(BODY, &[], None, HEADING, None);
        assert_eq!(w.body, BODY);
        assert!(!w.unverified);
    }

    #[test]
    fn si_falta_la_seccion_la_agrega_antes_de_la_siguiente() {
        let body = "Closes #7\n\n## Qué cambia\nAlgo.\n\n## Validación\n- check\n";
        let w = write(body, &crit(), None, HEADING, Some("## Validación"));
        assert!(
            w.body.contains(
                "Algo.\n\n## Criterios de aceptación → tests\n- [ ] C1. Mapea el 413. (sin verificar)\n"
            ),
            "{}",
            w.body
        );
        assert!(
            w.body.contains("(sin verificar)\n\n## Validación"),
            "{}",
            w.body
        );
        let r = results();
        let w = write("Closes #7\n", &crit(), Some(&r), HEADING, None);
        assert!(
            w.body.ends_with("(src/error.rs:30)\n- [ ] C2. Test con la fixture. · no se cumple: el test arma el error a mano\n- [ ] C3. Docs. · sin evidencia: no encontré la guía\n\n"),
            "{}",
            w.body
        );
    }

    #[test]
    fn un_criterio_sin_respuesta_queda_sin_evidencia() {
        let r = vec![results().remove(0)];
        let w = write(BODY, &crit(), Some(&r), HEADING, None);
        assert!(
            w.body
                .contains("- [ ] C3. Docs. · sin evidencia: sin verificar"),
            "{}",
            w.body
        );
    }

    #[test]
    fn subtitulos_y_codigo_no_cortan_la_seccion() {
        let body = "## Criterios de aceptación → tests\n### Parte A\n- [x] a\n```\n## no es título\n- [x] dentro\n```\n## Validación\n";
        let w = write(body, &crit(), None, HEADING, None);
        assert!(w.body.contains("- [ ] a (sin verificar)"), "{}", w.body);
        assert!(w.body.contains("## Validación"), "{}", w.body);
        assert!(
            !w.body
                .starts_with("## Criterios de aceptación → tests\n## Criterios")
        );
    }

    #[test]
    fn el_titulo_sale_de_la_plantilla() {
        let (h, next) = template_headings(merlin_domain::git_template::DEFAULT_PR_BODY);
        assert_eq!(h, HEADING);
        assert_eq!(next.as_deref(), Some("## Validación"));
        let (h, next) = template_headings("## Otra cosa\n");
        assert_eq!((h.as_str(), next), (HEADING, None));
    }
}
