//! Plantilla de ramas, commits y PR (ADR-0015).
//!
//! El harness rellena las variables deterministas (`user`, `type`, `issue`,
//! `slug`) y valida lo que redacta el modelo (`summary`, `scope`) antes del
//! push. Sin regex: una plantilla se compila a segmentos y se compara con
//! vuelta atrás, que con plantillas de pocos campos y títulos cortos es
//! inmediato.

use std::fmt;

/// Tipos por defecto (Conventional Commits).
pub const DEFAULT_TYPES: [&str; 8] = [
    "feat", "fix", "docs", "refactor", "perf", "test", "ci", "chore",
];
pub const DEFAULT_BRANCH: &str = "{user}/{type}/{issue}-{slug}";
pub const DEFAULT_TITLE: &str = "{type}({scope}): {summary} (#{issue})";
pub const DEFAULT_PR_BODY: &str =
    "Closes #{issue}\n\n## Qué cambia\n\n## Criterios de aceptación → tests\n\n## Validación\n";
/// Largo máximo de `{slug}`.
pub const MAX_SLUG: usize = 40;
/// Largo máximo de lo que se valida (rama o título): más es otra cosa.
const MAX_VALUE: usize = 256;

/// Qué hace el harness cuando algo no cumple la plantilla.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Enforce {
    /// No deja pasar: le devuelve al modelo qué falla.
    #[default]
    Block,
    /// Avisa y sigue.
    Warn,
}

impl Enforce {
    pub fn parse(v: &str) -> Option<Self> {
        match v {
            "block" => Some(Self::Block),
            "warn" => Some(Self::Warn),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Warn => "warn",
        }
    }
}

/// Variables de una plantilla.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Var {
    User,
    Type,
    Issue,
    Slug,
    Scope,
    Summary,
}

impl Var {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "user" => Self::User,
            "type" => Self::Type,
            "issue" => Self::Issue,
            "slug" => Self::Slug,
            "scope" => Self::Scope,
            "summary" => Self::Summary,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Type => "type",
            Self::Issue => "issue",
            Self::Slug => "slug",
            Self::Scope => "scope",
            Self::Summary => "summary",
        }
    }

    /// Si `c` puede ir en el valor (la forma; el contenido se valida aparte).
    fn accepts(self, c: char) -> bool {
        match self {
            Self::User => c.is_ascii_alphanumeric() || c == '-',
            Self::Type => c.is_ascii_lowercase(),
            Self::Issue => c.is_ascii_digit(),
            Self::Slug => c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-',
            Self::Scope => {
                c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ',' | ' ')
            }
            Self::Summary => c != '\n' && c != '\r',
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Seg {
    Lit(String),
    Var(Var),
    /// `({scope})` o ` (#{issue})`: desaparece entero si la variable falta.
    Opt {
        prefix: String,
        var: Var,
        suffix: String,
    },
}

/// Error al leer una plantilla.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error("variable desconocida {{{0}}} (valen: user, type, issue, slug, scope, summary)")]
    UnknownVar(String),
    #[error("llave sin cerrar en la plantilla")]
    Unclosed,
    #[error("{{{0}}} no puede ir en {1}")]
    NotAllowed(&'static str, &'static str),
    #[error("dos variables seguidas sin texto entre ellas ({{{0}}}{{{1}}})")]
    Adjacent(&'static str, &'static str),
    #[error("la plantilla está vacía")]
    Empty,
    #[error("falta el valor de {{{0}}}")]
    Missing(&'static str),
}

/// Una plantilla compilada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    source: String,
    segs: Vec<Seg>,
}

impl fmt::Display for Template {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.source)
    }
}

impl Template {
    pub fn parse(source: &str) -> Result<Self, TemplateError> {
        if source.trim().is_empty() {
            return Err(TemplateError::Empty);
        }
        let mut raw: Vec<Seg> = Vec::new();
        let mut rest = source;
        while let Some(open) = rest.find('{') {
            if open > 0 {
                raw.push(Seg::Lit(rest[..open].to_owned()));
            }
            let after = &rest[open + 1..];
            let close = after.find('}').ok_or(TemplateError::Unclosed)?;
            let name = &after[..close];
            let var = Var::parse(name).ok_or_else(|| TemplateError::UnknownVar(name.to_owned()))?;
            if let Some(Seg::Var(prev)) = raw.last() {
                return Err(TemplateError::Adjacent(prev.name(), var.name()));
            }
            raw.push(Seg::Var(var));
            rest = &after[close + 1..];
        }
        if !rest.is_empty() {
            raw.push(Seg::Lit(rest.to_owned()));
        }
        Ok(Self {
            source: source.to_owned(),
            segs: group_optionals(raw),
        })
    }

