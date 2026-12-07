//! Paquete de revisión: lo que Melba revisa, armado por el harness de forma
//! determinista a partir de un [`ChangeSnapshot`] (ADR-0018 §1 y §2).

use crate::diff::{self, FileStatus, Hunk};
use merlin_domain::redact;
use merlin_ports::{ArtifactId, ChangeBase, ChangeSnapshot, EmptyTreeReason, UntrackedFile};
use serde::{Deserialize, Serialize};
use std::fmt::{self, Write as _};

/// Fracción de la ventana de Melba que puede ocupar el diff entero (40 %).
const LARGE_PCT: u64 = 40;
/// Líneas de cada hunk que entran cuando el diff es grande.
const TRIMMED_HUNK_LINES: usize = 12;
/// Bytes que git mira para decidir si un archivo es binario.
const BINARY_SNIFF: usize = 8000;

/// Lockfiles: cambian mucho, no se revisan a mano.
const LOCKFILES: &[&str] = &[
    "Cargo.lock",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lock",
    "bun.lockb",
    "poetry.lock",
    "Pipfile.lock",
    "uv.lock",
    "pdm.lock",
    "Gemfile.lock",
    "composer.lock",
    "go.sum",
    "mix.lock",
    "pubspec.lock",
    "Podfile.lock",
    "packages.lock.json",
    "flake.lock",
    "gradle.lockfile",
    "Package.resolved",
];

/// Sufijos de archivos generados habituales (además de `linguist-generated`).
const GENERATED_SUFFIXES: &[&str] = &[
    ".min.js",
    ".min.css",
    ".js.map",
    ".css.map",
    ".pb.go",
    "_pb2.py",
    "_pb2.pyi",
    ".g.dart",
    ".freezed.dart",
    ".designer.cs",
];

/// Por qué un archivo cambiado no entra en la revisión.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OmitReason {
    Binary,
    Lockfile,
    Generated,
    /// Sin rastrear y más grande que el tope de lectura.
    TooBig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Omitted {
    pub path: String,
    pub reason: OmitReason,
}

/// Archivo que sí se revisa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub status: FileStatus,
    pub added: u32,
    pub removed: u32,
    /// Rangos del lado nuevo: un hallazgo es relevante si cae cerca de uno.
    pub hunks: Vec<Hunk>,
}

/// Huella del cambio revisado: si cambia, los hallazgos quedan desactualizados.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Fingerprint {
    /// Sha de `HEAD`; `None` si el repo no tiene commits.
    pub head: Option<String>,
    /// Hash del diff completo (antes de filtrar y redactar).
    pub diff_hash: String,
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let head = self
            .head
            .as_deref()
            .map_or("sin-commits", |h| &h[..h.len().min(12)]);
        write!(f, "{head}:{}", self.diff_hash)
    }
}

/// Opciones del armado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageOptions {
    /// Ventana de trabajo de Melba, en tokens.
    pub window_tokens: u32,
}

/// Lo que Melba revisa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewPackage {
    pub base: ChangeBase,
    pub fingerprint: Fingerprint,
    pub files: Vec<FileChange>,
    pub omitted: Vec<Omitted>,
    /// Diff de los archivos revisables, ya redactado.
    pub diff: String,
    /// El diff pasa el 40 % de la ventana: al modelo le llega la versión
    /// recortada y el completo va como artifact.
    pub large: bool,
    /// Handle del diff completo, si se guardó (solo cuando `large`).
    pub artifact: Option<ArtifactId>,
}

/// Resultado del armado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prepared {
    /// Nada que revisar (diff vacío o todo omitido): no se llama al modelo.
    NoChanges {
        omitted: Vec<Omitted>,
    },
    Ready(ReviewPackage),
}

impl ReviewPackage {
    /// Tokens estimados del diff (4 bytes por token, como el contexto v0).
    pub fn diff_tokens(&self) -> u64 {
        self.diff.len() as u64 / 4
    }

    pub fn lines_changed(&self) -> u64 {
        self.files
            .iter()
            .map(|f| u64::from(f.added) + u64::from(f.removed))
            .sum()
    }

    pub fn file(&self, path: &str) -> Option<&FileChange> {
        self.files.iter().find(|f| f.path == path)
    }

    pub fn is_omitted(&self, path: &str) -> bool {
        self.omitted.iter().any(|o| o.path == path)
    }

