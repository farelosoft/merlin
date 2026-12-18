#![allow(clippy::expect_used, clippy::panic)] // tests de integración
//! `criteria::parse` sobre cuerpos reales de issues del repo (#245, ADR-0023 §1).

use merlin_domain::criteria::{Criterion, parse};

fn issue(n: u32) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/criterios/issue-{n}.md",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("fixture")
}

fn starts(c: &[Criterion]) -> Vec<String> {
    c.iter()
        .map(|c| c.text.chars().take(24).collect())
        .collect()
}

#[test]
fn los_tres_criterios_de_204_incluido_el_de_la_fixture() {
    let c = parse(&issue(204));
    assert_eq!(c.len(), 3);
    assert_eq!(c[2].n, 3);
    assert_eq!(
        c[2].text,
        "Test con la fixture real `openrouter/404-politica.sse`."
    );
}

#[test]
fn issues_208_y_227() {
    assert_eq!(parse(&issue(208)).len(), 3);
    assert_eq!(
        starts(&parse(&issue(227))),
        [
            "Si la última corrida de ",
            "Un `pr.open` que falló y",
            "Tests con los cierres re"
        ]
    );
}

#[test]
fn una_hu_refinada_da_los_acordados_y_no_los_del_original() {
    // #243 guarda el texto original (con sus casillas) en `<details>`.
    let c = parse(&issue(243));
    assert_eq!(c.len(), 6);
    assert!(c.iter().all(|c| c.text.starts_with(&format!("C{}.", c.n))));
}

#[test]
fn sin_casillas_y_casillas_en_codigo() {
    assert!(parse("Como Fabio quiero algo.\n\n## Notas\nnada").is_empty());
    let body = "## Criterios\n```\n- [ ] ejemplo de formato\n```\n- [ ] el de verdad";
    assert_eq!(parse(body).len(), 1);
}

/// Las marcas que escribió el script de Python (la sesión de
/// refinamiento del 2026-12-18) validan con el hash de Rust (#244).
#[test]
fn las_marcas_del_script_validan() {
    for n in [243, 244, 249] {
        let body = std::fs::read_to_string(format!(
            "{}/tests/fixtures/criterios/issue-{n}.md",
            env!("CARGO_MANIFEST_DIR")
        ))
        .expect("fixture");
        let m = merlin_domain::refine::agreed(&body)
            .unwrap_or_else(|| panic!("#{n}: la marca no valida"));
        assert_eq!(
            (m.by.as_str(), m.date.as_str()),
            ("fabio", "2026-12-18"),
            "#{n}"
        );
        // Tocar un criterio la invalida.
        let edited = body.replacen("- [ ] C1. ", "- [ ] C1. (editado) ", 1);
        assert!(merlin_domain::refine::agreed(&edited).is_none(), "#{n}");
    }
}