    /// Las variables que usa, en orden.
    pub fn vars(&self) -> impl Iterator<Item = Var> + '_ {
        self.segs.iter().filter_map(|s| match s {
            Seg::Var(v) | Seg::Opt { var: v, .. } => Some(*v),
            Seg::Lit(_) => None,
        })
    }

    fn forbid(&self, var: Var, place: &'static str) -> Result<(), TemplateError> {
        if self.vars().any(|v| v == var) {
            return Err(TemplateError::NotAllowed(var.name(), place));
        }
        Ok(())
    }

    /// Rellena la plantilla. Las variables opcionales (`({scope})`,
    /// ` (#{issue})`) que faltan desaparecen con su paréntesis.
    pub fn render(&self, vars: &Vars) -> Result<String, TemplateError> {
        let mut out = String::with_capacity(self.source.len() + 32);
        for seg in &self.segs {
            match seg {
                Seg::Lit(l) => out.push_str(l),
                Seg::Var(v) => out.push_str(&vars.get(*v).ok_or(TemplateError::Missing(v.name()))?),
                Seg::Opt {
                    prefix,
                    var,
                    suffix,
                } => {
                    if let Some(value) = vars.get(*var).filter(|v| !v.is_empty()) {
                        out.push_str(prefix);
                        out.push_str(&value);
                        out.push_str(suffix);
                    }
                }
            }
        }
        Ok(out)
    }

    /// Separa `value` en las variables de la plantilla, solo por su forma.
    fn capture(&self, value: &str) -> Option<Captures> {
        let chars: Vec<char> = value.chars().collect();
        let mut caps = Captures::default();
        matches(&self.segs, &chars, 0, &mut caps).then_some(caps)
    }
}

/// Junta `(` / `(#` + `{scope}`/`{issue}` + `)` en un segmento opcional,
/// con el espacio de antes si lo hay.
fn group_optionals(raw: Vec<Seg>) -> Vec<Seg> {
    let mut out: Vec<Seg> = Vec::with_capacity(raw.len());
    let mut it = raw.into_iter().peekable();
    while let Some(seg) = it.next() {
        let Seg::Var(var @ (Var::Scope | Var::Issue)) = seg else {
            out.push(seg);
            continue;
        };
        let opener = if var == Var::Issue { "(#" } else { "(" };
        let after_ok = matches!(it.peek(), Some(Seg::Lit(l)) if l.starts_with(')'));
        let before = match out.last_mut() {
            Some(Seg::Lit(l)) if after_ok && l.ends_with(opener) => l,
            _ => {
                out.push(Seg::Var(var));
                continue;
            }
        };
        before.truncate(before.len() - opener.len());
        let mut prefix = opener.to_owned();
        if before.ends_with(' ') {
            before.pop();
            prefix.insert(0, ' ');
        }
        if before.is_empty() {
            out.pop();
        }
        out.push(Seg::Opt {
            prefix,
            var,
            suffix: ")".into(),
        });
        if let Some(Seg::Lit(after)) = it.next()
            && after.len() > 1
        {
            out.push(Seg::Lit(after[1..].to_owned()));
        }
    }
    out
}

#[derive(Debug, Default, Clone)]
struct Captures {
    vals: Vec<(Var, String)>,
}

impl Captures {
    fn get(&self, var: Var) -> Option<&str> {
        self.vals
            .iter()
            .find(|(v, _)| *v == var)
            .map(|(_, s)| s.as_str())
    }
}

