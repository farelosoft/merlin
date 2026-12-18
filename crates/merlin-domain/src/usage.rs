//! Consumo por llamada al modelo y su costo. El dinero es entero (micro-USD).

use serde::{Deserialize, Serialize};
use std::ops::{Add, AddAssign};

/// Millonésimas de dólar. Entero para que sumar millones de llamadas no derive.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct MicroUsd(pub u64);

impl Add for MicroUsd {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self(self.0.saturating_add(o.0))
    }
}
impl AddAssign for MicroUsd {
    fn add_assign(&mut self, o: Self) {
        *self = *self + o;
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Usage {
    /// Fracción de la entrada servida desde caché (0 si no hubo entrada).
    pub fn cache_hit_ratio(&self) -> f32 {
        let total = self.input + self.cache_read + self.cache_write;
        if total == 0 {
            0.0
        } else {
            (self.cache_read as f64 / total as f64) as f32
        }
    }
}

impl Add for Usage {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self {
            input: self.input.saturating_add(o.input),
            output: self.output.saturating_add(o.output),
            cache_read: self.cache_read.saturating_add(o.cache_read),
            cache_write: self.cache_write.saturating_add(o.cache_write),
        }
    }
}
impl AddAssign for Usage {
    fn add_assign(&mut self, o: Self) {
        *self = *self + o;
    }
}

/// Precio de un modelo, en micro-USD por millón de tokens (tabla en DB).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pricing {
    pub input: MicroUsd,
    pub output: MicroUsd,
    pub cache_read: MicroUsd,
    pub cache_write: MicroUsd,
}

/// Las palabras que ponen un precio en 0.
pub const FREE: &[&str] = &["gratis", "free", "0"];

impl Pricing {
    pub const FREE: Pricing = Pricing {
        input: MicroUsd(0),
        output: MicroUsd(0),
        cache_read: MicroUsd(0),
        cache_write: MicroUsd(0),
    };

    /// Costo redondeado al micro-USD más cercano.
    pub fn cost(&self, u: &Usage) -> MicroUsd {
        let part = |tokens: u64, price: MicroUsd| u128::from(tokens) * u128::from(price.0);
        let num = part(u.input, self.input)
            + part(u.output, self.output)
            + part(u.cache_read, self.cache_read)
            + part(u.cache_write, self.cache_write);
        let rounded = (num + 500_000) / 1_000_000;
        MicroUsd(u64::try_from(rounded).unwrap_or(u64::MAX))
    }
}

/// Una versión del precio de un modelo (ADR-0019): vale desde `valid_from`
/// (ms Unix) para las llamadas cuya entrada llega a `above_input_tokens`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceEntry {
    pub provider: String,
    pub model: String,
    pub valid_from: u64,
    /// Umbral del tramo: 0 es el precio base.
    pub above_input_tokens: u64,
    pub pricing: Pricing,
    /// De dónde salió (página del proveedor y fecha), si se sabe.
    pub source: Option<String>,
}

/// Por qué no se acepta un precio.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PriceError {
    #[error("falta el {0}")]
    Missing(&'static str),
    #[error("el precio `{0}` no es un número ≥ 0 en US$ por millón de tokens")]
    BadAmount(String),
    #[error("la fecha queda a más de un año en el futuro")]
    TooFarAhead,
}

/// US$ por millón de tokens (`"1,5"` o `"1.5"`) a micro-USD por millón.
pub fn parse_usd_per_mtok(text: &str) -> Result<MicroUsd, PriceError> {
    let t = text.trim().replace(',', ".");
    let bad = || PriceError::BadAmount(text.trim().to_owned());
    let v: f64 = t.parse().map_err(|_| bad())?;
    if !v.is_finite() || v < 0.0 || v > 1_000_000.0 {
        return Err(bad());
    }
    Ok(MicroUsd((v * 1_000_000.0).round() as u64))
}

impl PriceEntry {
    /// Valida una versión nueva: nombres no vacíos y una fecha no más de un
    /// año adelante de `now` (ms Unix).
    pub fn validate(&self, now: u64) -> Result<(), PriceError> {
        if self.provider.trim().is_empty() {
            return Err(PriceError::Missing("proveedor"));
        }
        if self.model.trim().is_empty() {
            return Err(PriceError::Missing("modelo"));
        }
        if self.valid_from > now.saturating_add(YEAR_MS) {
            return Err(PriceError::TooFarAhead);
        }
        Ok(())
    }
}

const YEAR_MS: u64 = 366 * 24 * 3600 * 1000;

/// Prefijo de las filas de precios en la configuración (`price:gemini/m`):
/// así el panel de configuración y `merlin config set` los editan con el
/// mismo formulario (ADR-0019 §4).
pub const PRICE_KEY: &str = "price:";

