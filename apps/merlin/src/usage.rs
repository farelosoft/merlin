//! `merlin usage` y `merlin prices` (ADR-0019): leen `merlin.db` con una
//! conexión propia, sin el daemon.

use crate::args::{PriceSet, UsageOpts};
use crate::config;
use anyhow::{Context, Result, anyhow};
use merlin_domain::{MicroUsd, PriceEntry, Pricing, Spend, Usage, format_usd, parse_usd_per_mtok};
use merlin_store::{GroupBy, StepRow, UsageDb, UsageRow};
use std::io::Write;

fn open() -> Result<UsageDb> {
    let path = config::merlin_dir()?.join("merlin.db");
    UsageDb::open(&path).with_context(|| format!("abriendo {}", path.display()))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

pub fn usage(o: UsageOpts) -> Result<()> {
    let mut db = open()?;
    let mut out = std::io::stdout().lock();
    if o.rebuild {
        let n = db.rebuild()?;
        writeln!(out, "consumo rehecho desde los eventos: {n} llamadas")?;
        return Ok(());
    }
    if let Some(s) = o.session {
        let steps = db.session_steps(s)?;
        if o.json {
            writeln!(
                out,
                "{}",
                serde_json::to_string_pretty(&steps_json(&steps))?
            )?;
        } else {
            write_steps(&mut out, &steps)?;
        }
        return Ok(());
    }
    let since = db.local_day_start(o.since.as_deref(), o.days.unwrap_or(0))?;
    let by = GroupBy::parse(&o.by).ok_or_else(|| anyhow!("--by {} no existe", o.by))?;
    let rows = db.report(since, None, by)?;
    if o.json {
        writeln!(out, "{}", serde_json::to_string_pretty(&rows_json(&rows))?)?;
    } else {
        write_rows(&mut out, &o.by, &rows)?;
    }
    Ok(())
}

fn cost_text(s: &Spend) -> String {
    match (s.cost.0, s.unpriced) {
        (_, 0) => format_usd(s.cost),
        (0, n) => format!("sin precio ({n})"),
        (_, n) => format!("{} + {n} sin precio", format_usd(s.cost)),
    }
}

fn cache_pct(u: &Usage) -> String {
    format!("{:.0} %", u.cache_hit_ratio() * 100.0)
}

fn write_rows(out: &mut impl Write, by: &str, rows: &[UsageRow]) -> Result<()> {
    if rows.is_empty() {
        writeln!(out, "sin consumo en el período")?;
        return Ok(());
    }
    let key_w = rows
        .iter()
        .map(|r| r.key.chars().count())
        .max()
        .unwrap_or(0)
        .max(by.len());
    writeln!(
        out,
        "{by:<key_w$}  {:>8}  {:>11}  {:>9}  {:>11}  {:>11}  {:>6}  costo",
        "llamadas", "entrada", "salida", "caché leída", "caché escr.", "caché"
    )?;
    let mut total = UsageRow::default();
    for r in rows {
        writeln!(
            out,
            "{:<key_w$}  {:>8}  {:>11}  {:>9}  {:>11}  {:>11}  {:>6}  {}",
            r.key,
            r.calls,
            r.usage.input,
            r.usage.output,
            r.usage.cache_read,
            r.usage.cache_write,
            cache_pct(&r.usage),
            cost_text(&r.spend)
        )?;
        total.calls += r.calls;
        total.no_usage += r.no_usage;
        total.usage += r.usage;
        total.spend.cost += r.spend.cost;
        total.spend.unpriced += r.spend.unpriced;
    }
    writeln!(
        out,
        "{:<key_w$}  {:>8}  {:>11}  {:>9}  {:>11}  {:>11}  {:>6}  {}",
        "total",
        total.calls,
        total.usage.input,
        total.usage.output,
        total.usage.cache_read,
        total.usage.cache_write,
        cache_pct(&total.usage),
        cost_text(&total.spend)
    )?;
    if total.no_usage > 0 {
        writeln!(
            out,
            "{} llamadas sin tokens informados por el proveedor: cuentan como sin precio, no como gratis",
            total.no_usage
        )?;
    }
    Ok(())
}

fn write_steps(out: &mut impl Write, steps: &[StepRow]) -> Result<()> {
    if steps.is_empty() {
        writeln!(out, "la sesión no tiene llamadas al modelo")?;
        return Ok(());
    }
    writeln!(
        out,
        "{:>6}  {:>9}  {:>7}  {:>9}  {:>9}  {:>9}  costo",
        "evento", "entrada", "salida", "caché", "latencia", "1.er token"
    )?;
    let mut spend = Spend::default();
    let mut total = Usage::default();
    for s in steps {
        let ms = |v: Option<u64>| v.map_or("—".to_owned(), |n| format!("{n} ms"));
        writeln!(
            out,
            "{:>6}  {:>9}  {:>7}  {:>9}  {:>9}  {:>9}  {}",
            s.offset,
            s.usage.input,
            s.usage.output,
            s.usage.cache_read,
            ms(s.latency_ms),
            ms(s.ttft_ms),
            s.cost.map_or("sin precio".to_owned(), format_usd)
        )?;
        spend.add(s.cost);
        total += s.usage;
    }
    writeln!(
        out,
        "total: {} llamadas · caché {} · {}",
        steps.len(),
        cache_pct(&total),
        cost_text(&spend)
    )?;
    Ok(())
}

fn rows_json(rows: &[UsageRow]) -> serde_json::Value {
    serde_json::Value::Array(
        rows.iter()
            .map(|r| {
                serde_json::json!({
                    "key": r.key,
                    "calls": r.calls,
                    "no_usage": r.no_usage,
                    "usage": r.usage,
                    "cost_micro_usd": r.spend.cost.0,
                    "unpriced": r.spend.unpriced,
                })
            })
            .collect(),
    )
}

fn steps_json(steps: &[StepRow]) -> serde_json::Value {
    serde_json::Value::Array(
        steps
            .iter()
            .map(|s| {
                serde_json::json!({
                    "offset": s.offset,
                    "ts": s.ts,
                    "usage": s.usage,
                    "latency_ms": s.latency_ms,
                    "ttft_ms": s.ttft_ms,
                    "cost_micro_usd": s.cost.map(|c| c.0),
                })
            })
            .collect(),
    )
}

pub fn prices(set: Option<PriceSet>) -> Result<()> {
    let db = open()?;
    let mut out = std::io::stdout().lock();
    if let Some(p) = set {
        let entry = entry(&db, &p)?;
        db.add_price(&entry)?;
        writeln!(
            out,
            "precio agregado: {}/{} desde {}{}",
            entry.provider,
            entry.model,
            match (&p.from, entry.valid_from) {
                (Some(d), _) => d.as_str(),
                (None, 0) => "siempre (es su primer precio)",
                (None, _) => "hoy",
            },
            entry
                .above_input_tokens
                .checked_sub(1)
                .map_or(String::new(), |_| format!(
                    ", para entradas de {} tokens o más",
                    entry.above_input_tokens
                ))
        )?;
        return Ok(());
    }
    let book = db.price_book()?;
    // La versión vigente de cada modelo y tramo: la última con fecha ≤ ahora.
    let now = now_ms();
    let mut current: Vec<&PriceEntry> = Vec::new();
    for e in book.entries().iter().filter(|e| e.valid_from <= now) {
        current.retain(|c| {
            !(c.provider == e.provider
                && c.model == e.model
                && c.above_input_tokens == e.above_input_tokens)
        });
        current.push(e);
    }
    if current.is_empty() {
        writeln!(out, "no hay precios")?;
    } else {
        writeln!(out, "precios vigentes (US$ por millón de tokens):")?;
        for e in current {
            let usd = |m: MicroUsd| format!("{}", m.0 as f64 / 1e6).replace('.', ",");
            let tier = match e.above_input_tokens {
                0 => String::new(),
                n => format!(" (entradas ≥ {n} tokens)"),
            };
            writeln!(
                out,
                "  {}/{}{tier}: entrada {} · salida {} · caché leída {} · caché escrita {}",
                e.provider,
                e.model,
                usd(e.pricing.input),
                usd(e.pricing.output),
                usd(e.pricing.cache_read),
                usd(e.pricing.cache_write)
            )?;
            if let Some(s) = &e.source {
                writeln!(out, "    fuente: {s}")?;
            }
        }
    }
    let missing = db.unpriced_models()?;
    if !missing.is_empty() {
        writeln!(out, "usados sin precio (su costo no se suma):")?;
        for (p, m) in missing {
            writeln!(
                out,
                "  {p}/{m}  →  merlin prices set {p} {m} --input … --output …  (o, si es gratis, merlin prices free {p} {m})"
            )?;
        }
    }
    Ok(())
}

/// La versión de precio de `merlin prices set`, validada en el dominio.
fn entry(db: &UsageDb, p: &PriceSet) -> Result<PriceEntry> {
    let input = parse_usd_per_mtok(&p.input)?;
    let e = PriceEntry {
        provider: p.provider.trim().to_owned(),
        model: p.model.trim().to_owned(),
        valid_from: match &p.from {
            Some(d) => db.local_day_start(Some(d), 0)?,
            None => db
                .price_book()?
                .first_valid_from(p.provider.trim(), p.model.trim(), now_ms()),
        },
        above_input_tokens: p.above.unwrap_or(0),
        pricing: Pricing {
            input,
            output: parse_usd_per_mtok(&p.output)?,
            cache_read: p
                .cache_read
                .as_deref()
                .map_or(Ok(MicroUsd(0)), parse_usd_per_mtok)?,
            cache_write: p
                .cache_write
                .as_deref()
                .map_or(Ok(input), parse_usd_per_mtok)?,
        },
        source: Some("merlin prices set".into()),
    };
    e.validate(now_ms())?;
    Ok(e)
}