fn matches(segs: &[Seg], s: &[char], i: usize, caps: &mut Captures) -> bool {
    let Some((seg, rest)) = segs.split_first() else {
        return i == s.len();
    };
    match seg {
        Seg::Lit(l) => {
            let l: Vec<char> = l.chars().collect();
            s.get(i..i + l.len()) == Some(&l[..]) && matches(rest, s, i + l.len(), caps)
        }
        Seg::Var(v) => var_at(*v, rest, s, i, caps),
        Seg::Opt {
            prefix,
            var,
            suffix,
        } => {
            let mut with = vec![
                Seg::Lit(prefix.clone()),
                Seg::Var(*var),
                Seg::Lit(suffix.clone()),
            ];
            with.extend_from_slice(rest);
            matches(&with, s, i, caps) || matches(rest, s, i, caps)
        }
    }
}

/// La variable `v` desde `i`: del valor más largo al más corto, salvo
/// `{summary}`, que va del más corto para no tragarse un ` (#N)` opcional.
fn var_at(v: Var, rest: &[Seg], s: &[char], i: usize, caps: &mut Captures) -> bool {
    let mut end = i;
    while end < s.len() && v.accepts(s[end]) {
        end += 1;
    }
    let ends: Box<dyn Iterator<Item = usize>> = if v == Var::Summary {
        Box::new(i + 1..=end)
    } else {
        Box::new((i + 1..=end).rev())
    };
    for j in ends {
        let mark = caps.vals.len();
        caps.vals.push((v, s[i..j].iter().collect()));
        if matches(rest, s, j, caps) {
            return true;
        }
        caps.vals.truncate(mark);
    }
    false
}

/// Valores de las variables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Vars {
    pub user: Option<String>,
    pub kind: Option<String>,
    pub issue: Option<u64>,
    pub slug: Option<String>,
    pub scope: Option<String>,
    pub summary: Option<String>,
}

impl Vars {
    fn get(&self, v: Var) -> Option<String> {
        match v {
            Var::User => self.user.clone(),
            Var::Type => self.kind.clone(),
            Var::Issue => self.issue.map(|n| n.to_string()),
            Var::Slug => self.slug.clone(),
            Var::Scope => self.scope.clone(),
            Var::Summary => self.summary.clone(),
        }
    }
}

/// `{slug}` desde el título de un issue: minúsculas, sin tildes, guiones
/// entre palabras y como mucho [`MAX_SLUG`] caracteres, cortando en un guion
/// si se puede.
pub fn slugify(title: &str) -> String {
    let mut s = String::with_capacity(title.len().min(MAX_SLUG * 2));
    for c in title.chars().flat_map(char::to_lowercase) {
        let c = fold(c);
        if c.is_ascii_alphanumeric() {
            s.push(c);
        } else if !s.is_empty() && !s.ends_with('-') {
            s.push('-');
        }
        if s.len() > MAX_SLUG {
            break;
        }
    }
    if s.len() > MAX_SLUG {
        let cut = s[..=MAX_SLUG]
            .rfind('-')
            .filter(|&p| p > 0)
            .unwrap_or(MAX_SLUG);
        s.truncate(cut);
    }
    while s.ends_with('-') {
        s.pop();
    }
    s
}

fn fold(c: char) -> char {
    match c {
        'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        _ => c,
    }
}

/// Qué es lo que se valida, para los mensajes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Branch,
    CommitTitle,
    PrTitle,
    PrBody,
}

impl Part {
    pub fn label(self) -> &'static str {
        match self {
            Self::Branch => "la rama",
            Self::CommitTitle => "el título del commit",
            Self::PrTitle => "el título del PR",
            Self::PrBody => "el cuerpo del PR",
        }
    }
}

/// Algo que no cumple la plantilla, dicho para que el modelo lo corrija.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub part: Part,
    pub message: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.part.label(), self.message)
    }
}

/// Lo que el harness ya sabe y el valor tiene que respetar.
#[derive(Debug, Clone, Copy, Default)]
pub struct Expected<'a> {
    pub user: Option<&'a str>,
    pub issue: Option<u64>,
}

/// Resultado de validar con `enforce` aplicado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    /// `enforce = "warn"`: sigue, pero se avisa.
    Warn(Vec<Violation>),
    /// `enforce = "block"`: no pasa.
    Block(Vec<Violation>),
}

impl Verdict {
    pub fn allows(&self) -> bool {
        !matches!(self, Self::Block(_))
    }
}

