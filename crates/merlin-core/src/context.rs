//! Context pack v0: bloques de sistema en orden estable (para que la caché del
//! proveedor sirva entre pasos y turnos): instrucciones base y luego la guía
//! del repo (`AGENTS.md`). Las tools van aparte y la conversación al final.

use merlin_ports::{Block, Content, Message, ModelRequest, Role};
use merlin_protocol::ContextParts;
use std::collections::HashMap;
use std::path::Path;

pub const AGENTS_FILE: &str = "AGENTS.md";
/// Una guía más larga se recorta: el resto se puede leer con `fs.read`.
pub const MAX_GUIDE_BYTES: usize = 32 * 1024;

const BASE: &str = "Eres merlin, un agente de código que trabaja dentro del repositorio del usuario.
- Workspace: {workspace}. Toda ruta que uses es relativa a él.
- Lee antes de editar. Para cambios puntuales usa fs.edit; fs.write solo para archivos nuevos o reescrituras completas.
- shell corre sin red; shell.net tiene red y siempre requiere aprobación del usuario.
- Si una salida llega recortada, sigue leyéndola con artifact.read usando el handle que aparece al final.
- Si una tool falla o el usuario la rechaza, ajusta el plan; no repitas la misma llamada.
- Responde en el idioma del usuario. Al terminar, resume en pocas líneas qué hiciste y qué cambió.";

/// `base`: instrucciones en lugar de las de merlin; `{workspace}` se
/// reemplaza igual.
pub fn system_blocks(workspace: &Path, base: Option<&str>) -> Vec<Block> {
    let mut blocks = vec![Block {
        text: base
            .unwrap_or(BASE)
            .replace("{workspace}", &workspace.display().to_string()),
        cache: false,
    }];
    if let Some(guide) = guide(workspace) {
        blocks.push(Block {
            text: guide,
            cache: false,
        });
    }
    // Todo lo anterior es estable durante la sesión: punto de corte de caché.
    if let Some(last) = blocks.last_mut() {
        last.cache = true;
    }
    blocks
}

/// Bytes de lo que se manda al modelo. Solo suma largos.
pub fn size(req: &ModelRequest) -> u64 {
    // Con `used` en 0, `parts` da bytes / 4 por parte.
    let p = parts(req, 0);
    (p.files + p.commands + p.instructions + p.conversation) * 4
}

/// Con qué sigue un turno al que se le limpió el contexto en la pausa: el
/// resumen de la tarea, lo que pidió la persona y lo último que dijo el
/// agente, que si no quedaría sin saber por dónde iba.
pub fn resume(brief: &str, prompt: &str, messages: &[Message]) -> String {
    let mut out = String::new();
    let mut add = |s: &str| {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(s);
    };
    if !brief.is_empty() {
        add(brief);
    }
    // El primer mensaje de una sesión desde un issue ya está en el resumen.
    let head = prompt.lines().next().unwrap_or_default();
    if !(head.starts_with(crate::issue::PROMPT_HEAD) && brief.contains(head)) {
        add(&format!("La persona pidió en este turno:\n{prompt}"));
    }
    let said = messages
        .iter()
        .rev()
        .filter(|m| m.role == Role::Assistant)
        .flat_map(|m| m.content.iter().rev())
        .find_map(|c| match c {
            Content::Text { text, .. } if !text.trim().is_empty() => Some(text.trim()),
            _ => None,
        });
    if let Some(said) = said {
        add(&format!("Lo último que dijiste:\n{said}"));
    }
    add(
        "El contexto se limpió a mitad del turno. Sigue desde el estado actual de los archivos: revisa qué está hecho y no lo repitas.",
    );
    out
}

