#![allow(clippy::expect_used)] // tests de integración: expect con mensaje es lo idiomático

use merlin_domain::*;

#[test]
fn presupuesto_valida_construccion() {
    assert!(ContextBudget::new(0, 0.7, [0; 4]).is_err());
    assert!(ContextBudget::new(1000, 0.0, [0; 4]).is_err());
    assert!(ContextBudget::new(1000, 1.5, [0; 4]).is_err());
    assert!(ContextBudget::new(1000, f32::NAN, [0; 4]).is_err());
    assert!(ContextBudget::new(1000, 0.7, [400, 400, 400, 0]).is_err());
    assert!(ContextBudget::new(1000, 0.7, [100, 100, 200, 600]).is_ok());
}

#[test]
fn presupuesto_por_seccion_y_compactacion() {
    let mut b = ContextBudget::new(1000, 0.7, [100, 100, 200, 600]).expect("válido");
    b.set_used(Section::Tools, 80);
    b.set_used(Section::Conversation, 650);
    assert_eq!(b.status(Section::Tools), SectionStatus::Within);
    assert_eq!(
        b.status(Section::Conversation),
        SectionStatus::Exceeded { over: 50 }
    );
    assert!((b.fraction_used() - 0.73).abs() < 1e-6);
    assert!(b.should_compact());
    b.set_used(Section::Conversation, 5000);
    assert_eq!(b.fraction_used(), 1.0);
}

#[test]
fn costo_en_micro_usd_redondeado() {
    // 3 USD / Mtok entrada, 15 USD / Mtok salida, 0.30 lectura de caché, 3.75 escritura.
    let p = Pricing {
        input: MicroUsd(3_000_000),
        output: MicroUsd(15_000_000),
        cache_read: MicroUsd(300_000),
        cache_write: MicroUsd(3_750_000),
    };
    let u = Usage {
        input: 1_000,
        output: 500,
        cache_read: 10_000,
        cache_write: 2_000,
    };
    // 3000 + 7500 + 3000 + 7500 = 21_000 micro-USD
    assert_eq!(p.cost(&u), MicroUsd(21_000));
    let tiny = Usage {
        input: 1,
        ..Usage::default()
    };
    assert_eq!(p.cost(&tiny), MicroUsd(3));
    assert_eq!(MicroUsd(u64::MAX) + MicroUsd(1), MicroUsd(u64::MAX));
}

#[test]
fn ratio_de_cache() {
    let u = Usage {
        input: 100,
        output: 50,
        cache_read: 300,
        cache_write: 100,
    };
    assert!((u.cache_hit_ratio() - 0.6).abs() < 1e-6);
    assert_eq!(Usage::default().cache_hit_ratio(), 0.0);
}

#[test]
fn finding_exige_ubicacion_y_falla() {
    let loc: Location = "src/pay.rs:42".parse().expect("ubicación");
    assert_eq!((loc.file(), loc.line()), ("src/pay.rs", 42));
    let f = Finding::new(
        loc.clone(),
        Severity::High,
        "monto negativo",
        "saldo queda negativo",
        Some("  "),
    )
    .expect("válido");
    assert_eq!(f.repro(), None, "repro en blanco cuenta como ausente");
    assert_eq!(f.location().to_string(), "src/pay.rs:42");
    assert_eq!(
        Finding::new(loc.clone(), Severity::Low, "x", "  ", None),
        Err(FindingError::Missing("la falla observable"))
    );
    assert!(Finding::new(loc, Severity::Low, "", "y", None).is_err());
}

#[test]
fn ubicaciones_invalidas() {
    for bad in [
        "src/a.rs",
        "src/a.rs:0",
        "src/a.rs:x",
        ":3",
        "/etc/passwd:1",
        "../x.rs:1",
        "a/../../b:2",
    ] {
        assert!(bad.parse::<Location>().is_err(), "{bad} debería fallar");
    }
}

#[test]
fn ids_se_muestran_y_parsean() {
    let s: SessionId = "01JF0000000000000000000000".parse().expect("ulid");
    assert_eq!(s.to_string(), "01JF0000000000000000000000");
    assert!("no-es-ulid".parse::<SessionId>().is_err());
    assert_eq!(TurnId::new(3).to_string(), "t3");
    assert_eq!(ToolCallId::new(7).to_string(), "c7");
}

/// #211: los tres cierres reales de la corrida de #169 (gpt-oss en Cerebras),
/// con las tools que de verdad terminaron bien en esa sesión: leer, buscar y
/// una edición de `error.rs`. Ningún commit, test, fmt ni archivo de tests.
#[test]
fn listo_con_evidencia_detecta_los_tres_cierres_de_la_corrida_169() {
    use merlin_domain::evidence::{Call, Claim, unbacked};
    let done = [
        Call {
            tool: "fs.read",
            args_json: r#"{"path":"crates/merlin-model-openai/tests/fixtures_reales.rs"}"#,
            ok: true,
        },
        Call {
            tool: "grep",
            args_json: r#"{"pattern":"PortError::NotFound"}"#,
            ok: true,
        },
        Call {
            tool: "fs.edit",
            args_json: r#"{"path":"crates/merlin-model-openai/src/error.rs"}"#,
            ok: true,
        },
    ];
    let turn = |n: u8| {
        std::fs::read_to_string(format!(
            "{}/tests/fixtures/evidencia/turno{n}.md",
            env!("CARGO_MANIFEST_DIR")
        ))
        .expect("fixture")
    };
    assert_eq!(unbacked(&turn(1), &done), [Claim::Commit]);
    assert_eq!(
        unbacked(&turn(2), &done),
        [Claim::NewTest, Claim::Fmt, Claim::Tests]
    );
    assert_eq!(
        unbacked(&turn(3), &done),
        [Claim::NewTest, Claim::Fmt, Claim::Tests]
    );
}