/// `[profile.git]` ya leído y validado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitProfile {
    pub enforce: Enforce,
    pub types: Vec<String>,
    pub branch: Template,
    pub commit_title: Template,
    pub pr_title: Template,
    /// Texto de la plantilla del cuerpo del PR.
    pub pr_body: String,
}

impl Default for GitProfile {
    fn default() -> Self {
        let t = |s: &str| {
            Template::parse(s).unwrap_or_else(|_| Template {
                source: s.to_owned(),
                segs: vec![Seg::Lit(s.to_owned())],
            })
        };
        Self {
            enforce: Enforce::Block,
            types: DEFAULT_TYPES.iter().map(|t| (*t).to_owned()).collect(),
            branch: t(DEFAULT_BRANCH),
            commit_title: t(DEFAULT_TITLE),
            pr_title: t(DEFAULT_TITLE),
            pr_body: DEFAULT_PR_BODY.to_owned(),
        }
    }
}

/// Error de un `[profile.git]`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProfileError {
    #[error("{field}: {source}")]
    Template {
        field: &'static str,
        source: TemplateError,
    },
    #[error("types: {0}")]
    Types(String),
}

impl GitProfile {
    pub fn new(
        enforce: Enforce,
        types: Vec<String>,
        branch: &str,
        commit_title: &str,
        pr_title: &str,
        pr_body: String,
    ) -> Result<Self, ProfileError> {
        if types.is_empty() {
            return Err(ProfileError::Types("hace falta al menos un tipo".into()));
        }
        if let Some(bad) = types
            .iter()
            .find(|t| t.is_empty() || !t.chars().all(|c| Var::Type.accepts(c)))
        {
            return Err(ProfileError::Types(format!(
                "{bad:?} no vale: solo letras minúsculas"
            )));
        }
        let field = |field: &'static str| move |source| ProfileError::Template { field, source };
        let branch_t = Template::parse(branch).map_err(field("branch"))?;
        branch_t
            .forbid(Var::Summary, "la rama")
            .and_then(|()| branch_t.forbid(Var::Scope, "la rama"))
            .map_err(field("branch"))?;
        let commit_title = Template::parse(commit_title).map_err(field("commit_title"))?;
        let pr_title = Template::parse(pr_title).map_err(field("pr_title"))?;
        if !pr_body.trim().is_empty() {
            Template::parse(&pr_body).map_err(field("pr_body"))?;
        }
        Ok(Self {
            enforce,
            types,
            branch: branch_t,
            commit_title,
            pr_title,
            pr_body,
        })
    }

    /// Nombre de la rama para un issue. El harness la crea con esto.
    pub fn branch_name(
        &self,
        user: &str,
        kind: &str,
        issue: u64,
        issue_title: &str,
    ) -> Result<String, TemplateError> {
        let mut slug = slugify(issue_title);
        if slug.is_empty() {
            slug = format!("issue-{issue}");
        }
        self.branch.render(&Vars {
            user: Some(user.to_owned()),
            kind: Some(kind.to_owned()),
            issue: Some(issue),
            slug: Some(slug),
            ..Vars::default()
        })
    }

    /// Cuerpo del PR por defecto, con `{issue}` relleno, para que el modelo
    /// complete las secciones.
    pub fn pr_body_for(&self, issue: Option<u64>) -> String {
        Template::parse(&self.pr_body)
            .and_then(|t| {
                t.render(&Vars {
                    issue,
                    ..Vars::default()
                })
            })
            .unwrap_or_else(|_| self.pr_body.clone())
    }

    fn template(&self, part: Part) -> &Template {
        match part {
            Part::Branch => &self.branch,
            Part::CommitTitle => &self.commit_title,
            Part::PrTitle | Part::PrBody => &self.pr_title,
        }
    }

