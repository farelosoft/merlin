use merlin_domain::PermissionClass;
use merlin_ports::ToolSpec;

/// El conjunto cerrado de tools nativas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Builtin {
    FsRead,
    FsWrite,
    FsEdit,
    Grep,
    Glob,
    Shell,
    ShellNet,
    ArtifactRead,
    CodeOutline,
}

impl Builtin {
    pub const ALL: [Builtin; 9] = [
        Builtin::FsRead,
        Builtin::FsWrite,
        Builtin::FsEdit,
        Builtin::Grep,
        Builtin::Glob,
        Builtin::Shell,
        Builtin::ShellNet,
        Builtin::ArtifactRead,
        Builtin::CodeOutline,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Builtin::FsRead => "fs.read",
            Builtin::FsWrite => "fs.write",
            Builtin::FsEdit => "fs.edit",
            Builtin::Grep => "grep",
            Builtin::Glob => "glob",
            Builtin::Shell => "shell",
            Builtin::ShellNet => "shell.net",
            Builtin::ArtifactRead => "artifact.read",
            Builtin::CodeOutline => "code.outline",
        }
    }

    /// La clase la fija la tool, no el modelo: `shell` no puede pedir red.
    pub const fn class(self) -> PermissionClass {
        match self {
            Builtin::FsRead
            | Builtin::Grep
            | Builtin::Glob
            | Builtin::ArtifactRead
            | Builtin::CodeOutline => PermissionClass::Read,
            Builtin::FsWrite | Builtin::FsEdit | Builtin::Shell => PermissionClass::Write,
            Builtin::ShellNet => PermissionClass::Destructive,
        }
    }

    pub fn spec(self) -> ToolSpec {
        let (description, schema) = match self {
            Builtin::FsRead => (
                "Lee un archivo de texto del workspace. Devuelve las líneas numeradas. Usa offset (línea inicial, desde 1) y limit para archivos largos.",
                r#"{"type":"object","properties":{"path":{"type":"string","description":"Ruta relativa al workspace"},"offset":{"type":"integer","minimum":1},"limit":{"type":"integer","minimum":1}},"required":["path"],"additionalProperties":false}"#,
            ),
            Builtin::FsWrite => (
                "Crea o reemplaza un archivo del workspace con el contenido dado. Crea los directorios que falten.",
                r#"{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"],"additionalProperties":false}"#,
            ),
            Builtin::FsEdit => (
                "Reemplaza old_string por new_string en un archivo. old_string es el texto tal cual, con su sangría y sin los números de línea de fs.read; debe aparecer exactamente una vez, salvo con replace_all.",
                r#"{"type":"object","properties":{"path":{"type":"string"},"old_string":{"type":"string"},"new_string":{"type":"string"},"replace_all":{"type":"boolean"}},"required":["path","old_string","new_string"],"additionalProperties":false}"#,
            ),
            Builtin::Grep => (
                "Busca una expresión regular en los archivos del workspace (respeta .gitignore). Agrupa por archivo: la ruta y debajo línea:texto (con una sola coincidencia, ruta:línea:texto). Muestra hasta max_results en total (100) y max_per_file por archivo (10); si se corta, al final dice cuántas faltan y el handle con todas. files_only: solo las rutas con su número de coincidencias. literal: busca el patrón como texto (si no es un regex válido, también se busca así).",
                r#"{"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string","description":"Directorio o archivo; por defecto el workspace"},"glob":{"type":"string","description":"Filtra archivos, p. ej. **/*.rs"},"case_insensitive":{"type":"boolean"},"max_results":{"type":"integer","minimum":1},"max_per_file":{"type":"integer","minimum":1},"files_only":{"type":"boolean"},"literal":{"type":"boolean","description":"El patrón es texto, no un regex"}},"required":["pattern"],"additionalProperties":false}"#,
            ),
            Builtin::Glob => (
                "Lista archivos del workspace que coinciden con un patrón glob (respeta .gitignore), ordenados por ruta.",
                r#"{"type":"object","properties":{"pattern":{"type":"string","description":"p. ej. src/**/*.rs"},"path":{"type":"string"}},"required":["pattern"],"additionalProperties":false}"#,
            ),
            Builtin::Shell => (
                "Ejecuta un comando con /bin/sh -c dentro del sandbox, SIN red. Solo puede escribir en el workspace.",
                r#"{"type":"object","properties":{"command":{"type":"string"},"cwd":{"type":"string"},"timeout_ms":{"type":"integer","minimum":1}},"required":["command"],"additionalProperties":false}"#,
            ),
            Builtin::ShellNet => (
                "Como shell, pero con acceso completo a la red (descargar dependencias, llamar APIs). Requiere aprobación.",
                r#"{"type":"object","properties":{"command":{"type":"string"},"cwd":{"type":"string"},"timeout_ms":{"type":"integer","minimum":1}},"required":["command"],"additionalProperties":false}"#,
            ),
            Builtin::ArtifactRead => (
                "Lee por tramos una salida grande guardada como artifact (el handle aparece al final de la salida recortada).",
                r#"{"type":"object","properties":{"id":{"type":"string"},"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1}},"required":["id"],"additionalProperties":false}"#,
            ),
            Builtin::CodeOutline => (
                "Esqueleto de un archivo de código (Rust, TypeScript/JavaScript, Python, Go): cada función, tipo, impl o clase con su firma en una línea, su rango de líneas y la primera línea de su documentación, sin los cuerpos. Úsalo antes de fs.read para saber qué hay en un archivo y leer solo el rango que necesitas.",
                r#"{"type":"object","properties":{"path":{"type":"string","description":"Ruta relativa al workspace"}},"required":["path"],"additionalProperties":false}"#,
            ),
        };
        ToolSpec {
            name: self.name().to_owned(),
            description: description.to_owned(),
            input_schema_json: schema.to_owned(),
            class: self.class(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esquemas_son_json_valido_y_nombres_unicos() {
        let mut names = std::collections::HashSet::new();
        for b in Builtin::ALL {
            let spec = b.spec();
            assert!(names.insert(spec.name.clone()), "{}", spec.name);
            let v: serde_json::Value =
                serde_json::from_str(&spec.input_schema_json).expect("esquema");
            assert_eq!(v["type"], "object", "{}", spec.name);
        }
    }

    #[test]
    fn clases_fijadas_por_la_tool() {
        assert_eq!(Builtin::Shell.class(), PermissionClass::Write);
        assert_eq!(Builtin::ShellNet.class(), PermissionClass::Destructive);
        assert_eq!(Builtin::FsRead.class(), PermissionClass::Read);
    }
}
