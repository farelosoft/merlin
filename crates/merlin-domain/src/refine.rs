//! El cuerpo de una HU refinada (ADR-0023 §0). Lo arma el harness con los
//! criterios que aprobó el humano: el modelo no manda ni recibe el cuerpo.
//!
//! Forma del cuerpo:
//! 1. la historia de usuario (lo que había antes del primer `## `);
//! 2. `## Decisiones del refinamiento`, si hay;
//! 3. `## Criterios de aceptación`, una casilla por criterio (`C1.`, `C2.`…);
//! 4. el texto original en `<details>` (si ya estaba refinada, el que ya
//!    guardaba: no se anida);
//! 5. la marca `<!-- merlin:criterios-acordados por=… fecha=… hash=… -->`.
//!
//! El hash es SHA-256 (16 hex) de la sección de criterios normalizada
//! (líneas recortadas, finales `\n`): editar los criterios invalida la
//! marca; editar otra parte del cuerpo o reformatear, no. Es el mismo que
//! calculaba el script de Python que esto reemplaza (#229, #244), así las
//! marcas ya escritas valen.

use sha2::{Digest, Sha256};

/// La etiqueta de una HU refinada.
pub const LABEL: &str = "refinada";
/// El estado del Project de una HU lista para que la tome un agente.
pub const READY: &str = "Lista";

const MARK_OPEN: &str = "<!-- merlin:criterios-acordados ";
const MARK_CLOSE: &str = "-->";
const DETAILS_OPEN: &str = "<details><summary>Texto original, antes del refinamiento</summary>\n\n";
const DETAILS_CLOSE: &str = "\n\n</details>";
const CRITERIA: &str = "## Criterios de aceptación";
const DECISIONS: &str = "## Decisiones del refinamiento";

/// La marca de una HU refinada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub by: String,
    pub date: String,
    pub hash: String,
}

/// Lo que aprobó el humano.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Agreement<'a> {
    pub criteria: &'a [String],
    /// Alcance acordado; va primero entre las decisiones.
    pub scope: &'a str,
    pub decisions: &'a [String],
    pub by: &'a str,
    /// `AAAA-MM-DD`.
    pub date: &'a str,
}