    /// Aviso para la persona antes de empezar, si lo hay: sin base, se revisa
    /// todo el repo como nuevo.
    pub fn warning(&self) -> Option<String> {
        let ChangeBase::EmptyTree { reason } = &self.base else {
            return None;
        };
        let why = match reason {
            EmptyTreeReason::NoCommits => "el repo no tiene commits",
            EmptyTreeReason::DetachedHead => "HEAD está desacoplado y no se pasó --base",
        };
        Some(format!(
            "Sin base ({why}): se revisa todo como nuevo, {} archivos y {} líneas.",
            self.files.len(),
            self.lines_changed()
        ))
    }

    /// El diff que entra en el contexto de Melba: completo o, si es grande,
    /// la lista de archivos con los hunks recortados y el handle del completo.
    pub fn context_diff(&self) -> String {
        if !self.large {
            return self.diff.clone();
        }
        let mut out = String::new();
        let _ = writeln!(
            out,
            "El diff es grande ({} tokens aprox.): van los primeros {TRIMMED_HUNK_LINES} renglones de cada hunk.",
            self.diff_tokens()
        );
        if let Some(id) = &self.artifact {
            let _ = writeln!(
                out,
                "Diff completo: artifact `{}`; léelo por tramos con artifact.read.",
                id.0
            );
        }
        out.push('\n');
        for sec in diff::parse(&self.diff) {
            trim_section(sec.text, &mut out);
        }
        out
    }
}

/// Encabezado completo y cada hunk hasta `TRIMMED_HUNK_LINES` renglones.
fn trim_section(text: &str, out: &mut String) {
    let mut in_hunk = 0usize;
    let mut skipped = 0usize;
    let flush = |skipped: &mut usize, out: &mut String| {
        if *skipped > 0 {
            let _ = writeln!(out, "… ({} renglones más)", *skipped);
            *skipped = 0;
        }
    };
    for line in text.split_inclusive('\n') {
        if line.starts_with("@@ ") {
            flush(&mut skipped, out);
            in_hunk = 1;
            out.push_str(line);
            continue;
        }
        if in_hunk == 0 {
            out.push_str(line);
        } else if in_hunk <= TRIMMED_HUNK_LINES {
            in_hunk += 1;
            out.push_str(line);
        } else {
            skipped += 1;
        }
    }
    flush(&mut skipped, out);
}

/// Arma el paquete. Puro: no lee disco ni llama a git.
pub fn build(snap: &ChangeSnapshot, opts: PackageOptions) -> Prepared {
    let mut files = Vec::new();
    let mut omitted = Vec::new();
    let mut diff = String::with_capacity(snap.diff.len());

    for sec in diff::parse(&snap.diff) {
        let reason = if sec.binary {
            Some(OmitReason::Binary)
        } else {
            omit_by_name(&sec.path, &snap.generated)
        };
        if let Some(reason) = reason {
            omitted.push(Omitted {
                path: sec.path,
                reason,
            });
            continue;
        }
        diff.push_str(sec.text);
        files.push(FileChange {
            path: sec.path,
            status: sec.status,
            added: sec.added,
            removed: sec.removed,
            hunks: sec.hunks,
        });
    }
    for f in &snap.untracked {
        match untracked_section(f, &snap.generated) {
            Ok((text, change)) => {
                diff.push_str(&text);
                files.push(change);
            }
            Err(reason) => omitted.push(Omitted {
                path: f.path.clone(),
                reason,
            }),
        }
    }

    let fingerprint = Fingerprint {
        head: snap.head.clone(),
        diff_hash: hash_snapshot(snap),
    };
    if files.is_empty() {
        return Prepared::NoChanges { omitted };
    }
    let diff = redact(&diff).into_owned();
    let budget = u64::from(opts.window_tokens) * LARGE_PCT / 100;
    let large = diff.len() as u64 / 4 > budget;
    Prepared::Ready(ReviewPackage {
        base: snap.base.clone(),
        fingerprint,
        files,
        omitted,
        diff,
        large,
        artifact: None,
    })
}

fn omit_by_name(path: &str, generated: &[String]) -> Option<OmitReason> {
    let name = path.rsplit('/').next().unwrap_or(path);
    if LOCKFILES.contains(&name) {
        return Some(OmitReason::Lockfile);
    }
    if generated.iter().any(|g| g == path) || GENERATED_SUFFIXES.iter().any(|s| name.ends_with(s)) {
        return Some(OmitReason::Generated);
    }
    None
}