    /// Qué no cumple `value` (rama o título). Vacío si cumple.
    pub fn violations(&self, part: Part, value: &str, expected: Expected<'_>) -> Vec<Violation> {
        if part == Part::PrBody {
            return self.body_violations(value, expected);
        }
        let template = self.template(part);
        let v = |message: String| Violation { part, message };
        if value.chars().count() > MAX_VALUE {
            return vec![v(format!("pasa de {MAX_VALUE} caracteres"))];
        }
        let Some(caps) = template.capture(value) else {
            return vec![v(format!(
                "`{value}` no tiene la forma `{template}`{}",
                self.example(part, expected)
                    .map(|e| format!(" (por ejemplo `{e}`)"))
                    .unwrap_or_default()
            ))];
        };
        let mut out = Vec::new();
        if let Some(t) = caps.get(Var::Type)
            && !self.types.iter().any(|x| x == t)
        {
            out.push(v(format!(
                "el tipo `{t}` no está en la lista ({})",
                self.types.join(", ")
            )));
        }
        if let Some(s) = caps.get(Var::Slug) {
            if s.chars().count() > MAX_SLUG {
                out.push(v(format!("el slug `{s}` pasa de {MAX_SLUG} caracteres")));
            }
            if s.starts_with('-') || s.ends_with('-') || s.contains("--") {
                out.push(v(format!("el slug `{s}` tiene guiones de sobra")));
            }
        }
        match (expected.issue, caps.get(Var::Issue)) {
            (Some(want), Some(got)) if got != want.to_string() => {
                out.push(v(format!("el issue es #{want}, no #{got}")));
            }
            // El resumen se tragó un ` (#N)` opcional que no es el issue.
            (Some(want), None) if template.vars().any(|x| x == Var::Issue) => {
                out.push(v(format!("falta el issue #{want} al final")));
            }
            _ => {}
        }
        if let (Some(want), Some(got)) = (expected.user, caps.get(Var::User))
            && got != want
        {
            out.push(v(format!("el usuario es `{want}`, no `{got}`")));
        }
        if let Some(s) = caps.get(Var::Summary)
            && (s.trim() != s || s.ends_with('.'))
        {
            out.push(v(
                "el resumen no lleva espacios en los extremos ni punto final".into(),
            ));
        }
        if part == Part::Branch
            && (value.contains("..") || value.ends_with(".lock") || value.ends_with('/'))
        {
            out.push(v(format!(
                "`{value}` no es un nombre de rama válido para git"
            )));
        }
        out
    }

    /// El cuerpo tiene que traer las líneas fijas de la plantilla (los
    /// títulos `##` y el `Closes #N`).
    fn body_violations(&self, body: &str, expected: Expected<'_>) -> Vec<Violation> {
        let template = self.pr_body_for(expected.issue);
        let lines: Vec<&str> = body.lines().map(str::trim_end).collect();
        template
            .lines()
            .map(str::trim_end)
            .filter(|l| l.starts_with('#') || l.starts_with("Closes "))
            .filter(|l| expected.issue.is_some() || !l.contains("{issue}"))
            .filter(|l| !lines.contains(l))
            .map(|l| Violation {
                part: Part::PrBody,
                message: format!("falta la línea `{l}`"),
            })
            .collect()
    }

    /// Un valor de ejemplo que cumple, para los mensajes.
    fn example(&self, part: Part, expected: Expected<'_>) -> Option<String> {
        let vars = Vars {
            user: Some(expected.user.unwrap_or("usuario").to_owned()),
            kind: self.types.first().cloned(),
            issue: Some(expected.issue.unwrap_or(1)),
            slug: Some("descripcion-corta".into()),
            scope: Some("modulo".into()),
            summary: Some("qué cambia".into()),
        };
        self.template(part).render(&vars).ok()
    }

    /// Valida lo que va a salir en un push: la rama, los títulos de los
    /// commits y, si hay, el título y el cuerpo del PR; y aplica `enforce`.
    pub fn check_push(
        &self,
        branch: &str,
        commit_titles: &[&str],
        pr: Option<(&str, &str)>,
        expected: Expected<'_>,
    ) -> Verdict {
        let mut all = self.violations(Part::Branch, branch, expected);
        for t in commit_titles {
            all.extend(self.violations(Part::CommitTitle, t, expected));
        }
        if let Some((title, body)) = pr {
            all.extend(self.violations(Part::PrTitle, title, expected));
            all.extend(self.violations(Part::PrBody, body, expected));
        }
        match (all.is_empty(), self.enforce) {
            (true, _) => Verdict::Ok,
            (false, Enforce::Warn) => Verdict::Warn(all),
            (false, Enforce::Block) => Verdict::Block(all),
        }
    }
}

/// Una convención lista para elegir sin escribir nada (ADR-0015).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    pub branch: &'static str,
    pub commit_title: &'static str,
    pub pr_title: &'static str,
}

