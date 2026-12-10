//! Cuerpo de la petición, serializado **prestando** los datos de
//! `ModelRequest`: los textos no se copian y los esquemas JSON se incrustan
//! tal cual (`RawValue`). Los argumentos de las tool calls viajan como
//! texto JSON, que es lo que pide la API.

use serde::Serialize;
use serde_json::value::RawValue;
use std::borrow::Cow;

#[derive(Debug, Serialize)]
pub(crate) struct Request<'a> {
    pub model: &'a str,
    pub messages: Vec<MessageOut<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolOut<'a>>,
    pub max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_format: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderPrefs>,
    pub stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_options: Option<StreamOptions>,
}

/// Preferencias de ruteo de OpenRouter.
#[derive(Debug, Serialize)]
pub(crate) struct ProviderPrefs {
    pub data_collection: &'static str,
}

#[derive(Debug, Serialize)]
pub(crate) struct StreamOptions {
    pub include_usage: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct MessageOut<'a> {
    pub role: &'static str,
    /// `null` en un mensaje del asistente que solo pide tools.
    pub content: Option<Text<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<CallOut<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<&'a str>,
}

/// Texto de un mensaje: prestado si es una sola pieza, unido si son varias.
#[derive(Debug)]
pub(crate) enum Text<'a> {
    One(&'a str),
    Many(Vec<&'a str>),
}

impl Serialize for Text<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Text::One(t) => s.serialize_str(t),
            Text::Many(parts) => s.serialize_str(&parts.concat()),
        }
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct CallOut<'a> {
    pub id: &'a str,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub function: FunctionOut<'a>,
}

#[derive(Debug, Serialize)]
pub(crate) struct FunctionOut<'a> {
    pub name: Cow<'a, str>,
    pub arguments: &'a str,
}

#[derive(Debug, Serialize)]
pub(crate) struct ToolOut<'a> {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub function: DeclOut<'a>,
}

#[derive(Debug, Serialize)]
pub(crate) struct DeclOut<'a> {
    pub name: Cow<'a, str>,
    pub description: &'a str,
    pub parameters: &'a RawValue,
}
