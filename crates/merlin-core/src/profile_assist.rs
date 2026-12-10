//! El asistente de convenciones (ADR-0015, HU #63): la persona describe su
//! convención en lenguaje natural y el modelo propone `[profile.git]`. Lo
//! determinista lo hace el harness: valida la propuesta y, si no sirve, le
//! devuelve el motivo al modelo una vez. Nada se guarda aquí.

use crate::profile_edit::GitSection;
use merlin_ports::{Block, Content, Message, ModelPort, ModelRequest, Role};
use std::path::Path;

/// Intentos como mucho: la propuesta y una corrección.
const ATTEMPTS: usize = 2;

const SYSTEM: &str = r#"Eres el asistente de convenciones de git de merlin. La persona describe cómo nombra ramas, commits y PR en su proyecto; tú respondes SOLO con un bloque ```toml con la sección [profile.git], sin explicaciones.

Campos (todos opcionales; lo que no pongas queda de fábrica):
- enforce = "block" (no deja hacer push si no cumple) o "warn" (avisa y sigue)
- types = lista de tipos de cambio en minúsculas, p. ej. ["feat", "fix", "docs"]
- branch = plantilla del nombre de la rama
- commit_title = plantilla del título de cada commit
- pr_title = plantilla del título del PR

Variables (no hay otras; no inventes variables):
- {user}: el usuario de GitHub (solo en la rama)
- {type}: uno de types
- {issue}: el número del issue, sin #
- {slug}: el título del issue en minúsculas con guiones
- {scope}: el módulo o paquete tocado (no en la rama)
- {summary}: el resumen que redacta el agente (no en la rama)

Lo que no sea variable se escribe literal, p. ej. "(#{issue})" o "PROJ-". Si la persona pide algo que no se puede expresar con estas variables, acércate lo más posible."#;

/// La propuesta del modelo, ya validada, o por qué no se pudo.
pub async fn propose<M: ModelPort>(
    model: &M,
    model_id: &str,
    description: &str,
    workspace: &Path,
) -> Result<GitSection, String> {
    let mut req = ModelRequest {
        model: model_id.to_owned(),
        system: vec![Block {
            text: SYSTEM.to_owned(),
            cache: true,
        }],
        tools: Vec::new(),
        messages: vec![Message {
            role: Role::User,
            content: vec![Content::Text {
                text: description.to_owned(),
                signature: None,
            }],
        }],
        max_tokens: 2_048,
        thinking_tokens: None,
    };
    let mut why = String::new();
    for _ in 0..ATTEMPTS {
        let mut sink: Vec<String> = Vec::new();
        let resp = model
            .complete(&req, &mut sink)
            .await
            .map_err(|e| format!("el modelo no respondió: {e}"))?;
        let text: String = resp
            .content
            .iter()
            .filter_map(|c| match c {
                Content::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        match GitSection::parse(&text).and_then(|s| s.profile(workspace).map(|_| s)) {
            Ok(section) => return Ok(section),
            Err(e) => why = e,
        }
        req.messages.push(Message {
            role: Role::Assistant,
            content: vec![Content::Text {
                text,
                signature: None,
            }],
        });
        req.messages.push(Message {
            role: Role::User,
            content: vec![Content::Text {
                text: format!("No es válida: {why}. Corrígela y responde solo el bloque toml."),
                signature: None,
            }],
        });
    }
    Err(format!("el modelo no dio una propuesta válida: {why}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_domain::Usage;
    use merlin_ports::fakes::ScriptedModel;
    use merlin_ports::{ModelResponse, StopReason};

    fn answer(text: &str) -> Result<ModelResponse, merlin_ports::PortError> {
        Ok(ModelResponse {
            content: vec![Content::Text {
                text: text.into(),
                signature: None,
            }],
            stop: StopReason::EndTurn,
            usage: Usage::default(),
        })
    }

    #[test]
    fn propone_y_valida() {
        let dir = tempfile::tempdir().expect("tmp");
        let m = ScriptedModel::new([answer(
            "```toml\n[profile.git]\nbranch = \"PROJ-{issue}/{type}-{slug}\"\n```",
        )]);
        let s = pollster::block_on(propose(&m, "m", "rama con PROJ- y el tipo", dir.path()))
            .expect("propuesta");
        assert_eq!(s.branch, "PROJ-{issue}/{type}-{slug}");
        let req = &m.requests()[0];
        assert!(req.tools.is_empty(), "el asistente no tiene tools");
        assert!(req.system[0].text.contains("{slug}"));
    }

    #[test]
    fn una_propuesta_invalida_vuelve_al_modelo_con_el_motivo() {
        let dir = tempfile::tempdir().expect("tmp");
        let m = ScriptedModel::new([
            answer("```toml\nbranch = \"{jira}-{slug}\"\n```"),
            answer("```toml\nbranch = \"{issue}-{slug}\"\n```"),
        ]);
        let s = pollster::block_on(propose(&m, "m", "con jira", dir.path())).expect("corregida");
        assert_eq!(s.branch, "{issue}-{slug}");
        let fix = &m.requests()[1].messages[2];
        assert!(
            matches!(&fix.content[0], Content::Text { text, .. } if text.contains("jira")),
            "{fix:?}"
        );
    }

    #[test]
    fn si_no_corrige_dice_por_que() {
        let dir = tempfile::tempdir().expect("tmp");
        let m = ScriptedModel::new([answer("enforce = \"nunca\""), answer("enforce = \"nunca\"")]);
        let e = pollster::block_on(propose(&m, "m", "x", dir.path())).expect_err("inválida");
        assert!(e.contains("block"), "{e}");
    }
}