/// Las plantillas listas. La primera es la de merlin (la de fábrica).
pub const PRESETS: &[Preset] = &[
    Preset {
        id: "merlin",
        name: "usuario/tipo/issue + Conventional Commits",
        about: "la de merlin: quién, qué tipo de cambio y el issue en la rama; tipo, alcance e issue en los títulos",
        branch: DEFAULT_BRANCH,
        commit_title: DEFAULT_TITLE,
        pr_title: DEFAULT_TITLE,
    },
    Preset {
        id: "conventional",
        name: "Conventional Commits sin usuario",
        about: "rama tipo/issue-descripción; títulos `tipo(alcance): resumen`, el issue va en el cuerpo",
        branch: "{type}/{issue}-{slug}",
        commit_title: "{type}({scope}): {summary}",
        pr_title: "{type}({scope}): {summary} (#{issue})",
    },
    Preset {
        id: "simple",
        name: "issue y resumen, sin tipos",
        about: "rama issue-descripción; títulos con el resumen y el issue al final",
        branch: "{issue}-{slug}",
        commit_title: "{summary} (#{issue})",
        pr_title: "{summary} (#{issue})",
    },
];

/// Cómo quedan rama y títulos para un issue de ejemplo, para verlo antes
/// de guardar una convención.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Example {
    pub branch: String,
    pub commit_title: String,
    pub pr_title: String,
}

impl Preset {
    pub fn by_id(id: &str) -> Option<&'static Preset> {
        PRESETS.iter().find(|p| p.id == id)
    }

    /// El perfil de esta plantilla, con los tipos y el cuerpo de PR de
    /// fábrica.
    pub fn profile(&self) -> Result<GitProfile, ProfileError> {
        GitProfile::new(
            Enforce::Block,
            DEFAULT_TYPES.iter().map(|t| (*t).to_owned()).collect(),
            self.branch,
            self.commit_title,
            self.pr_title,
            DEFAULT_PR_BODY.to_owned(),
        )
    }
}

impl GitProfile {
    /// Rama y títulos para el issue `issue` de título `title`, con el
    /// primer tipo de la lista, alcance `scope` y un resumen de muestra.
    pub fn example_for(
        &self,
        user: &str,
        issue: u64,
        title: &str,
        scope: &str,
    ) -> Result<Example, TemplateError> {
        let kind = self.types.first().cloned().unwrap_or_default();
        let branch = self.branch_name(user, &kind, issue, title)?;
        let vars = Vars {
            user: Some(user.to_owned()),
            kind: Some(kind),
            issue: Some(issue),
            slug: Some(slugify(title)),
            scope: Some(scope.to_owned()),
            summary: Some(summary_of(title)),
        };
        Ok(Example {
            branch,
            commit_title: self.commit_title.render(&vars)?,
            pr_title: self.pr_title.render(&vars)?,
        })
    }
}

