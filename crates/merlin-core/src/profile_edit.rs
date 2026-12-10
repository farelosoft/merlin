//! Cambiar `[profile.git]` de `merlin.toml` sin que la persona edite el
//! archivo (ADR-0015, HU #63): una plantilla lista o una propuesta del
//! asistente se valida aquí y, con su confirmación, se guarda conservando
//! los comentarios y el resto de secciones.
//!
//! Lo escribe la interfaz (CLI o TUI) por pedido de la persona, nunca el
//! agente: `merlin.toml` es una ruta protegida en el sandbox (ADR-0004).

use crate::repo::{GitConfig, REPO_CONFIG, RepoConfigError, build_git};
use merlin_domain::git_template::{DEFAULT_TYPES, Enforce, GitProfile, Preset};
use std::path::{Path, PathBuf};

/// `[profile.git]` completo, tal como se guarda.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitSection {
    pub enforce: Enforce,
    pub types: Vec<String>,
    pub branch: String,
    pub commit_title: String,
    pub pr_title: String,
    /// Texto en línea o ruta a un `.md` del repo; `None`, el de fábrica.
    pub pr_body: Option<String>,
}

impl GitSection {
    pub fn from_preset(p: &Preset) -> Self {
        Self {
            enforce: Enforce::Block,
            types: DEFAULT_TYPES.iter().map(|t| (*t).to_owned()).collect(),
            branch: p.branch.to_owned(),
            commit_title: p.commit_title.to_owned(),
            pr_title: p.pr_title.to_owned(),
            pr_body: None,
        }
    }

    /// Una sección escrita como TOML: con o sin el encabezado
    /// `[profile.git]`, y aunque venga dentro de un bloque ```` ```toml ````
    /// (así la devuelve un modelo). Rechaza campos desconocidos y cualquier
    /// otra sección.
    pub fn parse(text: &str) -> Result<Self, String> {
        let body = fenced(text);
        let mut table: toml::Table =
            toml::from_str(body).map_err(|e| format!("no es TOML válido: {e}"))?;
        let git = match table.remove("profile") {
            Some(toml::Value::Table(mut profile)) => {
                let git = profile
                    .remove("git")
                    .ok_or("falta la sección [profile.git]")?;
                if let Some(other) = profile.keys().next().or(table.keys().next()) {
                    return Err(format!("solo se acepta [profile.git], no `{other}`"));
                }
                git
            }
            Some(_) => return Err("`profile` tiene que ser una sección".into()),
            None => toml::Value::Table(table),
        };
        let raw: GitConfig = git
            .try_into()
            .map_err(|e: toml::de::Error| format!("[profile.git]: {}", e.message()))?;
        let enforce = match raw.enforce.as_deref() {
            None => Enforce::default(),
            Some(e) => Enforce::parse(e)
                .ok_or_else(|| format!("enforce: {e:?} no vale; usa \"block\" o \"warn\""))?,
        };
        let defaults = Self::from_preset(&merlin_domain::git_template::PRESETS[0]);
        Ok(Self {
            enforce,
            types: raw.types.unwrap_or(defaults.types),
            branch: raw.branch.unwrap_or(defaults.branch),
            commit_title: raw.commit_title.unwrap_or(defaults.commit_title),
            pr_title: raw.pr_title.unwrap_or(defaults.pr_title),
            pr_body: raw.pr_body,
        })
    }

    /// El perfil validado (variables conocidas, tipos válidos, la plantilla
    /// del PR si es un archivo del repo). Es lo que se mira antes de guardar.
    pub fn profile(&self, workspace: &Path) -> Result<GitProfile, String> {
        let raw = GitConfig {
            enforce: Some(self.enforce.as_str().to_owned()),
            types: Some(self.types.clone()),
            branch: Some(self.branch.clone()),
            commit_title: Some(self.commit_title.clone()),
            pr_title: Some(self.pr_title.clone()),
            pr_body: self.pr_body.clone(),
        };
        build_git(raw, workspace, &workspace.join(REPO_CONFIG)).map_err(|e| match e {
            RepoConfigError::Invalid { message, .. } => message,
            other => other.to_string(),
        })
    }

    fn table(&self) -> toml_edit::Table {
        let mut t = toml_edit::Table::new();
        t["enforce"] = toml_edit::value(self.enforce.as_str());
        let mut types = toml_edit::Array::new();
        for ty in &self.types {
            types.push(ty.as_str());
        }
        t["types"] = toml_edit::value(types);
        t["branch"] = toml_edit::value(&self.branch);
        t["commit_title"] = toml_edit::value(&self.commit_title);
        t["pr_title"] = toml_edit::value(&self.pr_title);
        if let Some(body) = &self.pr_body {
            t["pr_body"] = toml_edit::value(body);
        }
        t
    }

    /// Cómo queda en el archivo, para mostrarlo antes de guardar.
    pub fn to_toml(&self) -> String {
        let mut doc = toml_edit::DocumentMut::new();
        let mut profile = toml_edit::Table::new();
        profile.set_implicit(true);
        profile.insert("git", toml_edit::Item::Table(self.table()));
        doc.insert("profile", toml_edit::Item::Table(profile));
        doc.to_string()
    }
}

/// Lo de adentro de un bloque ```` ``` ```` si hay uno; si no, todo.
fn fenced(text: &str) -> &str {
    let Some(start) = text.find("```") else {
        return text;
    };
    let after = &text[start + 3..];
    let after = after.split_once('\n').map_or(after, |(_, rest)| rest);
    after.find("```").map_or(after, |end| &after[..end])
}

