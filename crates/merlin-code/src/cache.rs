//! Caché de esqueletos por ruta, tamaño y fecha de modificación, con tope de
//! memoria. Si el archivo cambia, la clave cambia y se vuelve a analizar.

use crate::CodeError;
use crate::lang::Lang;
use crate::outline::{Outline, outline};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// Bytes que se miran para decidir si un archivo es binario.
const SNIFF_BYTES: usize = 8192;
/// Archivos más grandes no se analizan: casi siempre son generados.
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug)]
struct Entry {
    size: u64,
    mtime: Option<SystemTime>,
    outline: Arc<Outline>,
    cost: usize,
    used: u64,
}

#[derive(Debug, Default)]
struct Inner {
    map: HashMap<PathBuf, Entry>,
    bytes: usize,
    tick: u64,
}

#[derive(Debug)]
pub struct OutlineCache {
    cap_bytes: usize,
    inner: Mutex<Inner>,
}

impl Default for OutlineCache {
    /// 16 MB: unos 10 000 archivos medianos.
    fn default() -> Self {
        Self::new(16 * 1024 * 1024)
    }
}

impl OutlineCache {
    pub fn new(cap_bytes: usize) -> Self {
        Self {
            cap_bytes,
            inner: Mutex::new(Inner::default()),
        }
    }

    /// El esqueleto de `path` (ya resuelto por el sandbox). `rel` es la ruta
    /// que ve el modelo, para los errores.
    pub fn get(&self, path: &Path, rel: &str) -> Result<Arc<Outline>, CodeError> {
        let lang = Lang::from_path(path).ok_or_else(|| CodeError::Unsupported(rel.into()))?;
        let meta = std::fs::metadata(path).map_err(|e| CodeError::Io(rel.into(), e))?;
        let (size, mtime) = (meta.len(), meta.modified().ok());
        if let Ok(mut g) = self.inner.lock() {
            g.tick += 1;
            let tick = g.tick;
            if let Some(e) = g.map.get_mut(path)
                && e.size == size
                && e.mtime == mtime
                && mtime.is_some()
            {
                e.used = tick;
                return Ok(Arc::clone(&e.outline));
            }
        }
        if size > MAX_FILE_BYTES {
            return Err(CodeError::NotText(rel.into()));
        }
        let src = read_text(path, rel)?;
        let o = Arc::new(outline(lang, &src)?);
        self.insert(path, size, mtime, Arc::clone(&o));
        Ok(o)
    }

    fn insert(&self, path: &Path, size: u64, mtime: Option<SystemTime>, o: Arc<Outline>) {
        let cost = o.cost() + path.as_os_str().len();
        if cost > self.cap_bytes {
            return;
        }
        let Ok(mut g) = self.inner.lock() else {
            return;
        };
        if let Some(old) = g.map.remove(path) {
            g.bytes -= old.cost;
        }
        // Se van los menos usados hasta que entre.
        while g.bytes + cost > self.cap_bytes {
            let Some(victim) = g
                .map
                .iter()
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(e) = g.map.remove(&victim) {
                g.bytes -= e.cost;
            }
        }
        let used = g.tick;
        g.bytes += cost;
        g.map.insert(
            path.to_owned(),
            Entry {
                size,
                mtime,
                outline: o,
                cost,
                used,
            },
        );
    }

    /// Entradas guardadas (para tests y métricas).
    pub fn len(&self) -> usize {
        self.inner.lock().map_or(0, |g| g.map.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Lee el archivo como texto; binario o no UTF-8 es error.
pub fn read_text(path: &Path, rel: &str) -> Result<String, CodeError> {
    let bytes = std::fs::read(path).map_err(|e| CodeError::Io(rel.into(), e))?;
    if bytes.iter().take(SNIFF_BYTES).any(|&b| b == 0) {
        return Err(CodeError::NotText(rel.into()));
    }
    String::from_utf8(bytes).map_err(|_| CodeError::NotText(rel.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cachea_y_reanaliza_si_cambia() {
        let dir = tempfile::tempdir().expect("tmp");
        let p = dir.path().join("a.rs");
        std::fs::write(&p, "fn a() {}\n").expect("write");
        let c = OutlineCache::default();
        let o1 = c.get(&p, "a.rs").expect("get");
        let o2 = c.get(&p, "a.rs").expect("get");
        assert!(Arc::ptr_eq(&o1, &o2), "la segunda viene de la caché");
        std::fs::write(&p, "fn a() {}\nfn b() {}\n").expect("write");
        let o3 = c.get(&p, "a.rs").expect("get");
        assert_eq!(o3.items.len(), 2);
    }

    #[test]
    fn errores_claros() {
        let dir = tempfile::tempdir().expect("tmp");
        let c = OutlineCache::default();
        let md = dir.path().join("x.md");
        std::fs::write(&md, "# hola").expect("write");
        let e = c.get(&md, "x.md").expect_err("sin gramática");
        assert!(e.to_string().contains("fs.read"), "{e}");
        let bin = dir.path().join("b.rs");
        std::fs::write(&bin, b"fn\0x").expect("write");
        let e = c.get(&bin, "b.rs").expect_err("binario");
        assert!(e.to_string().contains("binario"), "{e}");
        let e = c
            .get(&dir.path().join("no.rs"), "no.rs")
            .expect_err("no existe");
        assert!(matches!(e, CodeError::Io(..)));
    }

    #[test]
    fn respeta_el_tope() {
        let dir = tempfile::tempdir().expect("tmp");
        // Tope chico: cabe más o menos un esqueleto.
        let c = OutlineCache::new(400);
        for i in 0..5 {
            let p = dir.path().join(format!("f{i}.rs"));
            std::fs::write(&p, "fn a() {}\n").expect("write");
            c.get(&p, "f.rs").expect("get");
        }
        assert!(c.len() <= 2, "{}", c.len());
        assert!(c.inner.lock().expect("lock").bytes <= 400);
    }
}
