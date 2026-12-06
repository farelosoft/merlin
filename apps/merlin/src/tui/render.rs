//! De bloques a líneas de terminal.
//!
//! Cada bloque se ajusta al ancho una sola vez y se cachea con su versión;
//! al dibujar se recorre desde el final hasta llenar la pantalla, así el
//! costo de un cuadro depende de lo visible y no del largo de la sesión.

use super::transcript::{Activity, Block, PauseCard, Step, ToolCard, Transcript, Who};
use merlin_domain::{Decision, PermissionClass, TurnFailure, TurnState, Usage};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::collections::HashSet;
use unicode_width::UnicodeWidthChar;

/// Líneas del resultado de una tool que se muestran.
const RESULT_LINES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opts {
    pub width: u16,
    /// El pensamiento se muestra plegado (una línea).
    pub fold_thinking: bool,
}

/// Cómo se ve una tarjeta: con el cursor encima y/o desplegada.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Card {
    pub selected: bool,
    pub expanded: bool,
}

/// Lo que cambia el dibujo además de los bloques: las opciones y, por
/// bloque, cómo se ve su tarjeta.
#[derive(Debug, Clone, Copy)]
pub struct View<'a> {
    pub opts: Opts,
    /// Índice del bloque con el cursor de tarjetas.
    pub selected: Option<usize>,
    /// Índices de bloques desplegados (pocos: los que abrió la persona).
    pub expanded: &'a HashSet<usize>,
}

impl View<'_> {
    fn card(&self, i: usize) -> Card {
        Card {
            selected: self.selected == Some(i),
            expanded: self.expanded.contains(&i),
        }
    }
}

#[derive(Debug)]
struct Cached {
    version: u64,
    opts: Opts,
    card: Card,
    lines: Vec<Line<'static>>,
}

/// Líneas cacheadas por bloque.
#[derive(Debug, Default)]
pub struct Layout {
    cache: Vec<Option<Cached>>,
    /// Bloques que se ajustaron en el último cuadro (para tests y medición).
    pub laid_out: usize,
}

impl Layout {
    /// Las líneas del bloque `i`, ajustándolo solo si cambió.
    fn lines(&mut self, t: &Transcript, v: &View<'_>, i: usize) -> usize {
        let (Some(b), Some(slot)) = (t.blocks().get(i), self.cache.get_mut(i)) else {
            return 0;
        };
        let version = t.version(i);
        let card = v.card(i);
        match slot {
            Some(c) if c.version == version && c.opts == v.opts && c.card == card => c.lines.len(),
            _ => {
                self.laid_out += 1;
                let mut lines = block_lines(b, v.opts, card);
                lines.push(Line::default()); // separador entre bloques
                let n = lines.len();
                *slot = Some(Cached {
                    version,
                    opts: v.opts,
                    card,
                    lines,
                });
                n
            }
        }
    }

    /// Las `height` líneas visibles cuando se está `scroll` líneas por encima
    /// del final. Devuelve también cuánto se puede subir como mucho, si se
    /// conoce (solo cuando se llegó al principio de la conversación).
    pub fn visible(
        &mut self,
        t: &Transcript,
        v: &View<'_>,
        height: usize,
        scroll: usize,
    ) -> (Vec<Line<'static>>, Option<usize>) {
        let n = t.blocks().len();
        self.cache.resize_with(n, || None);
        self.laid_out = 0;
        let want = height + scroll;
        let mut total = 0;
        let mut first = n;
        for i in (0..n).rev() {
            if total >= want {
                break;
            }
            first = i;
            total += self.lines(t, v, i);
        }
        let all: Vec<&Line<'static>> = self
            .cache
            .get(first..)
            .unwrap_or_default()
            .iter()
            .flatten()
            .flat_map(|c| c.lines.iter())
            .collect();
        // Solo se sabe cuánto se puede subir si se llegó al principio.
        let max_scroll = (first == 0).then(|| all.len().saturating_sub(height));
        let scroll = max_scroll.map_or(scroll, |m| scroll.min(m));
        let end = all.len().saturating_sub(scroll);
        let start = end.saturating_sub(height);
        let lines = all
            .get(start..end)
            .unwrap_or_default()
            .iter()
            .map(|l| (*l).clone())
            .collect();
        (lines, max_scroll)
    }