/// Un resumen de muestra a partir del título del issue: en minúscula y sin
/// el prefijo de tipo de HU («HU: »).
fn summary_of(title: &str) -> String {
    let t = title
        .split_once(": ")
        .filter(|(head, _)| head.len() <= 12)
        .map_or(title, |(_, rest)| rest)
        .trim()
        .trim_end_matches('.');
    let mut c = t.chars();
    c.next()
        .map(|f| f.to_lowercase().chain(c).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn las_plantillas_listas_son_validas_y_dan_su_ejemplo() {
        for p in PRESETS {
            let prof = p.profile().unwrap_or_else(|e| panic!("{}: {e}", p.id));
            let ex = prof
                .example_for(
                    "fabio",
                    63,
                    "HU: configurar el perfil sin editar merlin.toml",
                    "tui",
                )
                .unwrap_or_else(|e| panic!("{}: {e}", p.id));
            // Lo que muestra el ejemplo lo acepta el validador.
            let expected = Expected {
                issue: Some(63),
                user: Some("fabio"),
            };
            assert!(
                prof.violations(Part::Branch, &ex.branch, expected)
                    .is_empty(),
                "{}: {ex:?}",
                p.id
            );
            assert!(
                prof.violations(Part::PrTitle, &ex.pr_title, expected)
                    .is_empty(),
                "{}: {ex:?}",
                p.id
            );
        }
        let ex = PRESETS[0].profile().ok().and_then(|p| {
            p.example_for("fabio", 63, "HU: configurar el perfil", "tui")
                .ok()
        });
        assert_eq!(
            ex,
            Some(Example {
                branch: "fabio/feat/63-hu-configurar-el-perfil".into(),
                commit_title: "feat(tui): configurar el perfil (#63)".into(),
                pr_title: "feat(tui): configurar el perfil (#63)".into(),
            })
        );
        assert_eq!(PRESETS[0].branch, GitProfile::default().branch.to_string());
        assert!(Preset::by_id("simple").is_some() && Preset::by_id("nada").is_none());
    }

    fn exp(issue: u64) -> Expected<'static> {
        Expected {
            user: Some("victorfrl"),
            issue: Some(issue),
        }
    }

    #[test]
    fn plantilla_por_defecto_rama_y_titulos() {
        let p = GitProfile::default();
        let b = p
            .branch_name(
                "victorfrl",
                "feat",
                62,
                "HU: ramas, commits y PR siguen la plantilla",
            )
            .expect("rama");
        assert_eq!(b, "victorfrl/feat/62-hu-ramas-commits-y-pr-siguen-la");
        assert!(p.violations(Part::Branch, &b, exp(62)).is_empty());

        let t = "feat(git): plantilla de ramas (#62)";
        assert!(p.violations(Part::CommitTitle, t, exp(62)).is_empty());
        // Sin scope también cumple: el paréntesis es opcional.
        assert!(
            p.violations(Part::PrTitle, "fix: arregla x (#62)", exp(62))
                .is_empty()
        );
        assert_eq!(
            p.commit_title
                .render(&Vars {
                    kind: Some("fix".into()),
                    summary: Some("arregla x".into()),
                    ..Vars::default()
                })
                .expect("sin scope ni issue"),
            "fix: arregla x"
        );
    }

    #[test]
    fn tipo_fuera_de_la_lista_no_cumple() {
        let p = GitProfile::default();
        let v = p.violations(Part::CommitTitle, "feature(git): x (#62)", exp(62));
        assert_eq!(v.len(), 1, "{v:?}");
        assert!(v[0].message.contains("feature"), "{}", v[0]);
        let v = p.violations(Part::Branch, "victorfrl/wip/62-x", exp(62));
        assert!(v[0].message.contains("wip"), "{v:?}");
    }

    #[test]
    fn slug_de_mas_de_40_no_cumple() {
        let p = GitProfile::default();
        let largo = "victorfrl/feat/62-una-descripcion-larguisima-que-no-cabe-en-cuarenta";
        let v = p.violations(Part::Branch, largo, exp(62));
        assert!(v.iter().any(|x| x.message.contains("40")), "{v:?}");
    }

    #[test]
    fn issue_y_usuario_los_fija_el_harness() {
        let p = GitProfile::default();
        let v = p.violations(Part::Branch, "otro/feat/61-x", exp(62));
        assert_eq!(v.len(), 2, "{v:?}");
        let v = p.violations(Part::CommitTitle, "feat: x (#7)", exp(62));
        assert!(v[0].message.contains("#62"), "{v:?}");
    }

    #[test]
    fn forma_distinta_explica_con_un_ejemplo() {
        let p = GitProfile::default();
        let v = p.violations(Part::CommitTitle, "Agrega la plantilla", exp(62));
        assert_eq!(v.len(), 1);
        assert!(
            v[0].message.contains("feat(modulo): qué cambia (#62)"),
            "{}",
            v[0]
        );
    }

    #[test]
    fn slugify_tildes_simbolos_y_corte() {
        assert_eq!(
            slugify("Sesión desde un issue: ¡ya!"),
            "sesion-desde-un-issue-ya"
        );
        assert_eq!(slugify("  --  "), "");
        let s = slugify("palabra ".repeat(20).as_str());
        assert!(s.len() <= MAX_SLUG && !s.ends_with('-'), "{s}");
        assert_eq!(s, "palabra-palabra-palabra-palabra-palabra");
        let s = slugify(&"a".repeat(80));
        assert_eq!(s.len(), MAX_SLUG);
    }

    #[test]
    fn plantilla_propia_del_equipo() {
        let p = GitProfile::new(
            Enforce::Warn,
            vec!["feature".into(), "bugfix".into()],
            "{type}/PROJ-{issue}-{slug}",
            "[PROJ-{issue}] {summary}",
            "[PROJ-{issue}] {summary}",
            "## Resumen\n".into(),
        )
        .expect("perfil");
        let b = p
            .branch_name("x", "feature", 12, "Login con SSO")
            .expect("rama");
        assert_eq!(b, "feature/PROJ-12-login-con-sso");
        assert!(
            p.violations(Part::CommitTitle, "[PROJ-12] login con SSO", exp(12))
                .is_empty()
        );
        let v = p.check_push(&b, &["feat: x"], None, exp(12));
        assert!(matches!(&v, Verdict::Warn(x) if x.len() == 1), "{v:?}");
        assert!(v.allows());
    }

    #[test]
    fn block_no_deja_pasar_y_dice_que_falla() {
        let p = GitProfile::default();
        let ok = p.check_push(
            "victorfrl/feat/62-x",
            &["feat(git): x (#62)"],
            Some(("feat(git): x (#62)", &p.pr_body_for(Some(62)))),
            exp(62),
        );
        assert_eq!(ok, Verdict::Ok);
        let v = p.check_push(
            "victorfrl/feat/62-x",
            &["arreglos"],
            Some(("feat(git): x (#62)", "nada")),
            exp(62),
        );
        assert!(!v.allows());
        let Verdict::Block(v) = v else {
            return;
        };
        assert!(v.iter().any(|x| x.part == Part::CommitTitle));
        assert!(
            v.iter()
                .any(|x| x.part == Part::PrBody && x.message.contains("Closes #62")),
            "{v:?}"
        );
    }

    #[test]
    fn plantillas_invalidas() {
        assert_eq!(
            Template::parse("{user}/{tipo}").expect_err("desconocida"),
            TemplateError::UnknownVar("tipo".into())
        );
        assert_eq!(
            Template::parse("{user").expect_err("sin cerrar"),
            TemplateError::Unclosed
        );
        assert!(matches!(
            Template::parse("{type}{slug}"),
            Err(TemplateError::Adjacent("type", "slug"))
        ));
        let e = GitProfile::new(
            Enforce::Block,
            vec!["feat".into()],
            "{type}/{summary}",
            DEFAULT_TITLE,
            DEFAULT_TITLE,
            String::new(),
        )
        .expect_err("summary en la rama");
        assert!(e.to_string().starts_with("branch"), "{e}");
        assert!(
            GitProfile::new(
                Enforce::Block,
                vec![],
                DEFAULT_BRANCH,
                DEFAULT_TITLE,
                DEFAULT_TITLE,
                String::new()
            )
            .is_err()
        );
    }

    #[test]
    fn nombres_de_rama_que_git_rechaza() {
        let p = GitProfile::new(
            Enforce::Block,
            vec!["feat".into()],
            "{user}/{type}/{issue}",
            DEFAULT_TITLE,
            DEFAULT_TITLE,
            String::new(),
        )
        .expect("perfil");
        assert!(
            p.violations(Part::Branch, "a/feat/1", Expected::default())
                .is_empty()
        );
        assert!(
            !p.violations(Part::Branch, "a b/feat/1", Expected::default())
                .is_empty()
        );
    }

    /// `cargo test --release -p merlin-domain bench_ -- --ignored --nocapture`
    #[test]
    #[ignore = "medición"]
    #[allow(clippy::print_stdout)]
    fn bench_check_push() {
        let p = GitProfile::default();
        let body = p.pr_body_for(Some(62));
        let titles = ["feat(git): plantilla de ramas (#62)"; 20];
        let n = 10_000;
        let t = std::time::Instant::now();
        for _ in 0..n {
            let v = p.check_push(
                "victorfrl/feat/62-plantilla-de-ramas",
                &titles,
                Some(("feat(git): plantilla de ramas (#62)", &body)),
                exp(62),
            );
            assert_eq!(v, Verdict::Ok);
        }
        let per = t.elapsed() / n;
        println!("check_push con 20 commits: {per:?}");
        assert!(per < std::time::Duration::from_millis(1), "{per:?}");
    }
}
