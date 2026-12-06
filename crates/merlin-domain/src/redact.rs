//! Redactor de secretos: lo que llega al modelo o al store no lleva claves.
//!
//! Reglas deterministas, sin expresiones regulares:
//! - **Tokens con prefijo conocido** (AWS, GitHub, GitLab, OpenAI/Anthropic,
//!   Stripe, Slack, Google, npm), con borde de palabra delante y un mínimo de
//!   caracteres del alfabeto del token.
//! - **Bloques PEM de clave privada**, de `-----BEGIN … PRIVATE KEY-----` a su
//!   `-----END …-----`.
//! - **Asignaciones a nombres sospechosos** (`password`, `secret`, `token`,
//!   `api_key`…) de un literal entre comillas de 8 o más caracteres sin espacios.
//!
//! Prefiere algún falso positivo a dejar pasar una clave: una línea redactada
//! de más solo cuesta contexto.

use std::borrow::Cow;

/// Lo que reemplaza a un secreto.
pub const REDACTED: &str = "[REDACTADO]";

/// Prefijo, alfabeto y largo mínimo (exacto si `exact`) de lo que le sigue.
struct Token {
    prefix: &'static str,
    min: usize,
    exact: bool,
    charset: fn(u8) -> bool,
}

fn upper_digit(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit()
}
fn alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}
fn alnum_under(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}
fn alnum_dash_under(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}
fn alnum_dash(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-'
}

const fn tok(prefix: &'static str, min: usize, charset: fn(u8) -> bool) -> Token {
    Token {
        prefix,
        min,
        exact: false,
        charset,
    }
}

const TOKENS: &[Token] = &[
    Token {
        prefix: "AKIA",
        min: 16,
        exact: true,
        charset: upper_digit,
    },
    Token {
        prefix: "ASIA",
        min: 16,
        exact: true,
        charset: upper_digit,
    },
    tok("ghp_", 30, alnum),
    tok("gho_", 30, alnum),
    tok("ghu_", 30, alnum),
    tok("ghs_", 30, alnum),
    tok("ghr_", 30, alnum),
    tok("github_pat_", 20, alnum_under),
    tok("glpat-", 20, alnum_dash_under),
    tok("sk-", 20, alnum_dash_under),
    tok("sk_live_", 16, alnum),
    tok("sk_test_", 16, alnum),
    tok("rk_live_", 16, alnum),
    tok("xoxb-", 10, alnum_dash),
    tok("xoxp-", 10, alnum_dash),
    tok("xoxa-", 10, alnum_dash),
    tok("xoxr-", 10, alnum_dash),
    tok("xoxs-", 10, alnum_dash),
    tok("AIza", 35, alnum_dash_under),
    tok("npm_", 36, alnum),
];

/// Nombres que delatan un secreto en una asignación (en minúsculas).
const SUSPICIOUS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "api-key",
    "access_key",
    "private_key",
    "client_secret",
];

const PEM_BEGIN: &str = "-----BEGIN ";
const PEM_END: &str = "-----END ";
const MIN_LITERAL: usize = 8;

/// Devuelve `text` con los secretos reemplazados por [`REDACTED`]. Sin
/// secretos, no copia nada.
pub fn redact(text: &str) -> Cow<'_, str> {
    let spans = find_spans(text);
    if spans.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, end) in spans {
        if start < last {
            // Solapado con el anterior (p. ej. un token dentro de un literal).
            last = last.max(end);
            continue;
        }
        out.push_str(&text[last..start]);
        out.push_str(REDACTED);
        last = end;
    }
    out.push_str(&text[last..]);
    Cow::Owned(out)
}

/// Tramos `[inicio, fin)` a redactar, ordenados por inicio.
fn find_spans(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let mut spans = Vec::new();
    pem_blocks(text, &mut spans);
    let mut i = 0;
    while i < b.len() {
        let boundary = i == 0 || !alnum_under(b[i - 1]);
        if boundary && let Some(end) = token_at(b, i) {
            spans.push((i, end));
            i = end;
            continue;
        }
        i += 1;
    }
    assignments(text, &mut spans);
    spans.sort_unstable();
    spans
}

fn token_at(b: &[u8], i: usize) -> Option<usize> {
    for t in TOKENS {
        let p = t.prefix.as_bytes();
        if b.len() - i < p.len() + t.min || &b[i..i + p.len()] != p {
            continue;
        }
        let body = i + p.len();
        let len = b[body..].iter().take_while(|&&c| (t.charset)(c)).count();
        let ok = if t.exact { len == t.min } else { len >= t.min };
        if ok {
            return Some(body + len);
        }
    }
    None
}

fn pem_blocks(text: &str, spans: &mut Vec<(usize, usize)>) {
    let mut from = 0;
    while let Some(rel) = text[from..].find(PEM_BEGIN) {
        let start = from + rel;
        let header_end = match text[start..].find('\n') {
            Some(n) => start + n,
            None => text.len(),
        };
        if !text[start..header_end].contains("PRIVATE KEY-----") {
            from = start + PEM_BEGIN.len();
            continue;
        }
        let end = match text[header_end..].find(PEM_END) {
            Some(n) => {
                let close = header_end + n + PEM_END.len();
                match text[close..].find("-----") {
                    Some(m) => close + m + 5,
                    None => text.len(),
                }
            }
            // Sin cierre (p. ej. un diff recortado): hasta el final.
            None => text.len(),
        };
        spans.push((start, end));
        from = end;
    }
}