    /// El `scroll` más cercano al actual con el que el principio del bloque
    /// `block` queda a la vista. Ajusta solo los bloques desde `block` hasta
    /// el final.
    pub fn reveal(
        &mut self,
        t: &Transcript,
        v: &View<'_>,
        height: usize,
        scroll: usize,
        block: usize,
    ) -> usize {
        let n = t.blocks().len();
        self.cache.resize_with(n, || None);
        let below: usize = (block + 1..n).map(|i| self.lines(t, v, i)).sum();
        let len = self.lines(t, v, block);
        // Se mide en líneas contadas desde el final: se ve lo que está en
        // (scroll, scroll + height]; la primera línea del bloque está en `top`.
        let top = below + len;
        if top > scroll + height || top <= scroll {
            // Fuera de la vista: lo más abajo posible con su principio a la
            // vista (el bloque entero, si cabe).
            below.max(top.saturating_sub(height))
        } else {
            scroll
        }
    }
}

fn block_lines(b: &Block, o: Opts, card: Card) -> Vec<Line<'static>> {
    let w = usize::from(o.width.max(8));
    match b {
        Block::User(text) => {
            let st = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);
            prefixed("› ", "  ", text, w, st, st)
        }
        Block::Text { text, .. } => wrap(text, w, Style::new()),
        Block::Thinking { text, .. } => {
            let dim = Style::new().add_modifier(Modifier::DIM);
            let n = text.lines().filter(|l| !l.trim().is_empty()).count();
            if o.fold_thinking {
                return vec![Line::styled(
                    format!("▸ pensamiento · {n} líneas (ctrl-t para ver)"),
                    dim,
                )];
            }
            let mut out = vec![Line::styled("▾ pensamiento (ctrl-t para plegar)", dim)];
            out.extend(prefixed(
                "│ ",
                "│ ",
                text,
                w,
                dim,
                dim.add_modifier(Modifier::ITALIC),
            ));
            out
        }
        Block::Tool(c) => tool_lines(c, w, card),
        Block::Pause(p) => pause_lines(p, w),
        Block::Note(text) => {
            let st = Style::new().fg(Color::Yellow);
            prefixed("⚠ ", "  ", text, w, st, st)
        }
        Block::Retry {
            attempt,
            error,
            wait_ms,
        } => {
            let st = Style::new().fg(Color::Yellow);
            let text = format!(
                "{error} — reintento {attempt} en {:.1} s",
                *wait_ms as f64 / 1000.0
            );
            prefixed("↻ ", "  ", &text, w, st, st)
        }
        Block::TurnEnd {
            state,
            usage,
            ms,
            model_ms,
            tools_ms,
            steps,
            per_step,
        } => {
            let (label, st) = match state {
                TurnState::Finished => ("terminado".to_owned(), Style::new().fg(Color::Green)),
                TurnState::Cancelled => ("cancelado".to_owned(), Style::new().fg(Color::Yellow)),
                TurnState::Failed(TurnFailure::StepLimit) => (
                    "falló: se agotaron los pasos".to_owned(),
                    Style::new().fg(Color::Red),
                ),
                TurnState::Failed(TurnFailure::Error(e)) => {
                    (format!("falló: {e}"), Style::new().fg(Color::Red))
                }
                TurnState::Open => ("abierto".to_owned(), Style::new()),
            };
            let pasos = if *steps == 1 { "paso" } else { "pasos" };
            let mut out = wrap(
                &format!(
                    "— {label} en {} · modelo {} · tools {} · {steps} {pasos}",
                    duration(*ms),
                    duration(*model_ms),
                    duration(*tools_ms),
                ),
                w,
                st,
            );
            // Un paso sin tools no tiene nada que repartir.
            if per_step.len() > 1 || *tools_ms > 0 {
                let longest = per_step.iter().map(step_ms).max().unwrap_or(0);
                let bar_w = BAR.min(w.saturating_sub(24));
                for (i, s) in per_step.iter().enumerate() {
                    out.push(step_line(i + 1, s, longest, bar_w));
                }
            }
            out.extend(prefixed(
                "  ",
                "  ",
                &format!(
                    "tokens: {} entrada, {} desde caché, {} salida",
                    usage.input, usage.cache_read, usage.output
                ),
                w,
                st,
                Style::new().add_modifier(Modifier::DIM),
            ));
            out
        }
    }
}

