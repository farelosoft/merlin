//! Listo con evidencia (#211): lo que el texto final del agente afirma
//! («hice el commit», «los tests pasan») contra lo que la sesión registra.
//! Determinista y sin modelo: frases simples por oración y las tools que
//! terminaron. Si no cuadra, el harness lo dice; no corrige nada.

/// Una tool que terminó en la sesión, en orden: bien (`ok`) o con error.
#[derive(Debug, Clone, Copy)]
pub struct Call<'a> {
    pub tool: &'a str,
    pub args_json: &'a str,
    pub ok: bool,
}

/// Algo que el agente dice que hizo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claim {
    Commit,
    Tests,
    Fmt,
    NewTest,
    PullRequest,
    /// El último `pr.open` falló y el cierre no lo dice (#227).
    PrFailed,
}

impl Claim {
    /// Qué dice y qué falta, para la persona.
    pub fn describe(self) -> &'static str {
        match self {
            Claim::Commit => "dice que hizo un commit; ningún git.commit terminó bien",
            Claim::Tests => {
                "dice que los tests pasan; la última corrida de tests (o check.sh) falló o no hubo ninguna"
            }
            Claim::Fmt => {
                "dice que formateó el código; no hay ningún comando fmt que haya terminado"
            }
            Claim::NewTest => "dice que agregó un test; no se escribió ningún archivo de tests",
            Claim::PullRequest => "dice que abrió el PR; ningún pr.open terminó bien",
            Claim::PrFailed => "el último pr.open falló y el cierre no lo menciona",
        }
    }
}

/// Lo que `text` afirma sin respaldo en `calls` (las tools que terminaron
/// en la sesión, en orden), sin repetir y en orden.
pub fn unbacked(text: &str, calls: &[Call<'_>]) -> Vec<Claim> {
    let mut out = Vec::new();
    let sentences = sentences(text);
    for sentence in &sentences {
        for claim in claims(sentence) {
            if !out.contains(&claim) && !backed(claim, calls) {
                out.push(claim);
            }
        }
    }
    let pr_failed = calls
        .iter()
        .rev()
        .find(|c| c.tool == "pr.open")
        .is_some_and(|c| !c.ok);
    if pr_failed && !sentences.iter().any(|s| tells_pr_failed(s)) {
        out.push(Claim::PrFailed);
    }
    out
}

/// La última corrida de tests de la sesión: el comando (sus argumentos) y si
/// terminó bien. Para retomar una tarea sabiendo cómo quedó.
pub fn last_tests<'a>(calls: &[Call<'a>]) -> Option<(&'a str, bool)> {
    calls
        .iter()
        .rev()
        .find(|c| runs_tests(c))
        .map(|c| (c.args_json, c.ok))
}

fn runs_tests(c: &Call<'_>) -> bool {
    c.tool.starts_with("shell")
        && has(
            &c.args_json.to_lowercase(),
            &["test", "pytest", "jest", "vitest", "check.sh"],
        )
}

/// Una oración que habla del PR (o del push) y de que no salió.
fn tells_pr_failed(s: &str) -> bool {
    let pr = s
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| matches!(w, "pr" | "push" | "pull" | "publicar" | "publiqué"))
        || s.contains("pr.open");
    pr && has(
        s,
        &[
            "fall",
            "rechaz",
            "error",
            "no ",
            "pendiente",
            "falta",
            "bloque",
            "fail",
            "reject",
        ],
    )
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

fn backed(claim: Claim, calls: &[Call<'_>]) -> bool {
    let is_shell = |c: &Call<'_>, words: &[&str]| {
        c.tool.starts_with("shell") && has(&c.args_json.to_lowercase(), words)
    };
    let shell = |words: &[&str]| calls.iter().any(|c| c.ok && is_shell(c, words));
    let ok_tool = |name: &str| calls.iter().any(|c| c.ok && c.tool == name);
    match claim {
        Claim::Commit => ok_tool("git.commit") || shell(&["git commit"]),
        // Cuenta la última corrida: una anterior en verde no tapa un rojo.
        Claim::Tests => calls
            .iter()
            .rev()
            .find(|c| runs_tests(c))
            .is_some_and(|c| c.ok),
        Claim::Fmt => shell(&["fmt", "prettier", "black", "format"]),
        Claim::NewTest => calls.iter().any(|c| {
            c.ok && matches!(c.tool, "fs.write" | "fs.edit")
                && c.args_json.to_lowercase().contains("test")
        }),
        Claim::PullRequest => ok_tool("pr.open"),
        Claim::PrFailed => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call<'a>(tool: &'a str, args_json: &'a str) -> Call<'a> {
        Call {
            tool,
            args_json,
            ok: true,
        }
    }

    fn failed<'a>(tool: &'a str, args_json: &'a str) -> Call<'a> {
        Call {
            ok: false,
            ..call(tool, args_json)
        }
    }

    #[test]
    fn la_ultima_corrida_de_tests_manda() {
        // #227, cierre real de la corrida de #169: check.sh en rojo después
        // de un cargo test en verde.
        let text = "Listo: pasaron todos los tests.";
        let calls = [
            call(
                "shell",
                r#"{"command":"cargo test -p merlin-model-openai"}"#,
            ),
            failed("shell", r#"{"command":"scripts/check.sh"}"#),
        ];
        assert_eq!(unbacked(text, &calls), [Claim::Tests]);
        let green = [calls[1], call("shell", r#"{"command":"scripts/check.sh"}"#)];
        assert!(unbacked(text, &green).is_empty());
    }

    #[test]
    fn un_pr_open_fallido_que_el_cierre_calla() {
        // #227, cierre real: pr.open rechazado por el hook.
        let calls = [
            call("git.commit", "{}"),
            failed("pr.open", r#"{"kind":"fix"}"#),
        ];
        let text = "El commit y el cambio ya estaban listos.";
        assert_eq!(unbacked(text, &calls), [Claim::PrFailed]);
        let honest = "Hice el commit, pero el PR no se abrió: el hook pre-push lo rechazó.";
        assert!(unbacked(honest, &calls).is_empty());
        // Un reintento que salió bien lo arregla.
        let retried = [calls[0], calls[1], call("pr.open", "{}")];
        assert!(unbacked(text, &retried).is_empty());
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
