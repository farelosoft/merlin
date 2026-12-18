//! Criterios de aceptación de una HU (ADR-0023 §1): las casillas del cuerpo
//! del issue, numeradas. Lo extrae el harness, nunca el modelo, y es lo que
//! Melba verifica y lo que `pr.open` marca.
//!
//! Reglas de [`parse`]:
//! - Cuentan las casillas `- [ ]` y `- [x]` (también con `*` o `+`) bajo un
//!   título que contenga «criterio», sin importar mayúsculas ni el nivel `#`,
//!   hasta el siguiente título de su nivel o más alto. Si el cuerpo no tiene
//!   un título así, cuentan todas sus casillas.
//! - La marca `[x]` se ignora: una casilla marcada también es un criterio.
//! - Una casilla anidada se une a la de arriba (`arriba · anidada`).
//! - No cuentan las casillas dentro de un bloque de código, de un bloque
//!   `<details>` (ahí va el texto original de una HU refinada) ni bajo
//!   `## Verificación manual`.

/// Un criterio, numerado desde 1 en el orden del cuerpo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Criterion {
    pub n: u32,
    pub text: String,
}

/// Separador entre una casilla y las anidadas que se le unen.
const JOIN: &str = " · ";

/// Los criterios de `body`. Vacío si no tiene casillas.
pub fn parse(body: &str) -> Vec<Criterion> {
    let lines = visible(body);
    let titled = lines
        .iter()
        .any(|l| heading(l).is_some_and(|(_, t)| is_criteria(t)));
    // Nivel del título de criterios en el que estamos, si estamos en uno.
    let mut inside: Option<usize> = None;
    // Bajo `Verificación manual`, hasta el próximo título de su nivel.
    let mut manual: Option<usize> = None;
    let mut out: Vec<Criterion> = Vec::new();
    // Sangría de la casilla de arriba del criterio actual.
    let mut top_indent = 0;
    for line in lines {
        if let Some((level, title)) = heading(line) {
            if inside.is_some_and(|l| level <= l) {
                inside = None;
            }
            if manual.is_some_and(|l| level <= l) {
                manual = None;
            }
            if is_manual(title) {
                manual = Some(level);
            } else if is_criteria(title) {
                inside = Some(level);
            }
            continue;
        }
        if manual.is_some() || (titled && inside.is_none()) {
            continue;
        }
        let Some((indent, text)) = checkbox(line) else {
            continue;
        };
        match out.last_mut() {
            Some(last) if indent > top_indent => {
                last.text.push_str(JOIN);
                last.text.push_str(text);
            }
            _ => {
                top_indent = indent;
                let n = u32::try_from(out.len() + 1).unwrap_or(u32::MAX);
                out.push(Criterion {
                    n,
                    text: text.to_owned(),
                });
            }
        }
    }
    out
}

/// Las líneas fuera de bloques de código y de `<details>`.
fn visible(body: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut fence: Option<&str> = None;
    let mut details = 0usize;
    for line in body.lines() {
        let t = line.trim_start();
        if let Some(f) = fence {
            if t.starts_with(f) {
                fence = None;
            }
            continue;
        }
        if t.starts_with("```") {
            fence = Some("```");
            continue;
        }
        if t.starts_with("~~~") {
            fence = Some("~~~");
            continue;
        }
        let lower = t.to_lowercase();
        let opens = lower.matches("<details").count();
        let closes = lower.matches("</details>").count();
        if opens > 0 || closes > 0 || details > 0 {
            details = (details + opens).saturating_sub(closes);
            continue;
        }
        out.push(line);
    }
    out
}

/// `## Título` → (nivel, título).
fn heading(line: &str) -> Option<(usize, &str)> {
    let t = line.trim_start();
    let level = t.bytes().take_while(|&b| b == b'#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &t[level..];
    rest.starts_with(' ').then(|| (level, rest.trim()))
}

fn is_criteria(title: &str) -> bool {
    title.to_lowercase().contains("criterio")
}

fn is_manual(title: &str) -> bool {
    let t = title.to_lowercase();
    t.contains("verificación manual") || t.contains("verificacion manual")
}

/// `  - [ ] texto` → (sangría, texto).
fn checkbox(line: &str) -> Option<(usize, &str)> {
    let indent = line.len() - line.trim_start().len();
    let rest = line.trim_start();
    let rest = rest
        .strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .or_else(|| rest.strip_prefix("+ "))?;
    let rest = rest
        .strip_prefix("[ ]")
        .or_else(|| rest.strip_prefix("[x]"))
        .or_else(|| rest.strip_prefix("[X]"))?;
    let text = rest.trim();
    (!text.is_empty()).then_some((indent, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(body: &str) -> Vec<String> {
        parse(body).into_iter().map(|c| c.text).collect()
    }

    #[test]
    fn solo_las_casillas_bajo_el_titulo_de_criterios() {
        let body = "## Tareas\n- [ ] no\n\n## Criterios de aceptación\n- [ ] uno\n- [x] dos\n\n## Notas\n- [ ] tampoco\n";
        let c = parse(body);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].n, c[0].text.as_str()), (1, "uno"));
        assert_eq!((c[1].n, c[1].text.as_str()), (2, "dos"));
    }

    #[test]
    fn sin_titulo_cuentan_todas_y_sin_casillas_no_hay() {
        assert_eq!(texts("- [ ] a\n* [X] b\ntexto\n+ [ ] c"), ["a", "b", "c"]);
        assert!(parse("Sin casillas.\n- una lista\n").is_empty());
        assert!(parse("").is_empty());
    }

    #[test]
    fn el_titulo_no_distingue_mayusculas_ni_nivel_y_corta_en_su_nivel() {
        let body = "# HU\n### CRITERIOS\n- [ ] a\n#### Detalle\n- [ ] b\n### Otra\n- [ ] no";
        assert_eq!(texts(body), ["a", "b"]);
    }

    #[test]
    fn las_anidadas_se_unen_a_la_de_arriba() {
        let body = "## Criterios\n- [ ] padre\n  - [ ] hijo\n    - [ ] nieto\n- [ ] otro";
        assert_eq!(texts(body), ["padre · hijo · nieto", "otro"]);
    }

    #[test]
    fn codigo_details_y_verificacion_manual_no_cuentan() {
        let body = "## Criterios\n- [ ] sí\n```md\n- [ ] en código\n```\n<details><summary>orig</summary>\n\n## Criterios de aceptación\n- [ ] viejo\n\n</details>\n### Verificación manual\n- [ ] Fabio en pty\n## Criterios extra\n- [ ] también";
        assert_eq!(texts(body), ["sí", "también"]);
    }

    #[test]
    fn una_casilla_vacia_no_es_criterio() {
        assert!(parse("- [ ]\n- [ ]   ").is_empty());
    }
}