fn tool_lines(c: &ToolCard, w: usize, card: Card) -> Vec<Line<'static>> {
    let (verdict, vst) = match (c.decision, c.approved) {
        (Decision::Allow, _) => ("permitido", Style::new().fg(Color::Green)),
        (Decision::Deny, _) => ("bloqueado por la política", Style::new().fg(Color::Red)),
        (Decision::Ask, None) => ("espera aprobación", Style::new().fg(Color::Yellow)),
        (Decision::Ask, Some(true)) => ("aprobado", Style::new().fg(Color::Green)),
        (Decision::Ask, Some(false)) => ("negado", Style::new().fg(Color::Red)),
    };
    let (class, cst) = class_style(c.class);
    // La marca dice cómo terminó; mientras espera o corre, ▸.
    let (mark, mst) = match &c.result {
        None => ("▸ ", Style::new().fg(Color::Magenta)),
        Some(_) if c.decision == Decision::Deny || c.approved == Some(false) => {
            ("⊘ ", Style::new().fg(Color::Red))
        }
        Some(r) if r.is_error => ("✗ ", Style::new().fg(Color::Red)),
        Some(_) => ("✓ ", Style::new().fg(Color::Green)),
    };
    let mut head = vec![
        Span::styled(mark, mst),
        Span::styled(c.tool.clone(), {
            let failed = c.result.as_ref().is_some_and(|r| r.is_error);
            let st = Style::new().add_modifier(Modifier::BOLD);
            let st = if failed { st.fg(Color::Red) } else { st };
            if card.selected {
                st.add_modifier(Modifier::REVERSED)
            } else {
                st
            }
        }),
        Span::raw(" "),
        Span::raw(c.target.clone()),
    ];
    // Lo que tardó la tool en sí, al lado de su nombre: que no se confunda
    // con lo que tarda el modelo después.
    if let Some(ms) = c
        .ran_ms
        .filter(|_| c.decision != Decision::Deny && c.approved != Some(false))
    {
        head.push(Span::styled(
            format!(" · {}", duration(ms)),
            Style::new().fg(slow(ms)).add_modifier(Modifier::BOLD),
        ));
    }
    head.extend([
        Span::styled("  [", Style::new().add_modifier(Modifier::DIM)),
        Span::styled(class, cst),
        Span::styled(" · ", Style::new().add_modifier(Modifier::DIM)),
        Span::styled(verdict, vst),
        Span::styled("]", Style::new().add_modifier(Modifier::DIM)),
    ]);
    if card.selected {
        head.push(Span::styled(
            if card.expanded {
                "  ◂ Enter pliega"
            } else {
                "  ◂ Enter despliega"
            },
            Style::new().fg(Color::Cyan),
        ));
    }
    let mut out = vec![Line::from(head)];
    if card.expanded {
        out.extend(detail_lines(c, w));
    }
    if c.waiting() {
        out.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                "¿Permitir? y aprueba · n niega",
                Style::new()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }
    if let Some(r) = &c.result {
        let st = if r.is_error {
            Style::new().fg(Color::Red)
        } else {
            Style::new().add_modifier(Modifier::DIM)
        };
        let lines: Vec<&str> = r.head.lines().collect();
        let limit = if card.expanded {
            usize::MAX
        } else {
            RESULT_LINES
        };
        let shown = lines.len().min(limit);
        let mut head = lines.get(..shown).unwrap_or_default().join("\n");
        if lines.len() > shown {
            head.push_str(&format!("\n… {} líneas más", lines.len() - shown));
        }
        let seen = r.head.len() as u64;
        if card.expanded && r.total_bytes > seen {
            head.push_str(&format!(
                " ({seen} de {} B: el resto no llegó a la sesión)",
                r.total_bytes
            ));
        } else {
            head.push_str(&format!(" ({} B)", r.total_bytes));
        }
        out.extend(prefixed("  └ ", "    ", &head, w, st, st));
    }
    out
}

