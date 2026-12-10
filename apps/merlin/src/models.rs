//! `merlin model [proveedor/modelo] [--refresh]`: lista los modelos de cada
//! proveedor o deja uno como el de las sesiones nuevas (ADR-0020,
//! enmienda 1). El catálogo lo guarda el daemon; listar no toca la red salvo
//! que tenga más de un día o se pida `--refresh`.

use crate::config;
use anyhow::{Result, bail};
use merlin_domain::settings::MODEL_DEFAULT;
use merlin_protocol::wire::{ClientMsg, ProviderModels, ServerMsg};
use std::io::Write;

/// `merlin model …`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelOpts {
    pub set: Option<String>,
    pub refresh: bool,
}

pub fn model(opts: ModelOpts) -> Result<()> {
    let home = config::merlin_dir()?;
    let mut client = merlin_client::connect_or_spawn(&home, &merlin_client::daemon_bin(), "cli")?;
    let (providers, default) = match client.request(&ClientMsg::ListModels {
        refresh: opts.refresh,
    })? {
        ServerMsg::Models { providers, default } => (providers, default),
        ServerMsg::Error { message } => bail!("{message}"),
        other => bail!("respuesta inesperada del daemon: {other:?}"),
    };
    let mut out = std::io::stdout().lock();
    let Some(spec) = opts.set else {
        write!(out, "{}", render(&providers, &default))?;
        return Ok(());
    };
    match client.request(&ClientMsg::SetConfig {
        key: MODEL_DEFAULT.into(),
        value: spec.clone(),
    })? {
        ServerMsg::Config { .. } => {}
        ServerMsg::Error { message } => bail!("{message}"),
        other => bail!("respuesta inesperada del daemon: {other:?}"),
    }
    writeln!(out, "modelo por defecto: {spec} (desde la próxima sesión)")?;
    if let Some(why) = doubt(&providers, &spec) {
        writeln!(out, "ojo: {why}")?;
    }
    Ok(())
}

/// Por qué `spec` podría no andar, según el catálogo.
fn doubt(providers: &[ProviderModels], spec: &str) -> Option<String> {
    let (provider, id) = spec.split_once('/')?;
    let p = providers.iter().find(|p| p.provider == provider)?;
    if let Some(problem) = &p.problem {
        return Some(format!("{provider}: {problem}"));
    }
    (!p.models.is_empty() && !p.models.iter().any(|m| m.id == id))
        .then(|| format!("{id} no está en el catálogo de {provider}"))
}

/// Un proveedor por bloque; cada modelo como `proveedor/modelo` para
/// copiarlo, con su ventana. `*` marca el modelo por defecto.
fn render(providers: &[ProviderModels], default: &str) -> String {
    let mut s = format!("modelo por defecto: {default}\n");
    let width = providers
        .iter()
        .flat_map(|p| {
            p.models
                .iter()
                .map(move |m| p.provider.len() + 1 + m.id.len())
        })
        .max()
        .unwrap_or(0);
    for p in providers {
        s.push('\n');
        s.push_str(&p.provider);
        if let Some(problem) = &p.problem {
            s.push_str(&format!("  ({})", first_line(problem)));
        }
        s.push('\n');
        if p.models.is_empty() && p.problem.is_none() {
            s.push_str("  sin modelos guardados (prueba con --refresh)\n");
        }
        for m in &p.models {
            let spec = format!("{}/{}", p.provider, m.id);
            let mark = if spec == default { '*' } else { ' ' };
            let ctx = m.ctx_window.map(window).unwrap_or_default();
            s.push_str(&format!("{mark} {spec:<width$}  {ctx:>5}\n"));
        }
    }
    s.push_str("\nelige uno con: merlin model <proveedor/modelo>\n");
    s
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or(s)
}

/// 131072 → «131K», 1048576 → «1M».
fn window(tokens: u32) -> String {
    if tokens >= 1_000_000 {
        format!("{}M", tokens / 1_000_000)
    } else {
        format!("{}K", tokens / 1_000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_protocol::wire::ModelEntry;

    fn catalog() -> Vec<ProviderModels> {
        let m = |id: &str, ctx| ModelEntry {
            id: id.into(),
            owner: None,
            ctx_window: Some(ctx),
        };
        vec![
            ProviderModels {
                provider: "groq".into(),
                models: vec![
                    m("openai/gpt-oss-120b", 131_072),
                    m("qwen/qwen3.8-27b", 131_072),
                ],
                fetched_at: Some(1),
                problem: None,
            },
            ProviderModels {
                provider: "openai".into(),
                models: vec![],
                fetched_at: None,
                problem: Some(
                    "no hay API key de openai: define OPENAI_API_KEY\n  security …".into(),
                ),
            },
        ]
    }

    #[test]
    fn lista_por_proveedor_y_marca_el_actual() {
        let s = render(&catalog(), "groq/openai/gpt-oss-120b");
        assert!(s.contains("* groq/openai/gpt-oss-120b   131K"), "{s}");
        assert!(s.contains("  groq/qwen/qwen3.8-27b"), "{s}");
        assert!(
            s.contains("openai  (no hay API key de openai: define OPENAI_API_KEY)"),
            "{s}"
        );
        assert!(
            !s.contains("security …"),
            "solo la primera línea del problema"
        );
    }

    #[test]
    fn avisa_si_el_elegido_no_esta() {
        let c = catalog();
        assert_eq!(doubt(&c, "groq/openai/gpt-oss-120b"), None);
        assert!(doubt(&c, "groq/llama-9").is_some_and(|d| d.contains("no está")));
        assert!(doubt(&c, "openai/gpt-5").is_some_and(|d| d.contains("API key")));
        assert_eq!(window(1_048_576), "1M");
    }
}