/// `price:proveedor/modelo` → (`proveedor`, `modelo`).
pub fn price_key(key: &str) -> Option<(&str, &str)> {
    let (p, m) = key.strip_prefix(PRICE_KEY)?.split_once('/')?;
    let (p, m) = (p.trim(), m.trim());
    (!p.is_empty() && !m.is_empty()).then_some((p, m))
}

/// El valor de una fila de precio: `entrada salida [caché leída] [caché
/// escrita]`, en US$ por millón de tokens, separados por espacios o `;`.
/// Sin caché leída, 0; sin caché escrita, la de entrada.
pub fn parse_price_value(text: &str) -> Result<Pricing, PriceError> {
    // Un plan gratis (Groq, Cerebras, OpenRouter `:free`): todo en 0 (#213).
    if FREE.contains(&text.trim().to_lowercase().as_str()) {
        return Ok(Pricing::FREE);
    }
    let parts: Vec<&str> = text
        .split([' ', ';', '\t'])
        .filter(|p| !p.is_empty())
        .collect();
    let [input, output, rest @ ..] = parts.as_slice() else {
        return Err(PriceError::Missing(
            "precio de salida: «entrada salida [caché leída] [caché escrita]»",
        ));
    };
    if rest.len() > 2 {
        return Err(PriceError::BadAmount(text.trim().to_owned()));
    }
    let input = parse_usd_per_mtok(input)?;
    Ok(Pricing {
        input,
        output: parse_usd_per_mtok(output)?,
        cache_read: rest
            .first()
            .map_or(Ok(MicroUsd(0)), |v| parse_usd_per_mtok(v))?,
        cache_write: rest.get(1).map_or(Ok(input), |v| parse_usd_per_mtok(v))?,
    })
}

/// Lo contrario de [`parse_price_value`]: `1,5 7,5 0,075 1,5`.
pub fn price_value(p: &Pricing) -> String {
    let usd = |m: MicroUsd| (m.0 as f64 / 1_000_000.0).to_string().replace('.', ",");
    format!(
        "{} {} {} {}",
        usd(p.input),
        usd(p.output),
        usd(p.cache_read),
        usd(p.cache_write)
    )
}

/// Todas las versiones de precios, para elegir la de cada llamada sin ir a
/// la base. Son pocas: se buscan en orden.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PriceBook {
    /// Por proveedor, modelo, `valid_from` y tramo, ascendente.
    entries: Vec<PriceEntry>,
}

impl PriceBook {
    pub fn new(mut entries: Vec<PriceEntry>) -> Self {
        entries.sort_by(|a, b| {
            (&a.provider, &a.model, a.valid_from, a.above_input_tokens).cmp(&(
                &b.provider,
                &b.model,
                b.valid_from,
                b.above_input_tokens,
            ))
        });
        Self { entries }
    }

    pub fn entries(&self) -> &[PriceEntry] {
        &self.entries
    }

    /// Desde cuándo vale un precio nuevo de `provider/model` puesto en `now`
    /// sin fecha: si es el primero, también para lo ya usado (si no, el
    /// consumo de antes queda «sin precio» para siempre, #213).
    pub fn first_valid_from(&self, provider: &str, model: &str, now: u64) -> u64 {
        let known = self
            .entries
            .iter()
            .any(|e| e.provider == provider && e.model == model);
        if known { now } else { 0 }
    }

    /// El precio de una llamada a `provider/model` en `ts` con `input`
    /// tokens de entrada (contando la caché): la versión más reciente con
    /// `valid_from ≤ ts` y, dentro de ella, el mayor tramo que la entrada
    /// alcanza. `None`: sin precio (nunca es 0).
    pub fn price(&self, provider: &str, model: &str, ts: u64, input: u64) -> Option<Pricing> {
        let of_model = self
            .entries
            .iter()
            .filter(|e| e.provider == provider && e.model == model);
        let from = of_model
            .clone()
            .filter(|e| e.valid_from <= ts)
            .map(|e| e.valid_from)
            .max()?;
        of_model
            .filter(|e| e.valid_from == from && e.above_input_tokens <= input)
            .max_by_key(|e| e.above_input_tokens)
            .map(|e| e.pricing)
    }

    /// El costo de una llamada, o `None` sin precio.
    pub fn cost(&self, provider: &str, model: &str, ts: u64, u: &Usage) -> Option<MicroUsd> {
        let input = u.input + u.cache_read + u.cache_write;
        self.price(provider, model, ts, input).map(|p| p.cost(u))
    }
}

/// Lo gastado: el costo de las llamadas con precio y cuántas no lo tienen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spend {
    pub cost: MicroUsd,
    pub unpriced: u64,
}

impl Spend {
    pub fn add(&mut self, cost: Option<MicroUsd>) {
        match cost {
            Some(c) => self.cost += c,
            None => self.unpriced += 1,
        }
    }
}