/// `nombre_sospechoso = "literal"` (también `:`, `:=`, `=>`). Redacta solo
/// el contenido del literal.
fn assignments(text: &str, spans: &mut Vec<(usize, usize)>) {
    let mut line_start = 0;
    for line in text.split_inclusive('\n') {
        if line.contains(['=', ':']) {
            assignment_in_line(line, line_start, spans);
        }
        line_start += line.len();
    }
}

fn assignment_in_line(line: &str, offset: usize, spans: &mut Vec<(usize, usize)>) {
    let lower = line.to_ascii_lowercase();
    let b = line.as_bytes();
    for name in SUSPICIOUS {
        let mut from = 0;
        while let Some(rel) = lower[from..].find(name) {
            let mut i = from + rel + name.len();
            from = i;
            // Resto del identificador y comillas de la clave (`"token": …`).
            while i < b.len() && (alnum_dash_under(b[i]) || b[i] == b'"' || b[i] == b'\'') {
                i += 1;
            }
            while i < b.len() && b[i] == b' ' {
                i += 1;
            }
            let op = match b.get(i..i + 2) {
                Some(b":=") | Some(b"=>") => 2,
                _ if matches!(b.get(i), Some(b'=') | Some(b':')) => 1,
                _ => continue,
            };
            i += op;
            while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
                i += 1;
            }
            let Some(&quote) = b.get(i).filter(|&&c| c == b'"' || c == b'\'') else {
                continue;
            };
            let start = i + 1;
            let Some(len) = b[start..].iter().position(|&c| c == quote) else {
                continue;
            };
            let literal = &b[start..start + len];
            if literal.len() >= MIN_LITERAL && !literal.iter().any(|c| c.is_ascii_whitespace()) {
                spans.push((offset + start, offset + start + len));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sin_secretos_no_copia() {
        let t = "fn main() { let x = 1; }\n";
        assert!(matches!(redact(t), Cow::Borrowed(_)));
    }

    #[test]
    fn tokens_con_prefijo_conocido() {
        for secret in [
            "AKIAIOSFODNN7EXAMPLE",
            "ghp_0123456789abcdefghijABCDEFGHIJ0123",
            "github_pat_11ABCDEFG0123456789_abcdefghijklmnop",
            "sk-ant-api03-abcdefghijklmnopqrstuvwxyz012345",
            "sk-proj-abcdefghijklmnopqrstuvwx",
            "xoxb-123456789012-abcdefghij",
            "AIzaSyA1234567890abcdefghijklmnopqrstuv",
            "glpat-abcdefghij0123456789",
        ] {
            let line = format!("+  let k = {secret}; // fin\n");
            let r = redact(&line);
            assert!(!r.contains(secret), "{secret} → {r}");
            assert!(r.contains(REDACTED));
            assert!(r.ends_with("; // fin\n"), "{r}");
        }
    }

    #[test]
    fn respeta_el_borde_de_palabra_y_el_largo() {
        // Dentro de otra palabra o demasiado corto: no es un token.
        for t in ["mask-abcdefghijklmnopqrstuvwxyz", "sk-corto", "AKIA123"] {
            assert_eq!(redact(t), t);
        }
        // AWS exige 16 exactos.
        assert_eq!(redact("AKIAIOSFODNN7EXAMPLEXX"), "AKIAIOSFODNN7EXAMPLEXX");
    }

    #[test]
    fn bloque_pem_de_clave_privada() {
        let t = "antes\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk=\n-----END OPENSSH PRIVATE KEY-----\ndespués\n";
        assert_eq!(redact(t), format!("antes\n{REDACTED}\ndespués\n"));
        let cert = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
        assert_eq!(redact(cert), cert, "un certificado no es secreto");
        let cortado = "+-----BEGIN RSA PRIVATE KEY-----\n+MIIEow\n";
        assert_eq!(redact(cortado), format!("+{REDACTED}"));
    }

    #[test]
    fn asignaciones_a_nombres_sospechosos() {
        let casos = [
            (
                "DB_PASSWORD = \"hunter2hunter2\"\n",
                "DB_PASSWORD = \"[REDACTADO]\"\n",
            ),
            (
                "  \"api_key\": \"abcd1234efgh\",\n",
                "  \"api_key\": \"[REDACTADO]\",\n",
            ),
            ("secret := 'muysecreto'\n", "secret := '[REDACTADO]'\n"),
            ("token => \"abcdefgh\"", "token => \"[REDACTADO]\""),
        ];
        for (input, want) in casos {
            assert_eq!(redact(input), want);
        }
        // Literal corto, con espacios o nombre inocente: se deja.
        for t in [
            "password = \"x\"",
            "token = \"no es un secreto\"",
            "name = \"abcdefghijk\"",
            "let token = leer();",
        ] {
            assert_eq!(redact(t), t);
        }
    }

    #[test]
    fn varios_en_un_texto_y_utf8() {
        let t = "ñandú AKIAIOSFODNN7EXAMPLE y password=\"abcdefghi\" ✓\n";
        assert_eq!(
            redact(t),
            "ñandú [REDACTADO] y password=\"[REDACTADO]\" ✓\n"
        );
    }
}
