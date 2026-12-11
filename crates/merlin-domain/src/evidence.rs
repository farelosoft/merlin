//! Listo con evidencia (#211): lo que el texto final del agente afirma
//! («hice el commit», «los tests pasan») contra lo que la sesión registra.
//! Determinista y sin modelo: frases simples por oración y las tools que
//! terminaron bien. Si no cuadra, el harness lo dice; no corrige nada.

/// Una tool que terminó bien en la sesión.
#[derive(Debug, Clone, Copy)]
pub struct DoneCall<'a> {
    pub tool: &'a str,
    pub args_json: &'a str,
}

/// Algo que el agente dice que hizo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claim {
    Commit,
    Tests,
    Fmt,
    NewTest,
    PullRequest,
}

impl Claim {
    /// Qué dice y qué falta, para la persona.
    pub fn describe(self) -> &'static str {
        match self {
            Claim::Commit => "dice que hizo un commit; ningún git.commit terminó bien",
            Claim::Tests => {
                "dice que corrió los tests; no hay ningún comando de tests que haya terminado"
            }
            Claim::Fmt => {
                "dice que formateó el código; no hay ningún comando fmt que haya terminado"
            }
            Claim::NewTest => "dice que agregó un test; no se escribió ningún archivo de tests",
            Claim::PullRequest => "dice que abrió el PR; ningún pr.open terminó bien",
        }
    }
}

/// Lo que `text` afirma sin respaldo en `done` (las tools que terminaron bien
/// en la sesión), sin repetir y en orden.
pub fn unbacked(text: &str, done: &[DoneCall<'_>]) -> Vec<Claim> {
    let mut out = Vec::new();
    for sentence in sentences(text) {
        for claim in claims(&sentence) {
            if !out.contains(&claim) && !backed(claim, done) {
                out.push(claim);
            }
        }
    }
    out
}

/// Oraciones en minúsculas, sin marcas de markdown. Una línea de lista
/// también corta.
fn sentences(text: &str) -> Vec<String> {
    let clean: String = text
        .chars()
        .filter(|c| !matches!(c, '*' | '`' | '_' | '#' | '>'))
        .collect::<String>()
        .to_lowercase();
    clean
        .split(['.', '\n', '!', '?', ';', '(', ')'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Una oración que niega, deja para después o planea no afirma nada.
const NOT_DONE: &[&str] = &[
    "no ",
    "aún",
    "todavía",
    "pendiente",
    "falta",
    "cuando estés",
    "podemos",
    "puedo",
    "voy a",
    "vamos a",
    "hay que",
    "debería",
    "necesit",
    "not ",
    "yet",
    "pending",
    "once you",
    "can ",
    "will ",
    "need",
    "should",
    "going to",
];

/// Comienzos de palabra de un verbo en pasado o de resultado.
const DID: &[&str] = &[
    "realic",
    "realiz",
    "hice",
    "hech",
    "creé",
    "cread",
    "creó",
    "confirm",
    "ejecut",
    "corrí",
    "corrió",
    "pasan",
    "pasaron",
    "pasó",
    "agregu",
    "agreg",
    "añad",
    "abrí",
    "abrió",
    "abiert",
    "aplic",
    "done",
    "ran",
    "added",
    "created",
    "opened",
    "passed",
    "passing",
    "committed",
];

fn has(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| s.contains(w))
}

fn did(s: &str) -> bool {
    s.split(|c: char| !c.is_alphanumeric())
        .any(|w| DID.iter().any(|p| w.starts_with(p)))
}

fn claims(s: &str) -> Vec<Claim> {
    if has(s, NOT_DONE) {
        return Vec::new();
    }
    let mut out = Vec::new();
    // «Nuevo test en …» en una lista de cambios ya es una afirmación.
    if has(s, &["nuevo test", "test nuevo", "new test"])
        || (did(s) && has(s, &["un test", "a test"]))
    {
        out.push(Claim::NewTest);
    }
    if !did(s) {
        return out;
    }
    if s.contains("commit") && !s.contains("git.commit") {
        out.push(Claim::Commit);
    }
    if has(
        s,
        &[
            "cargo test",
            "las pruebas",
            "los tests",
            "tests pass",
            "todas las pruebas",
        ],
    ) {
        out.push(Claim::Tests);
    }
    if has(s, &["cargo fmt", "rustfmt", "prettier", "black "]) {
        out.push(Claim::Fmt);
    }
    if has(
        s,
        &["el pr", "pull request", "opened a pr", "pr abierto", "pr #"],
    ) {
        out.push(Claim::PullRequest);
    }
    out
}

fn backed(claim: Claim, done: &[DoneCall<'_>]) -> bool {
    let shell = |words: &[&str]| {
        done.iter()
            .any(|c| c.tool.starts_with("shell") && has(&c.args_json.to_lowercase(), words))
    };
    match claim {
        Claim::Commit => done.iter().any(|c| c.tool == "git.commit") || shell(&["git commit"]),
        Claim::Tests => shell(&["test", "pytest", "jest", "vitest"]),
        Claim::Fmt => shell(&["fmt", "prettier", "black", "format"]),
        Claim::NewTest => done.iter().any(|c| {
            matches!(c.tool, "fs.write" | "fs.edit") && c.args_json.to_lowercase().contains("test")
        }),
        Claim::PullRequest => done.iter().any(|c| c.tool == "pr.open"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call<'a>(tool: &'a str, args_json: &'a str) -> DoneCall<'a> {
        DoneCall { tool, args_json }
    }

    #[test]
    fn con_la_tool_que_lo_respalda_no_dice_nada() {
        let text = "Hice el commit. Corrí cargo test y las pruebas pasan. Abrí el PR #3.";
        assert_eq!(
            unbacked(text, &[]),
            [Claim::Commit, Claim::Tests, Claim::PullRequest]
        );
        let done = [
            call("git.commit", "{}"),
            call("shell", r#"{"command":"cargo test -p x"}"#),
            call("pr.open", "{}"),
        ];
        assert!(unbacked(text, &done).is_empty());
    }

    #[test]
    fn lo_negado_o_pendiente_no_es_una_afirmacion() {
        let text = "El commit no se completó aún. Cuando estés listo, podemos confirmar el commit y abrir el PR.";
        assert!(unbacked(text, &[]).is_empty());
    }

    #[test]
    fn un_test_nuevo_necesita_escribir_un_archivo_de_tests() {
        let text = "Agregué un test nuevo para el 404.";
        assert_eq!(
            unbacked(text, &[call("fs.edit", r#"{"path":"src/error.rs"}"#)]),
            [Claim::NewTest]
        );
        assert!(unbacked(text, &[call("fs.edit", r#"{"path":"tests/http.rs"}"#)]).is_empty());
    }

    #[test]
    fn hablar_de_la_tool_no_es_afirmar() {
        assert!(unbacked("Puedo usar git.commit cuando quieras.", &[]).is_empty());
        assert!(unbacked("Leí el archivo de tests.", &[]).is_empty());
    }
}
