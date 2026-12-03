//! Resolución de rutas relativas al workspace sin posibilidad de escape.

use merlin_ports::{Access, PortError};
use std::path::{Component, Path, PathBuf};

/// Resuelve `rel` contra `root` (ya canónico).
///
/// - Rechaza rutas absolutas y `..` que suben por encima de la raíz.
/// - Sigue los symlinks del tramo que ya existe y exige que el destino real
///   siga dentro de la raíz; el tramo que no existe no puede contener symlinks.
/// - En escritura rechaza las rutas protegidas, sin distinguir mayúsculas
///   (macOS suele montar volúmenes insensibles a mayúsculas).
pub(crate) fn resolve(
    root: &Path,
    rel: &str,
    access: Access,
    protected: &[String],
) -> Result<PathBuf, PortError> {
    let outside = || PortError::Denied(format!("`{rel}` está fuera del workspace"));
    let mut lexical = root.to_path_buf();
    let mut depth = 0usize;
    for part in Path::new(rel).components() {
        match part {
            Component::Normal(p) => {
                lexical.push(p);
                depth += 1;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                depth = depth.checked_sub(1).ok_or_else(outside)?;
                lexical.pop();
            }
            Component::RootDir | Component::Prefix(_) => return Err(outside()),
        }
    }

    // Tramo existente más largo: se canonicaliza (sigue symlinks).
    let mut existing = lexical.as_path();
    let mut missing = Vec::new();
    while existing.symlink_metadata().is_err() {
        let (Some(name), Some(parent)) = (existing.file_name(), existing.parent()) else {
            return Err(outside());
        };
        missing.push(name.to_owned());
        existing = parent;
    }
    let mut real = existing
        .canonicalize()
        .map_err(|_| PortError::Denied(format!("`{rel}` apunta a un destino inexistente")))?;
    if !real.starts_with(root) {
        return Err(outside());
    }
    real.extend(missing.iter().rev());

    if access == Access::Write && is_protected(root, &real, protected) {
        return Err(PortError::Denied(format!("`{rel}` es una ruta protegida")));
    }
    Ok(real)
}

fn is_protected(root: &Path, path: &Path, protected: &[String]) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return true;
    };
    let rel = rel.to_string_lossy().to_lowercase();
    protected.iter().any(|p| {
        let p = p.to_lowercase();
        rel == p || rel.starts_with(&format!("{p}/"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn protected() -> Vec<String> {
        vec![".git/hooks".into(), "merlin.toml".into()]
    }

    #[test]
    fn normaliza_sin_salir_de_la_raiz() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canon");
        let p = resolve(&root, "a/./b/../c.txt", Access::Write, &[]).expect("resuelve");
        assert_eq!(p, root.join("a/c.txt"));
        assert_eq!(resolve(&root, "", Access::Read, &[]).expect("raíz"), root);
        for bad in ["..", "../x", "a/../../x", "/etc/passwd"] {
            assert!(
                matches!(
                    resolve(&root, bad, Access::Read, &[]),
                    Err(PortError::Denied(_))
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn protegidas_solo_en_escritura_y_sin_mayusculas() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canon");
        for p in [
            ".git/hooks/pre-commit",
            ".GIT/Hooks/x",
            "merlin.toml",
            "./MERLIN.toml",
        ] {
            assert!(
                matches!(
                    resolve(&root, p, Access::Write, &protected()),
                    Err(PortError::Denied(_))
                ),
                "{p}"
            );
            assert!(resolve(&root, p, Access::Read, &protected()).is_ok(), "{p}");
        }
        assert!(resolve(&root, ".git/hooksfoo", Access::Write, &protected()).is_ok());
        assert!(resolve(&root, "merlin.toml.bak", Access::Write, &protected()).is_ok());
    }

    #[test]
    fn symlink_colgante_se_rechaza() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canon");
        std::os::unix::fs::symlink("/no/existe/nada", root.join("roto")).expect("symlink");
        assert!(matches!(
            resolve(&root, "roto/x", Access::Write, &[]),
            Err(PortError::Denied(_))
        ));
    }
}
