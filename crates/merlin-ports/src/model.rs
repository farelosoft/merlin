//! Puerto de modelos de lenguaje. Agnóstico: Gemini, Anthropic, OpenAI-compatible, Ollama…

use crate::PortError;
use merlin_domain::{PermissionClass, Usage};
use serde::{Deserialize, Serialize};
use std::future::Future;

/// Lo que el adaptador sabe hacer. El harness degrada con elegancia si falta algo
/// (p. ej. sin `prompt_cache`, compacta antes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub prompt_cache: bool,
    pub parallel_tools: bool,
    pub thinking: bool,
    pub structured_output: bool,
    /// Tokens de la ventana de contexto.
    pub ctx_window: u32,
    pub max_output: u32,
}

/// Bloque del prompt de sistema. `cache` marca un punto de corte de caché:
/// todo lo anterior se considera estable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    pub text: String,
    #[serde(default)]
    pub cache: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
///
/// `signature` es una firma opaca del proveedor (p. ej. las firmas de
/// pensamiento de Gemini o de Anthropic). El núcleo no la interpreta, pero debe
/// devolverla intacta y **en el mismo bloque** al reenviar el historial: sin
/// ella, el proveedor rechaza la conversación.
pub enum Content {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    /// Razonamiento visible del modelo (resumen de pensamiento). Se reenvía tal
    /// cual llegó; no se muestra como respuesta.
    Thinking {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    /// El modelo pide una tool. `id` lo asigna el proveedor y se devuelve en el resultado.
    ToolUse {
        id: String,
        name: String,
        input_json: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    ToolResult {
        id: String,
        content: String,
        is_error: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<Content>,
}

/// Descripción de una tool tal como la ve el modelo, más su clase de permiso.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema de los argumentos.
    pub input_schema_json: String,
    pub class: PermissionClass,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRequest {
    /// Id del modelo en el proveedor (lo resuelve el routing por rol).
    pub model: String,
    pub system: Vec<Block>,
    pub tools: Vec<ToolSpec>,
    pub messages: Vec<Message>,
    pub max_tokens: u32,
    /// Presupuesto de razonamiento; `None` o sin capacidad `thinking` = apagado.
    pub thinking_tokens: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    Refusal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelResponse {
    pub content: Vec<Content>,
    pub stop: StopReason,
    pub usage: Usage,
}

/// Eventos de streaming mientras llega la respuesta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelEvent<'a> {
    TextDelta(&'a str),
    ThinkingDelta(&'a str),
    /// Empezó un bloque `ToolUse` (los argumentos llegan completos en la respuesta).
    ToolUseStarted {
        id: &'a str,
        name: &'a str,
    },
}

/// Receptor de streaming. El núcleo lo conecta al bus de eventos.
pub trait ModelSink: Send {
    fn on_event(&mut self, ev: ModelEvent<'_>);
}

/// Un modelo del catálogo del proveedor (ADR-0020, enmienda 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Id en el proveedor, sin el prefijo del dialecto.
    pub id: String,
    /// Quién lo hizo (`OpenAI`, `Meta`…), si el proveedor lo dice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Tokens de la ventana de contexto, si el proveedor la publica.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctx_window: Option<u32>,
}

/// Un proveedor de modelos.
///
/// Cancelar = soltar el future: el adaptador no debe dejar trabajo colgado.
pub trait ModelPort: Send + Sync {
    /// Nombre estable del adaptador (`gemini`, `anthropic`, `openai_compat`…).
    fn provider(&self) -> &str;

    fn capabilities(&self, model: &str) -> Capabilities;

    /// Ejecuta una petición emitiendo deltas en `sink` y devuelve la respuesta completa.
    fn complete<S: ModelSink>(
        &self,
        req: &ModelRequest,
        sink: &mut S,
    ) -> impl Future<Output = Result<ModelResponse, PortError>> + Send;

    /// Los modelos de chat que ofrece el proveedor. Por defecto, ninguno:
    /// un adaptador sin catálogo no rompe nada.
    fn list_models(&self) -> impl Future<Output = Result<Vec<ModelInfo>, PortError>> + Send {
        std::future::ready(Ok(Vec::new()))
    }
}

/// Un `Vec` sirve de sink para tests y depuración.
impl ModelSink for Vec<String> {
    fn on_event(&mut self, ev: ModelEvent<'_>) {
        match ev {
            ModelEvent::TextDelta(t) => self.push(format!("text:{t}")),
            ModelEvent::ThinkingDelta(t) => self.push(format!("thinking:{t}")),
            ModelEvent::ToolUseStarted { id, name } => self.push(format!("tool:{id}:{name}")),
        }
    }
}

/// Quién firmó las firmas sin sello: las sesiones de antes de #148 solo
/// tienen firmas de Gemini.
pub const LEGACY_SIGNER: &str = "gemini";

/// Sella una firma de razonamiento con su proveedor (`gemini:…`, #148): al
/// cambiar de proveedor, cada adaptador reenvía solo las suyas.
#[must_use]
pub fn seal(provider: &str, signature: &str) -> String {
    format!("{provider}:{signature}")
}

/// La firma tal como la mandó `provider`, si es suya; `None` si es de otro.
/// Sin sello (base64, nunca lleva `:`) es de [`LEGACY_SIGNER`].
#[must_use]
pub fn unseal<'a>(provider: &str, signature: &'a str) -> Option<&'a str> {
    match signature.split_once(':') {
        Some((p, rest)) => (p == provider).then_some(rest),
        None => (provider == LEGACY_SIGNER).then_some(signature),
    }
}

#[cfg(test)]
mod seal_tests {
    use super::*;

    #[test]
    fn cada_proveedor_ve_solo_sus_firmas_y_las_viejas_son_de_gemini() {
        let s = seal("gemini", "QUJD+/=");
        assert_eq!(s, "gemini:QUJD+/=");
        assert_eq!(unseal("gemini", &s), Some("QUJD+/="));
        assert_eq!(unseal("openrouter", &s), None);
        assert_eq!(unseal("openrouter", "openrouter:x"), Some("x"));
        assert_eq!(unseal("gemini", "openrouter:x"), None);
        // Sesiones guardadas antes del sello.
        assert_eq!(unseal("gemini", "QUJD"), Some("QUJD"));
        assert_eq!(unseal("groq", "QUJD"), None);
    }
}