/// Lo que pidió la tool, desplegado: el diff de lo que escribe o edita,
/// el comando entero o los argumentos.
fn detail_lines(c: &ToolCard, w: usize) -> Vec<Line<'static>> {
    let args: serde_json::Value = serde_json::from_str(&c.args_json).unwrap_or_default();
    let field = |k: &str| args.get(k).and_then(|v| v.as_str());
    let del = Style::new().fg(Color::Red);
    let add = Style::new().fg(Color::Green);
    let dim = Style::new().add_modifier(Modifier::DIM);
    let mut out = Vec::new();
    let mut diff = |sign: &str, text: &str, st: Style| {
        for l in text.lines() {
            out.extend(prefixed(&format!("  {sign} "), "    ", l, w, st, st));
        }
    };
    match c.tool.as_str() {
        "fs.write" => diff("+", field("content").unwrap_or_default(), add),
        "fs.edit" => {
            diff("-", field("old_string").unwrap_or_default(), del);
            diff("+", field("new_string").unwrap_or_default(), add);
        }
        t if t.starts_with("shell") => {
            diff("$", field("command").unwrap_or_default(), Style::new());
        }
        _ => diff("·", &c.args_json, dim),
    }
    out
}

/// Ícono, nombre y color de una clase de permiso: lo que solo lee no
/// llama la atención; lo destructivo, sí.
pub fn class_style(c: PermissionClass) -> (&'static str, Style) {
    match c {
        PermissionClass::Read => ("◦ read", Style::new().fg(Color::Blue)),
        PermissionClass::Write => ("✎ write", Style::new().fg(Color::Yellow)),
        PermissionClass::Destructive => (
            "⚠ destructive",
            Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
    }
}

/// Celdas de la barra de un paso, como mucho.
const BAR: usize = 20;
/// Colores de las dos partes de un paso, también en la línea de estado.
pub const MODEL: Color = Color::Yellow;
pub const TOOLS: Color = Color::Magenta;

fn step_ms(s: &Step) -> u64 {
    s.model_ms + s.tools_ms
}

/// `  paso 2 ███████▓▓          9,2 s · tools 1,1 s`: el largo es el del
/// paso frente al más largo del turno; `█` es modelo y `▓` tools.
fn step_line(n: usize, s: &Step, longest: u64, width: usize) -> Line<'static> {
    let total = step_ms(s);
    let (model, tools) = bar(s.model_ms, s.tools_ms, longest, width);
    let mut spans = vec![
        Span::styled(
            format!("  paso {n:<2} "),
            Style::new().add_modifier(Modifier::DIM),
        ),
        Span::styled("█".repeat(model), Style::new().fg(MODEL)),
        Span::styled("▓".repeat(tools), Style::new().fg(TOOLS)),
        Span::raw(" ".repeat(width.saturating_sub(model + tools) + 1)),
        Span::raw(duration(total)),
    ];
    if s.tools_ms > 0 {
        spans.push(Span::styled(
            format!(" · tools {}", duration(s.tools_ms)),
            Style::new().fg(TOOLS),
        ));
    }
    Line::from(spans)
}

/// Celdas de modelo y de tools de una barra de `width` celdas para el
/// más largo. Lo que no es cero se ve con al menos una celda.
pub fn bar(model_ms: u64, tools_ms: u64, longest: u64, width: usize) -> (usize, usize) {
    let total = model_ms + tools_ms;
    if total == 0 || longest == 0 || width == 0 {
        return (0, 0);
    }
    let cells = |ms: u64| -> usize {
        let c = (ms as f64 / longest as f64 * width as f64).round() as usize;
        if ms > 0 { c.max(1) } else { 0 }
    };
    let len = cells(total).min(width);
    let tools = cells(tools_ms).min(len);
    let model = if model_ms > 0 {
        (len - tools).max(1)
    } else {
        0
    };
    // Si el mínimo de una celda por parte pasó el ancho, cede la mayor.
    if model + tools > width {
        return if model > tools {
            (model - 1, tools)
        } else {
            (model, tools - 1)
        };
    }
    (model, tools)
}

/// Color de una duración: lo rápido no llama la atención.
fn slow(ms: u64) -> Color {
    match ms {
        0..1_000 => Color::DarkGray,
        1_000..10_000 => Color::Yellow,
        _ => Color::Red,
    }
}

