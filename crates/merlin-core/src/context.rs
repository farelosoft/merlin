//! Context pack v0: bloques de sistema en orden estable (para que la caché del
//! proveedor sirva entre pasos y turnos): instrucciones base y luego la guía
//! del repo (`AGENTS.md`). Las tools van aparte y la conversación al final.

use merlin_ports::Block;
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

pub fn system_blocks(workspace: &Path) -> Vec<Block> {
    let mut blocks = vec![Block {
        text: BASE.replace("{workspace}", &workspace.display().to_string()),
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

    #[test]
    fn sin_guia_un_bloque_cacheable() {
        let dir = tempfile::tempdir().expect("dir");
        let b = system_blocks(dir.path());
        assert_eq!(b.len(), 1);
        assert!(b[0].cache);
        assert!(b[0].text.contains(&dir.path().display().to_string()));
    }

    #[test]
    fn con_guia_larga_se_recorta_y_el_corte_de_cache_va_al_final() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join(AGENTS_FILE), "ñ".repeat(MAX_GUIDE_BYTES)).expect("guía");
        let b = system_blocks(dir.path());
        assert_eq!(b.len(), 2);
        assert!(!b[0].cache && b[1].cache);
        assert!(b[1].text.contains("léelo con fs.read"));
        assert!(b[1].text.len() < MAX_GUIDE_BYTES + 200);
    }
}