/// Micro-USD legibles: `US$ 0,0123`; con más de un dólar, dos decimales.
pub fn format_usd(m: MicroUsd) -> String {
    let v = m.0 as f64 / 1_000_000.0;
    let s = if v >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.4}")
    };
    format!("US$ {}", s.replace('.', ","))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(from: u64, above: u64, input: u64) -> PriceEntry {
        PriceEntry {
            provider: "gemini".into(),
            model: "m".into(),
            valid_from: from,
            above_input_tokens: above,
            pricing: Pricing {
                input: MicroUsd(input),
                output: MicroUsd(0),
                cache_read: MicroUsd(0),
                cache_write: MicroUsd(0),
            },
            source: None,
        }
    }

    #[test]
    fn el_precio_es_el_vigente_en_su_fecha_y_su_tramo() {
        let book = PriceBook::new(vec![
            entry(100, 0, 1_000_000),
            entry(100, 200_000, 2_000_000),
            entry(500, 0, 3_000_000),
        ]);
        let p = |ts, input| book.price("gemini", "m", ts, input).map(|p| p.input.0);
        assert_eq!(p(50, 10), None, "antes del primer precio: sin precio");
        assert_eq!(p(100, 10), Some(1_000_000));
        assert_eq!(p(300, 250_000), Some(2_000_000), "tramo alto");
        assert_eq!(
            p(600, 250_000),
            Some(3_000_000),
            "la versión nueva no tiene tramo"
        );
        assert_eq!(book.price("gemini", "otro", 600, 1), None);
    }

    #[test]
    fn sin_precio_no_suma_cero_y_el_redondeo_es_al_micro_usd() {
        let book = PriceBook::new(vec![entry(0, 0, 1_500_000)]);
        let u = Usage {
            input: 1,
            ..Usage::default()
        };
        // 1 token a US$ 1,5/M = 1,5 micro-USD → 2.
        assert_eq!(book.cost("gemini", "m", 1, &u), Some(MicroUsd(2)));
        let mut s = Spend::default();
        s.add(book.cost("gemini", "m", 1, &u));
        s.add(book.cost("x", "y", 1, &u));
        assert_eq!(
            s,
            Spend {
                cost: MicroUsd(2),
                unpriced: 1
            }
        );
    }

    #[test]
    fn el_valor_de_una_fila_de_precio_va_y_vuelve() {
        let p = parse_price_value("1,5 7,5 0,075").expect("precio");
        assert_eq!(
            (p.input, p.output, p.cache_read, p.cache_write),
            (
                MicroUsd(1_500_000),
                MicroUsd(7_500_000),
                MicroUsd(75_000),
                MicroUsd(1_500_000)
            )
        );
        assert_eq!(price_value(&p), "1,5 7,5 0,075 1,5");
        assert_eq!(parse_price_value(&price_value(&p)), Ok(p));
        assert!(parse_price_value("1,5").is_err());
        assert!(parse_price_value("1 2 3 4 5").is_err());
        assert_eq!(price_key("price:gemini/m"), Some(("gemini", "m")));
        assert_eq!(price_key("price:gemini"), None);
    }

    #[test]
    fn los_precios_se_validan() {
        assert_eq!(parse_usd_per_mtok("1,5"), Ok(MicroUsd(1_500_000)));
        assert_eq!(parse_usd_per_mtok(" 0.075 "), Ok(MicroUsd(75_000)));
        assert!(parse_usd_per_mtok("-1").is_err());
        assert!(parse_usd_per_mtok("abc").is_err());
        let mut e = entry(0, 0, 1);
        assert!(e.validate(0).is_ok());
        e.valid_from = 2 * YEAR_MS;
        assert_eq!(e.validate(0), Err(PriceError::TooFarAhead));
        e.valid_from = 0;
        e.model = " ".into();
        assert_eq!(e.validate(0), Err(PriceError::Missing("modelo")));
        assert_eq!(format_usd(MicroUsd(12_300)), "US$ 0,0123");
        assert_eq!(format_usd(MicroUsd(2_500_000)), "US$ 2,50");
    }

    #[test]
    fn gratis_es_precio_cero_y_el_primero_cubre_lo_ya_usado() {
        // #213: Groq y Cerebras en plan gratis no quedan en «US$ ?».
        for t in ["gratis", " Free ", "0"] {
            assert_eq!(parse_price_value(t), Ok(Pricing::FREE), "{t}");
        }
        let book = PriceBook::new(vec![PriceEntry {
            provider: "gemini".into(),
            model: "m".into(),
            valid_from: 10,
            above_input_tokens: 0,
            pricing: Pricing::FREE,
            source: None,
        }]);
        assert_eq!(book.first_valid_from("groq", "gpt-oss", 500), 0);
        assert_eq!(book.first_valid_from("gemini", "m", 500), 500);
        let free = PriceBook::new(vec![PriceEntry {
            provider: "groq".into(),
            model: "gpt-oss".into(),
            valid_from: 0,
            above_input_tokens: 0,
            pricing: Pricing::FREE,
            source: None,
        }]);
        assert_eq!(free.price("groq", "gpt-oss", 1, 9_000), Some(Pricing::FREE));
    }
}