/// Cuadros del indicador animado (uno cada [`SPIN_MS`]).
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
pub const SPIN_MS: u64 = 100;

/// La línea de quién tiene el turno: «⠋ el modelo está pensando · 12,0 s».
pub fn activity_line(a: &Activity<'_>, now_ms: u64) -> Line<'static> {
    let frame = SPINNER
        .get(usize::try_from(now_ms / SPIN_MS % 10).unwrap_or(0))
        .copied()
        .unwrap_or("·");
    let took = duration(now_ms.saturating_sub(a.since));
    let (what, st) = match a.who {
        Who::Model => (
            "el modelo está pensando".to_owned(),
            Style::new().fg(Color::Yellow),
        ),
        Who::Tool { card, running } if running > 1 => (
            format!("corriendo {running} tools · {} {}", card.tool, card.target),
            Style::new().fg(Color::Magenta),
        ),
        Who::Tool { card, .. } => (
            format!("corriendo {} {}", card.tool, card.target),
            Style::new().fg(Color::Magenta),
        ),
        Who::Approval(card) => (
            format!("esperando tu aprobación · {} (y/n)", card.tool),
            Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        ),
        Who::Paused(p) => (
            match p.extend_to {
                Some(n) => format!(
                    "ventana de trabajo al {} %: a amplía a {} · t termina",
                    percent(p.used, p.window),
                    tokens(u64::from(n))
                ),
                None => format!(
                    "ventana del modelo al {} %: t termina",
                    percent(p.used, p.window)
                ),
            },
            Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        ),
        Who::Queued(w) => (
            format!(
                "en espera de lugar: {n} de {n} agentes trabajando · «{}» · Esc la saca",
                clip_line(&w.prompt, 40),
                n = w.max_agents
            ),
            Style::new().fg(Color::Cyan),
        ),
    };
    Line::from(vec![
        Span::styled(format!("{frame} "), st),
        Span::styled(what, st),
        Span::styled(format!(" · {took}"), st.add_modifier(Modifier::BOLD)),
    ])
}

fn percent(used: u64, window: u32) -> u64 {
    if window == 0 {
        return 0;
    }
    used.saturating_mul(100) / u64::from(window)
}

/// La tarjeta de la pausa: qué pasó, qué cuesta seguir y qué se decidió.
fn pause_lines(p: &PauseCard, w: usize) -> Vec<Line<'static>> {
    let st = Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);
    let dim = Style::new().add_modifier(Modifier::DIM);
    let mut out = prefixed(
        "⏸ ",
        "  ",
        &format!(
            "pausa: el contexto llegó al {} % de la ventana de trabajo ({} de {} tokens)",
            percent(p.used, p.window),
            tokens(p.used),
            tokens(u64::from(p.window))
        ),
        w,
        st,
        st,
    );
    match p.resolved {
        None => {
            let mut what = match p.extend_to {
                Some(n) => format!(
                    "a amplía a {}: cada paso más reenvía {} tokens o más",
                    tokens(u64::from(n)),
                    tokens(p.used)
                ),
                None => "ya es la ventana del modelo: no se puede ampliar".to_owned(),
            };
            what.push_str(" · t termina el turno (sigue en una sesión nueva)");
            let ask = Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD);
            out.extend(prefixed("  ", "  ", &what, w, ask, ask));
        }
        Some(Some(n)) => out.extend(prefixed(
            "  └ ",
            "    ",
            &format!("ampliada a {}", tokens(u64::from(n))),
            w,
            dim,
            dim,
        )),
        Some(None) => out.extend(prefixed(
            "  └ ",
            "    ",
            "terminado: para seguir, abre una sesión nueva (merlin)",
            w,
            dim,
            dim,
        )),
    }
    out
}

/// La primera línea de `s`, cortada a `max` caracteres.
fn clip_line(s: &str, max: usize) -> String {
    let line = s.lines().next().unwrap_or_default();
    if line.chars().count() <= max && !s.contains('\n') {
        return line.to_owned();
    }
    let cut: String = line.chars().take(max).collect();
    format!("{cut}…")
}

