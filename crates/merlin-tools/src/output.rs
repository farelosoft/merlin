//! Salidas con presupuesto (`head` + artifact) y trabajo bloqueante fuera del
//! hilo del llamador.

use futures_channel::oneshot;
use merlin_ports::{ArtifactStore, PortError, ToolOutput};

/// Construye la salida: si `text` supera `head_bytes`, la guarda entera como
/// artifact y deja en `head` el principio con el handle para seguir leyendo.
pub(crate) async fn finish<A: ArtifactStore>(
    artifacts: &A,
    kind: &str,
    head_bytes: usize,
    text: String,
    is_error: bool,
) -> Result<ToolOutput, PortError> {
    let total = text.len() as u64;
    if text.len() <= head_bytes {
        return Ok(ToolOutput {
            head: text,
            artifact: None,
            total_bytes: total,
            is_error,
        });
    }
    // El principio se copia (es chico) y el texto entero se entrega al store
    // sin duplicarlo.
    let cut = floor_char_boundary(&text, head_bytes);
    let mut head = String::with_capacity(cut + 96);
    head.push_str(text.get(..cut).unwrap_or_default());
    let rest = text.len() - cut;
    let id = artifacts.put(kind, text.into_bytes()).await?;
    head.push_str(&format!(
        "\n[… {rest} bytes más. Sigue con artifact.read id={} offset={cut}]",
        id.0
    ));
    Ok(ToolOutput {
        head,
        artifact: Some(id),
        total_bytes: total,
        is_error,
    })
}

/// Salida de error que el modelo puede corregir (no es un fallo del harness).
pub(crate) fn tool_error(msg: impl Into<String>) -> ToolOutput {
    let head = msg.into();
    ToolOutput {
        total_bytes: head.len() as u64,
        head,
        artifact: None,
        is_error: true,
    }
}

pub(crate) fn floor_char_boundary(s: &str, max: usize) -> usize {
    let mut i = max.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Corre `f` en un hilo propio: recorrer un repo o leer un archivo grande no
/// debe bloquear el runtime del núcleo.
pub(crate) async fn blocking<T, F>(f: F) -> Result<T, PortError>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = oneshot::channel();
    std::thread::Builder::new()
        .name("merlin-tool".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .map_err(|e| PortError::Other(format!("no se pudo lanzar el hilo de la tool: {e}")))?;
    rx.await
        .map_err(|_| PortError::Other("la tool terminó sin respuesta".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_ports::fakes::MemArtifactStore;
    use pollster::block_on;

    #[test]
    fn salida_chica_va_entera() {
        let a = MemArtifactStore::default();
        let o = block_on(finish(&a, "k", 10, "hola".into(), false)).expect("finish");
        assert_eq!(o.head, "hola");
        assert_eq!(o.artifact, None);
    }

    #[test]
    fn salida_grande_va_a_artifact_sin_partir_utf8() {
        let a = MemArtifactStore::default();
        let text = "ñandú".repeat(10);
        // "ñ" ocupa 2 bytes: con 2 de presupuesto cabe; con 1, el corte retrocede a 0.
        let o = block_on(finish(&a, "k", 2, text.clone(), false)).expect("finish");
        let id = o.artifact.clone().expect("artifact");
        assert!(o.head.starts_with("ñ\n[… "), "{}", o.head);
        assert!(o.head.contains(&format!("id={} offset=2", id.0)));
        let o = block_on(finish(&a, "k", 1, text.clone(), false)).expect("finish");
        assert!(o.head.starts_with("\n[… "), "{}", o.head);
        assert_eq!(o.total_bytes, text.len() as u64);
        let all = block_on(a.get(&id, 0, 1000)).expect("get");
        assert_eq!(all.bytes, text.as_bytes());
    }
}