/// Sección de diff de un archivo nuevo sin rastrear, como la escribiría git.
fn untracked_section(
    f: &UntrackedFile,
    generated: &[String],
) -> Result<(String, FileChange), OmitReason> {
    if let Some(r) = omit_by_name(&f.path, generated) {
        return Err(r);
    }
    let bytes = f.bytes.as_deref().ok_or(OmitReason::TooBig)?;
    if bytes[..bytes.len().min(BINARY_SNIFF)].contains(&0) {
        return Err(OmitReason::Binary);
    }
    let content = String::from_utf8_lossy(bytes);
    let lines = content.lines().count() as u32;
    let mut text = format!(
        "diff --git a/{p} b/{p}\nnew file mode 100644\n--- /dev/null\n+++ b/{p}\n",
        p = f.path
    );
    if lines > 0 {
        let _ = writeln!(text, "@@ -0,0 +1,{lines} @@");
        for l in content.lines() {
            text.push('+');
            text.push_str(l);
            text.push('\n');
        }
        if !content.ends_with('\n') {
            text.push_str("\\ No newline at end of file\n");
        }
    }
    let hunks = if lines > 0 {
        vec![Hunk { start: 1, lines }]
    } else {
        Vec::new()
    };
    Ok((
        text,
        FileChange {
            path: f.path.clone(),
            status: FileStatus::Added,
            added: lines,
            removed: 0,
            hunks,
        },
    ))
}

/// FNV-1a de 64 bits sobre el diff y los archivos sin rastrear. No es
/// criptográfico: solo detecta que el cambio es otro.
fn hash_snapshot(snap: &ChangeSnapshot) -> String {
    let mut h = Fnv::default();
    h.write(snap.diff.as_bytes());
    for f in &snap.untracked {
        h.write(&[0]);
        h.write(f.path.as_bytes());
        h.write(&[0]);
        h.write(&f.size.to_le_bytes());
        if let Some(b) = &f.bytes {
            h.write(b);
        }
    }
    format!("{:016x}", h.0)
}

struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv {
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_ports::fakes::FakeChangeSource;

    const OPTS: PackageOptions = PackageOptions {
        window_tokens: 200_000,
    };

    fn snap(diff: &str) -> ChangeSnapshot {
        FakeChangeSource::with_diff(diff).snapshot
    }

    fn modified(path: &str, body: &str) -> String {
        format!(
            "diff --git a/{path} b/{path}\nindex 1..2 100644\n--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n{body}"
        )
    }

    fn ready(p: Prepared) -> ReviewPackage {
        match p {
            Prepared::Ready(r) => Some(r),
            Prepared::NoChanges { .. } => None,
        }
        .expect("debía haber cambios")
    }

    #[test]
    fn diff_vacio_no_hay_cambios() {
        assert_eq!(
            build(&snap(""), OPTS),
            Prepared::NoChanges { omitted: vec![] }
        );
    }

    #[test]
    fn solo_omitidos_no_hay_cambios_pero_los_lista() {
        let d = format!(
            "{}diff --git a/logo.png b/logo.png\nBinary files a/logo.png and b/logo.png differ\n",
            modified("Cargo.lock", "-a\n+b\n")
        );
        let omitted = match build(&snap(&d), OPTS) {
            Prepared::NoChanges { omitted } => Some(omitted),
            Prepared::Ready(_) => None,
        }
        .expect("debía no haber cambios");
        let reasons: Vec<_> = omitted
            .iter()
            .map(|o| (o.path.as_str(), o.reason))
            .collect();
        assert_eq!(
            reasons,
            [
                ("Cargo.lock", OmitReason::Lockfile),
                ("logo.png", OmitReason::Binary)
            ]
        );
    }

    #[test]
    fn omite_lockfiles_generados_y_binarios_y_deja_el_resto() {
        let mut s = snap(&format!(
            "{}{}{}",
            modified("src/a.rs", "-x\n+y\n"),
            modified("web/package-lock.json", "-1\n+2\n"),
            modified("gen/api.rs", "-1\n+2\n"),
        ));
        s.generated = vec!["gen/api.rs".into()];
        s.untracked = vec![
            UntrackedFile {
                path: "dist/app.min.js".into(),
                size: 3,
                bytes: Some(b"x=1".to_vec()),
            },
            UntrackedFile {
                path: "blob.bin".into(),
                size: 3,
                bytes: Some(vec![1, 0, 2]),
            },
            UntrackedFile {
                path: "enorme.txt".into(),
                size: 9_000_000,
                bytes: None,
            },
            UntrackedFile {
                path: "src/nuevo.rs".into(),
                size: 10,
                bytes: Some(b"fn n() {}\nfin".to_vec()),
            },
        ];
        let p = ready(build(&s, OPTS));
        let files: Vec<_> = p.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(files, ["src/a.rs", "src/nuevo.rs"]);
        let om: Vec<_> = p
            .omitted
            .iter()
            .map(|o| (o.path.as_str(), o.reason))
            .collect();
        assert_eq!(
            om,
            [
                ("web/package-lock.json", OmitReason::Lockfile),
                ("gen/api.rs", OmitReason::Generated),
                ("dist/app.min.js", OmitReason::Generated),
                ("blob.bin", OmitReason::Binary),
                ("enorme.txt", OmitReason::TooBig),
            ]
        );
        assert!(
            !p.diff.contains("package-lock"),
            "lo omitido no entra al diff"
        );
        assert!(
            p.diff
                .contains("+++ b/src/nuevo.rs\n@@ -0,0 +1,2 @@\n+fn n() {}\n+fin\n\\ No newline")
        );
        let nuevo = p.file("src/nuevo.rs").expect("nuevo");
        assert_eq!(
            (nuevo.status.clone(), nuevo.hunks.clone()),
            (FileStatus::Added, vec![Hunk { start: 1, lines: 2 }])
        );
        assert!(p.is_omitted("blob.bin"));
        assert!(!p.large);
    }

    #[test]
    fn el_diff_se_redacta() {
        let p = ready(build(
            &snap(&modified(
                "conf.py",
                "-x\n+API_KEY = \"AKIAIOSFODNN7EXAMPLE\"\n",
            )),
            OPTS,
        ));
        assert!(!p.diff.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(p.diff.contains(merlin_domain::redact::REDACTED));
    }

    #[test]
    fn huella_cambia_con_el_diff_o_con_head() {
        let a = snap(&modified("a.rs", "-x\n+y\n"));
        let mut b = a.clone();
        b.diff.push_str("+z\n");
        let mut c = a.clone();
        c.head = Some("f".repeat(40));
        let fp = |s: &ChangeSnapshot| ready(build(s, OPTS)).fingerprint;
        assert_eq!(fp(&a), fp(&a.clone()), "determinista");
        assert_ne!(fp(&a).diff_hash, fp(&b).diff_hash);
        assert_ne!(fp(&a), fp(&c));
        assert_eq!(
            fp(&a).to_string(),
            format!("000000000000:{}", fp(&a).diff_hash)
        );
    }

    #[test]
    fn diff_grande_recorta_hunks_y_avisa_del_artifact() {
        let body: String = (0..400).map(|i| format!("+línea {i}\n")).collect();
        let s = snap(&modified("big.rs", &body));
        let mut p = ready(build(
            &s,
            PackageOptions {
                window_tokens: 2_000,
            },
        ));
        assert!(p.large, "{} tokens > 40 % de 2000", p.diff_tokens());
        p.artifact = Some(ArtifactId("art-1".into()));
        let ctx = p.context_diff();
        assert!(ctx.contains("artifact `art-1`"));
        assert!(ctx.contains("+++ b/big.rs"));
        assert!(ctx.contains("+línea 11\n") && !ctx.contains("+línea 12\n"));
        assert!(ctx.contains("… (388 renglones más)"));
        assert!(ctx.len() < p.diff.len() / 10);

        let small = ready(build(&s, OPTS));
        assert!(!small.large);
        assert_eq!(small.context_diff(), small.diff);
    }

    #[test]
    fn sin_base_avisa_el_tamano() {
        let mut s = snap(&modified("a.rs", "-x\n+y\n"));
        s.base = ChangeBase::EmptyTree {
            reason: EmptyTreeReason::NoCommits,
        };
        let p = ready(build(&s, OPTS));
        let w = p.warning().expect("aviso");
        assert!(
            w.contains("no tiene commits") && w.contains("1 archivos y 2 líneas"),
            "{w}"
        );
        assert_eq!(
            ready(build(&snap(&modified("a.rs", "+y\n")), OPTS)).warning(),
            None
        );
    }
}