/// `text` ajustado a `width - prefijo`, con `first` en la primera línea y
/// `rest` en las demás.
fn prefixed(
    first: &str,
    rest: &str,
    text: &str,
    width: usize,
    prefix_style: Style,
    style: Style,
) -> Vec<Line<'static>> {
    let pw = first.chars().count().max(rest.chars().count());
    wrap(text, width.saturating_sub(pw).max(1), style)
        .into_iter()
        .enumerate()
        .map(|(i, mut l)| {
            let p = if i == 0 { first } else { rest };
            l.spans.insert(0, Span::styled(p.to_owned(), prefix_style));
            l
        })
        .collect()
}

/// Ajuste por palabras al ancho en celdas; una palabra más ancha que la
/// línea se corta. Los saltos de línea del texto se respetan.
pub fn wrap(text: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    let width = width.max(1);
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        let mut lw = 0;
        for word in para.split_inclusive(' ') {
            let ww: usize = word.chars().map(cell).sum();
            if lw + ww > width && lw > 0 {
                out.push(Line::styled(std::mem::take(&mut line), style));
                lw = 0;
            }
            for ch in word.chars() {
                let cw = cell(ch);
                if lw + cw > width && lw > 0 {
                    out.push(Line::styled(std::mem::take(&mut line), style));
                    lw = 0;
                }
                if lw == 0 && ch == ' ' {
                    continue; // sin espacios al inicio de una línea ajustada
                }
                line.push(ch);
                lw += cw;
            }
        }
        out.push(Line::styled(line, style));
    }
    out
}

/// Tokens en corto: `12,3k entrada (45 % caché) · 310 salida`.
pub fn usage(u: &Usage) -> String {
    let entrada = u.input + u.cache_read + u.cache_write;
    let mut s = format!("{} entrada", tokens(entrada));
    if u.cache_read > 0 {
        s.push_str(&format!(" ({:.0} % caché)", u.cache_hit_ratio() * 100.0));
    }
    s.push_str(&format!(" · {} salida", tokens(u.output)));
    s
}

pub fn tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{},{}k", n / 1000, n % 1000 / 100),
        _ => format!("{},{}M", n / 1_000_000, n % 1_000_000 / 100_000),
    }
}

/// Duración legible: `850 ms`, `12,4 s`, `3 min 05 s`.
pub fn duration(ms: u64) -> String {
    match ms {
        0..1_000 => format!("{ms} ms"),
        1_000..60_000 => format!("{},{} s", ms / 1000, ms % 1000 / 100),
        _ => format!("{} min {:02} s", ms / 60_000, ms % 60_000 / 1000),
    }
}

fn cell(c: char) -> usize {
    if c == '\t' { 4 } else { c.width().unwrap_or(0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(lines: &[Line<'_>]) -> Vec<String> {
        lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn la_barra_reparte_y_no_pierde_lo_pequeno() {
        assert_eq!(bar(17_000, 3_000, 20_000, 20), (17, 3));
        assert_eq!(bar(9_000, 0, 20_000, 20), (9, 0));
        // 3 ms de tools en un paso de 20 s: se ve, con una celda.
        assert_eq!(bar(20_000, 3, 20_000, 20), (19, 1));
        // Algo muy corto frente al más largo: una celda.
        assert_eq!(bar(5, 0, 20_000, 20), (1, 0));
        assert_eq!(bar(0, 0, 20_000, 20), (0, 0));
        assert_eq!(bar(1, 1, 2, 1), (1, 0));
    }

    #[test]
    fn duraciones_legibles() {
        assert_eq!(duration(850), "850 ms");
        assert_eq!(duration(12_450), "12,4 s");
        assert_eq!(duration(185_000), "3 min 05 s");
    }

    #[test]
    fn ajusta_por_palabras_y_corta_lo_que_no_cabe() {
        let s = Style::new();
        assert_eq!(
            plain(&wrap("hola mundo cruel", 10, s)),
            ["hola ", "mundo ", "cruel"]
        );
        assert_eq!(plain(&wrap("abcdefghij", 4, s)), ["abcd", "efgh", "ij"]);
        assert_eq!(plain(&wrap("a\n\nb", 10, s)), ["a", "", "b"]);
        // Los anchos dobles cuentan dos celdas.
        assert_eq!(
            plain(&wrap("ñandú 漢字漢字", 6, s)),
            ["ñandú ", "漢字漢", "字"]
        );
    }
}
