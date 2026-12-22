//! Lanza `claude -p` por llamada. Un hilo escribe el historial y lee la
//! salida; el futuro tiene la guarda que mata el proceso al soltarse.

use crate::request::{self, Encoded};
use crate::stream::{Accumulator, Line};
use crate::{MODELS, PROVIDER};
use futures_channel::mpsc::{UnboundedSender, unbounded};
use futures_core::Stream;
use merlin_ports::{
    Capabilities, ModelInfo, ModelPort, ModelRequest, ModelResponse, ModelSink, PortError,
};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};

/// Lo que se guarda de stderr para explicar un fallo.
const MAX_STDERR: u64 = 8 * 1024;

/// El binario `claude` instalado, con la sesión que la persona ya abrió.
#[derive(Debug, Clone)]
pub struct ClaudeCli {
    bin: PathBuf,
}

impl ClaudeCli {
    /// `$MERLIN_CLAUDE_BIN` o `claude` en el `PATH`.
    pub fn from_env() -> Result<Self, PortError> {
        if let Some(bin) = std::env::var_os("MERLIN_CLAUDE_BIN") {
            return Ok(Self::with_bin(bin));
        }
        std::env::var_os("PATH")
            .iter()
            .flat_map(std::env::split_paths)
            .map(|d| d.join("claude"))
            .find(|p| p.is_file())
            .map(Self::with_bin)
            .ok_or_else(|| {
                PortError::NotFound(
                    "claude-cli: no está el binario `claude` en el PATH; instala Claude Code \
                     o indica dónde está con MERLIN_CLAUDE_BIN"
                        .into(),
                )
            })
    }

    pub fn with_bin(bin: impl Into<PathBuf>) -> Self {
        Self { bin: bin.into() }
    }
}

impl ModelPort for ClaudeCli {
    fn provider(&self) -> &str {
        PROVIDER
    }

    fn capabilities(&self, _model: &str) -> Capabilities {
        Capabilities {
            prompt_cache: false,
            parallel_tools: true,
            thinking: false,
            structured_output: true,
            ctx_window: 200_000,
            max_output: 32_000,
        }
    }

    async fn complete<S: ModelSink>(
        &self,
        req: &ModelRequest,
        sink: &mut S,
    ) -> Result<ModelResponse, PortError> {
        let model = req
            .model
            .strip_prefix(PROVIDER)
            .and_then(|m| m.strip_prefix('/'))
            .unwrap_or(&req.model);
        // Va como argumento: nada que parezca una opción.
        if !model.starts_with(|c: char| c.is_ascii_alphanumeric())
            || !model
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-._[]".contains(c))
        {
            return Err(PortError::Invalid(format!(
                "id de modelo inválido: {:?}",
                req.model
            )));
        }
        let encoded = request::encode(req)?;
        let child = spawn(&self.bin, model, &encoded)?;
        let guard = Guard(Arc::new(Mutex::new(child)));
        let (tx, mut rx) = unbounded();
        let shared = Arc::clone(&guard.0);
        std::thread::Builder::new()
            .name("merlin-claude-cli".into())
            .spawn(move || pump(&shared, &encoded.stdin, &tx))
            .map_err(|e| PortError::Other(format!("no se pudo lanzar el hilo: {e}")))?;

        let mut acc = Accumulator::default();
        while let Some(item) = std::future::poll_fn(|cx| Pin::new(&mut rx).poll_next(cx)).await {
            if let Some(done) = acc.push(item?, sink)? {
                return Ok(done);
            }
        }
        Err(PortError::Unavailable(
            "claude-cli: el proceso terminó sin responder".into(),
        ))
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, PortError> {
        Ok(MODELS
            .iter()
            .map(|m| ModelInfo {
                id: (*m).to_owned(),
                owner: Some("Anthropic".into()),
                ctx_window: Some(200_000),
            })
            .collect())
    }
}

/// Mata el proceso al soltarse: turno cancelado, error o respuesta completa.
struct Guard(Arc<Mutex<Child>>);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.lock().unwrap_or_else(PoisonError::into_inner).kill();
    }
}

fn spawn(bin: &Path, model: &str, e: &Encoded) -> Result<Child, PortError> {
    Command::new(bin)
        .args(["-p", "--model", model])
        // Ni tools, ni MCP, ni hooks, ni CLAUDE.md: solo decide.
        .args(["--tools", "", "--safe-mode", "--strict-mcp-config"])
        .arg("--no-session-persistence")
        .args(["--input-format", "stream-json"])
        .args(["--output-format", "stream-json"])
        .args(["--verbose", "--include-partial-messages"])
        .args(["--json-schema", &e.schema])
        .args(["--system-prompt", &e.system])
        // Fuera del repo: no tiene nada que leer ahí.
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| PortError::NotFound(format!("claude-cli: no se pudo abrir `claude`: {e}")))
}

fn pump(child: &Mutex<Child>, input: &[u8], tx: &UnboundedSender<Result<Line, PortError>>) {
    let (stdin, stdout, stderr) = {
        let mut c = child.lock().unwrap_or_else(PoisonError::into_inner);
        (c.stdin.take(), c.stdout.take(), c.stderr.take())
    };
    // Aparte, para que un stderr largo no trabe al proceso.
    let errors = std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(mut e) = stderr {
            let _ = e.by_ref().take(MAX_STDERR).read_to_end(&mut text);
            let _ = std::io::copy(&mut e, &mut std::io::sink());
        }
        String::from_utf8_lossy(&text).into_owned()
    });
    if let Some(mut i) = stdin {
        // Si el proceso ya murió, su salida dice por qué.
        let _ = i.write_all(input);
    }
    let mut finished = false;
    if let Some(out) = stdout {
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            // Lo que no es un objeto JSON es un aviso suelto del binario.
            if !line.starts_with('{') {
                continue;
            }
            let item = serde_json::from_str::<Line>(&line)
                .map_err(|e| PortError::Other(format!("claude-cli: línea inválida: {e}")));
            finished = matches!(item, Ok(Line::Result(_)) | Err(_));
            if tx.unbounded_send(item).is_err() || finished {
                break;
            }
        }
    }
    {
        let mut c = child.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = c.kill();
        let _ = c.wait();
    }
    let text = errors.join().unwrap_or_default();
    if !finished {
        let _ = tx.unbounded_send(Err(PortError::Unavailable(format!(
            "claude-cli: el proceso terminó sin responder: {}",
            merlin_domain::redact(text.trim())
        ))));
    }
}