/// Valida `section` y la guarda en el `merlin.toml` de `workspace` (lo crea
/// si no existe), reemplazando solo `[profile.git]`. Escribe en un archivo
/// temporal y lo renombra: nunca queda a medias.
pub fn save_git(workspace: &Path, section: &GitSection) -> Result<PathBuf, RepoConfigError> {
    let path = workspace.join(REPO_CONFIG);
    let invalid = |message: String| RepoConfigError::Invalid {
        path: path.clone(),
        message,
    };
    section
        .profile(workspace)
        .map_err(|m| invalid(format!("[profile.git] {m}")))?;
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(source) => return Err(RepoConfigError::Read { path, source }),
    };
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| invalid(format!("{e}")))?;
    let profile = doc
        .entry("profile")
        .or_insert_with(|| {
            let mut t = toml_edit::Table::new();
            t.set_implicit(true);
            toml_edit::Item::Table(t)
        })
        .as_table_mut()
        .ok_or_else(|| invalid("`profile` no es una sección".into()))?;
    // Los comentarios de encima de la sección vieja se conservan.
    let decor = profile
        .get("git")
        .and_then(toml_edit::Item::as_table)
        .map(|t| t.decor().clone());
    let mut table = section.table();
    if let Some(d) = decor {
        *table.decor_mut() = d;
    }
    profile.insert("git", toml_edit::Item::Table(table));
    let out = doc.to_string();
    let tmp = path.with_extension("toml.tmp");
    let write = |p: &Path, s: &str| std::fs::write(p, s);
    write(&tmp, &out)
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|source| RepoConfigError::Read {
            path: path.clone(),
            source,
        })?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_domain::git_template::PRESETS;

    #[test]
    fn guarda_solo_la_seccion_y_conserva_lo_demas() {
        let dir = tempfile::tempdir().expect("tmp");
        let before = "# Configuración del equipo\n[context]\nwork_window = 128000 # el límite\n\n# nuestra convención vieja\n[profile.git]\nbranch = \"{issue}-{slug}\"\n\n[permissions]\n# nada\n";
        std::fs::write(dir.path().join(REPO_CONFIG), before).expect("escribir");
        let section = GitSection::from_preset(&PRESETS[1]);
        save_git(dir.path(), &section).expect("guardar");
        let after = std::fs::read_to_string(dir.path().join(REPO_CONFIG)).expect("leer");
        assert!(
            after.starts_with(
                "# Configuración del equipo\n[context]\nwork_window = 128000 # el límite\n"
            ),
            "{after}"
        );
        assert!(
            after.contains("# nuestra convención vieja\n[profile.git]\n"),
            "{after}"
        );
        assert!(
            after.contains("branch = \"{type}/{issue}-{slug}\""),
            "{after}"
        );
        assert!(after.contains("[permissions]\n# nada"), "{after}");
        // Y se lee como lo que se eligió.
        let prof = crate::git_profile(dir.path(), None).expect("perfil");
        assert_eq!(prof.branch.to_string(), PRESETS[1].branch);
        assert_eq!(
            crate::repo_work_window(dir.path()).expect("ventana"),
            Some(128_000)
        );
    }

    #[test]
    fn sin_archivo_lo_crea() {
        let dir = tempfile::tempdir().expect("tmp");
        let path = save_git(dir.path(), &GitSection::from_preset(&PRESETS[2])).expect("guardar");
        let text = std::fs::read_to_string(path).expect("leer");
        assert!(text.starts_with("[profile.git]\n"), "{text}");
        assert!(!dir.path().join("merlin.toml.tmp").exists());
    }

    #[test]
    fn lee_propuestas_con_o_sin_encabezado_y_en_bloque() {
        let p = GitSection::parse(
            "Aquí va:\n```toml\n[profile.git]\nenforce = \"warn\"\nbranch = \"{type}/{issue}\"\n```\nListo.",
        )
        .expect("válida");
        assert_eq!(p.enforce, Enforce::Warn);
        assert_eq!(p.branch, "{type}/{issue}");
        assert_eq!(
            p.commit_title, PRESETS[0].commit_title,
            "lo que falta, de fábrica"
        );
        let p = GitSection::parse("branch = \"{issue}-{slug}\"").expect("sin encabezado");
        assert_eq!(p.branch, "{issue}-{slug}");
    }

    #[test]
    fn rechaza_lo_invalido_con_el_motivo() {
        let dir = tempfile::tempdir().expect("tmp");
        let bad = |t: &str| {
            GitSection::parse(t)
                .and_then(|s| s.profile(dir.path()).map(|_| s))
                .expect_err(t)
        };
        assert!(bad("enforce = \"a veces\"").contains("block"));
        assert!(bad("rama = \"x\"").contains("rama"), "campo desconocido");
        assert!(
            bad("branch = \"{jira}-{slug}\"").contains("jira"),
            "variable desconocida"
        );
        assert!(bad("[profile.git]\nbranch = \"x\"\n[permissions]\n").contains("permissions"));
        assert!(bad("no es toml").contains("TOML"));
        // Y no se guarda.
        let s = GitSection {
            branch: "{jira}".into(),
            ..GitSection::from_preset(&PRESETS[0])
        };
        assert!(save_git(dir.path(), &s).is_err());
        assert!(!dir.path().join(REPO_CONFIG).exists());
    }

    #[test]
    fn se_muestra_como_queda() {
        let t = GitSection::from_preset(&PRESETS[0]).to_toml();
        assert!(
            t.starts_with("[profile.git]\nenforce = \"block\"\ntypes = ["),
            "{t}"
        );
        assert_eq!(
            GitSection::parse(&t),
            Ok(GitSection::from_preset(&PRESETS[0]))
        );
    }
}