/// Cuánto ocupa cada parte de `req`, repartiendo `used` (los tokens de
/// entrada que informó el modelo) según el tamaño de cada parte. Solo suma
/// largos: no recorre el texto.
pub fn parts(req: &ModelRequest, used: u64) -> ContextParts {
    let len = |s: &str| s.len() as u64;
    let mut instructions: u64 = req.system.iter().map(|b| len(&b.text)).sum();
    instructions += req
        .tools
        .iter()
        .map(|t| len(&t.name) + len(&t.description) + len(&t.input_schema_json))
        .sum::<u64>();
    let names: HashMap<&str, &str> = req
        .messages
        .iter()
        .flat_map(|m| m.content.iter())
        .filter_map(|c| match c {
            Content::ToolUse { id, name, .. } => Some((id.as_str(), name.as_str())),
            _ => None,
        })
        .collect();
    let (mut files, mut commands, mut conversation) = (0, 0, 0);
    for c in req.messages.iter().flat_map(|m| m.content.iter()) {
        match c {
            Content::ToolResult { id, content, .. } => {
                let n = len(content);
                match names.get(id.as_str()).copied().unwrap_or_default() {
                    "fs.read" | "grep" | "glob" | "artifact.read" => files += n,
                    t if t.starts_with("shell") => commands += n,
                    _ => conversation += n,
                }
            }
            Content::Text { text, .. } | Content::Thinking { text, .. } => {
                conversation += len(text)
            }
            Content::ToolUse {
                name, input_json, ..
            } => conversation += len(name) + len(input_json),
        }
    }
    let total = instructions + files + commands + conversation;
    if used == 0 || total == 0 {
        // Sin el dato del modelo, una estimación de 4 bytes por token.
        return ContextParts {
            files: files / 4,
            conversation: conversation / 4,
            commands: commands / 4,
            instructions: instructions / 4,
        };
    }
    let share = |n: u64| (u128::from(n) * u128::from(used) / u128::from(total)) as u64;
    let (files, commands, instructions) = (share(files), share(commands), share(instructions));
    ContextParts {
        files,
        commands,
        instructions,
        // Lo que queda del redondeo, a la conversación: la suma da `used`.
        conversation: used.saturating_sub(files + commands + instructions),
    }
}

fn guide(workspace: &Path) -> Option<String> {
    let bytes = std::fs::read(workspace.join(AGENTS_FILE)).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    if text.trim().is_empty() {
        return None;
    }
    let mut cut = text.len().min(MAX_GUIDE_BYTES);
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = format!("Guía del repositorio ({AGENTS_FILE}):\n\n{}", &text[..cut]);
    if cut < text.len() {
        out.push_str(&format!(
            "\n\n[… {AGENTS_FILE} sigue; léelo con fs.read si lo necesitas]"
        ));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_domain::PermissionClass;
    use merlin_ports::ToolSpec;

    #[test]
    fn la_memoria_se_reparte_por_parte_y_suma_lo_usado() {
        let msg = |role, content| Message { role, content };
        let req = ModelRequest {
            model: "m".into(),
            system: vec![Block {
                text: "i".repeat(100),
                cache: true,
            }],
            tools: vec![ToolSpec {
                name: String::new(),
                description: String::new(),
                input_schema_json: String::new(),
                class: PermissionClass::Read,
            }],
            messages: vec![
                msg(
                    Role::User,
                    vec![Content::Text {
                        text: "c".repeat(100),
                        signature: None,
                    }],
                ),
                msg(
                    Role::Assistant,
                    vec![
                        Content::ToolUse {
                            id: "a".into(),
                            name: "fs.read".into(),
                            input_json: String::new(),
                            signature: None,
                        },
                        Content::ToolUse {
                            id: "b".into(),
                            name: "shell".into(),
                            input_json: String::new(),
                            signature: None,
                        },
                    ],
                ),
                msg(
                    Role::User,
                    vec![
                        Content::ToolResult {
                            id: "a".into(),
                            content: "f".repeat(300),
                            is_error: false,
                        },
                        Content::ToolResult {
                            id: "b".into(),
                            content: "s".repeat(88),
                            is_error: false,
                        },
                    ],
                ),
            ],
            max_tokens: 1,
            thinking_tokens: None,
        };
        let p = parts(&req, 1000);
        assert_eq!(p.files + p.conversation + p.commands + p.instructions, 1000);
        assert!(
            p.files > p.instructions && p.instructions > p.commands,
            "{p:?}"
        );
        // Sin el dato del modelo, una estimación.
        assert_eq!(parts(&req, 0).files, 75);
    }

    #[test]
    fn sin_guia_un_bloque_cacheable() {
        let dir = tempfile::tempdir().expect("dir");
        let b = system_blocks(dir.path(), None);
        assert_eq!(b.len(), 1);
        assert!(b[0].cache);
        assert!(b[0].text.contains(&dir.path().display().to_string()));
    }

    #[test]
    fn con_guia_larga_se_recorta_y_el_corte_de_cache_va_al_final() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join(AGENTS_FILE), "ñ".repeat(MAX_GUIDE_BYTES)).expect("guía");
        let b = system_blocks(dir.path(), None);
        assert_eq!(b.len(), 2);
        assert!(!b[0].cache && b[1].cache);
        assert!(b[1].text.contains("léelo con fs.read"));
        assert!(b[1].text.len() < MAX_GUIDE_BYTES + 200);
    }
}