/// La fecha UTC `AAAA-MM-DD` de un instante en ms Unix (para la marca).
pub fn date_of(ms: u64) -> String {
    // Días desde 1970-01-01 a fecha civil (H. Hinnant, «chrono-compatible
    // low-level date algorithms»).
    let z = (ms / 86_400_000) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// El inicio (UTC, en ms Unix) del día `AAAA-MM-DD`; `None` si no es una
/// fecha.
pub fn ms_of(date: &str) -> Option<u64> {
    let mut it = date.trim().splitn(3, '-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days).ok().map(|d| d * 86_400_000)
}

/// Los textos de los criterios de una HU refinada, sin su `Cn.`.
pub fn agreed_texts(body: &str) -> Vec<String> {
    crate::criteria::parse(body)
        .into_iter()
        .map(|c| {
            let t = c.text.as_str();
            let rest = t
                .strip_prefix('C')
                .map(|r| r.trim_start_matches(|ch: char| ch.is_ascii_digit()))
                .and_then(|r| r.strip_prefix(". "));
            match rest {
                Some(r) if t.len() > r.len() + 3 => r.to_owned(),
                _ => c.text,
            }
        })
        .collect()
}

/// Las casillas de la sección de criterios, numeradas.
pub fn section(criteria: &[String]) -> String {
    criteria
        .iter()
        .zip(1..)
        .map(|(c, n)| format!("- [ ] C{n}. {}", c.trim()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// El hash de una sección de criterios.
pub fn hash(section: &str) -> String {
    let digest = Sha256::digest(normalize(section).as_bytes());
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// El cuerpo refinado y el hash de su sección de criterios.
pub fn body(current: &str, a: &Agreement<'_>) -> (String, String) {
    let original = original(current);
    let head = current.split("\n## ").next().unwrap_or("").trim();
    let sec = section(a.criteria);
    let digest = hash(&sec);
    let mut parts: Vec<String> = Vec::new();
    if !head.is_empty() {
        parts.push(head.to_owned());
    }
    let decisions: Vec<String> = (!a.scope.trim().is_empty())
        .then(|| format!("Alcance: {}", a.scope.trim()))
        .into_iter()
        .chain(a.decisions.iter().map(|d| d.trim().to_owned()))
        .filter(|d| !d.is_empty())
        .collect();
    if !decisions.is_empty() {
        let list: Vec<String> = decisions.iter().map(|d| format!("- {d}")).collect();
        parts.push(format!("{DECISIONS}\n\n{}", list.join("\n")));
    }
    parts.push(format!("{CRITERIA}\n\n{sec}"));
    parts.push(format!("{DETAILS_OPEN}{original}{DETAILS_CLOSE}"));
    parts.push(format!(
        "{MARK_OPEN}por={} fecha={} hash={digest} {MARK_CLOSE}",
        a.by, a.date
    ));
    (parts.join("\n\n") + "\n", digest)
}

/// La marca de `body` si es válida: el hash coincide con la sección de
/// criterios de ahora. `None` sin marca o si los criterios cambiaron.
pub fn agreed(body: &str) -> Option<Mark> {
    let mark = last_mark(body)?;
    (hash(&criteria_section(body)?) == mark.hash).then_some(mark)
}

/// La última marca bien formada (las de antes pueden ser citas en el
/// texto, como «`<!-- merlin:criterios-acordados por=… -->`»).
fn last_mark(body: &str) -> Option<Mark> {
    let mut found = None;
    let mut rest = body;
    while let Some(i) = rest.find(MARK_OPEN) {
        let after = &rest[i + MARK_OPEN.len()..];
        let Some(end) = after.find(MARK_CLOSE) else {
            break;
        };
        if let Some(m) = parse_mark(&after[..end]) {
            found = Some(m);
        }
        rest = &after[end..];
    }
    found
}

fn parse_mark(attrs: &str) -> Option<Mark> {
    let mut by = None;
    let mut date = None;
    let mut hash = None;
    for kv in attrs.split_whitespace() {
        match kv.split_once('=') {
            Some(("por", v)) => by = Some(v.to_owned()),
            Some(("fecha", v)) => date = Some(v.to_owned()),
            Some(("hash", v)) => hash = Some(v.to_owned()),
            _ => {}
        }
    }
    let hash = hash.filter(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    Some(Mark {
        by: by?,
        date: date?,
        hash,
    })
}

/// El texto de la sección `## Criterios de aceptación`, sin el título:
/// hasta el próximo `## `, el `<details>` del original o la marca.
fn criteria_section(body: &str) -> Option<String> {
    let mut lines = body.lines().skip_while(|l| l.trim_end() != CRITERIA);
    lines.next()?;
    let sec: Vec<&str> = lines
        .take_while(|l| {
            !l.starts_with("## ")
                && !l.starts_with("<details><summary>")
                && !l.starts_with(MARK_OPEN)
        })
        .collect();
    Some(sec.join("\n"))
}

/// El texto original: el que guardaba el `<details>` si ya estaba
/// refinada, o el cuerpo entero; sin marcas.
fn original(current: &str) -> String {
    let kept = current.find(DETAILS_OPEN).and_then(|i| {
        let from = i + DETAILS_OPEN.len();
        let end = current[from..].find(DETAILS_CLOSE)?;
        Some(&current[from..from + end])
    });
    strip_marks(kept.unwrap_or(current).trim())
        .trim()
        .to_owned()
}

/// Quita toda marca (`<!-- merlin:criterios-acordados … -->`).
fn strip_marks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(MARK_OPEN) {
        let after = &rest[i + MARK_OPEN.len()..];
        match after.find(MARK_CLOSE) {
            // Como el script: una marca no tiene `>` adentro.
            Some(end) if !after[..end].contains('>') => {
                out.push_str(&rest[..i]);
                rest = &after[end + MARK_CLOSE.len()..];
            }
            _ => {
                out.push_str(&rest[..i + MARK_OPEN.len()]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Líneas recortadas, finales `\n`, sin líneas vacías en los extremos.
fn normalize(s: &str) -> String {
    s.replace("\r\n", "\n")
        .trim()
        .split('\n')
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agreement<'a>(criteria: &'a [String], decisions: &'a [String]) -> Agreement<'a> {
        Agreement {
            criteria,
            scope: "",
            decisions,
            by: "fabio",
            date: "2026-12-18",
        }
    }

    const ORIGINAL: &str =
        "**Como** dev, **quiero** algo.\n\n## Criterios de aceptación\n- [ ] Que ande.\n";

    #[test]
    fn arma_el_cuerpo_y_la_marca_vale() {
        let crit = vec!["Exporta a CSV.".to_owned(), "Con encabezados.".to_owned()];
        let dec = vec!["Solo UTF-8.".to_owned()];
        let (b, h) = body(ORIGINAL, &agreement(&crit, &dec));
        assert!(b.starts_with("**Como** dev, **quiero** algo.\n\n## Decisiones del refinamiento\n\n- Solo UTF-8.\n\n## Criterios de aceptación\n\n- [ ] C1. Exporta a CSV.\n- [ ] C2. Con encabezados.\n\n<details>"), "{b}");
        assert!(b.contains("- [ ] Que ande."), "el original queda: {b}");
        assert!(b.ends_with(&format!("hash={h} -->\n")), "{b}");
        let m = agreed(&b).expect("marca válida");
        assert_eq!((m.by.as_str(), m.date.as_str()), ("fabio", "2026-12-18"));
        // Los criterios que salen del cuerpo son los acordados.
        let parsed: Vec<String> = crate::criteria::parse(&b)
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(parsed, ["C1. Exporta a CSV.", "C2. Con encabezados."]);
    }

    #[test]
    fn editar_los_criterios_invalida_y_lo_demas_no() {
        let crit = vec!["Exporta a CSV.".to_owned()];
        let (b, _) = body(ORIGINAL, &agreement(&crit, &[]));
        assert!(agreed(&b.replace("Exporta a CSV.", "Exporta a TSV.")).is_none());
        assert!(agreed(&b.replace("**Como** dev", "**Como** persona")).is_some());
        // Reformatear (espacios al final, CRLF) no la invalida.
        assert!(agreed(&b.replace("Exporta a CSV.", "Exporta a CSV.   ")).is_some());
        assert!(agreed(&b.replace('\n', "\r\n")).is_some());
        assert!(agreed(ORIGINAL).is_none(), "sin marca");
    }

    #[test]
    fn refinar_otra_vez_no_anida_el_original() {
        let crit = vec!["Uno.".to_owned()];
        let (b1, _) = body(ORIGINAL, &agreement(&crit, &[]));
        let crit2 = vec!["Uno.".to_owned(), "Dos.".to_owned()];
        let (b2, _) = body(&b1, &agreement(&crit2, &[]));
        assert_eq!(b2.matches("<details>").count(), 1, "{b2}");
        assert_eq!(b2.matches(MARK_OPEN).count(), 1, "{b2}");
        assert!(b2.contains("- [ ] Que ande."), "{b2}");
        assert!(agreed(&b2).is_some());
    }

    #[test]
    fn el_alcance_va_primero_entre_las_decisiones() {
        let crit = vec!["Uno.".to_owned()];
        let dec = vec!["Sin red.".to_owned()];
        let a = Agreement {
            scope: "solo la CLI",
            ..agreement(&crit, &dec)
        };
        let (b, _) = body(ORIGINAL, &a);
        assert!(
            b.contains("## Decisiones del refinamiento\n\n- Alcance: solo la CLI\n- Sin red.\n"),
            "{b}"
        );
    }

    #[test]
    fn fecha_de_un_instante() {
        assert_eq!(date_of(0), "1970-01-01");
        assert_eq!(date_of(951_782_400_000), "2000-02-29");
        assert_eq!(date_of(1_797_552_000_000), "2026-12-18");
        for ms in [0, 951_782_400_000, 1_797_552_000_000] {
            assert_eq!(ms_of(&date_of(ms)), Some(ms));
        }
        assert_eq!(ms_of("2026-13-01"), None);
        assert_eq!(ms_of("ayer"), None);
    }

    #[test]
    fn los_textos_acordados_sin_su_numero() {
        let crit = vec!["Exporta.".to_owned(), "C2 no es número".to_owned()];
        let (b, _) = body(ORIGINAL, &agreement(&crit, &[]));
        assert_eq!(agreed_texts(&b), ["Exporta.", "C2 no es número"]);
    }

    #[test]
    fn una_cita_de_la_marca_no_cuenta_como_marca() {
        let b = "texto `<!-- merlin:criterios-acordados por=… fecha=… hash=… -->`\n";
        assert!(last_mark(b).is_none());
    }
}
