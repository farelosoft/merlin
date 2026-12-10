//! `merlin manolo`: Manolo en tu terminal, sin daemon ni modelo. Cada tecla
//! le manda una señal, para ver cómo se dibuja (gráficos o bloques) y cómo
//! se mueve sin gastar tokens.

use super::detect::{self, Draw};
use super::kitty::{Kitty, Spot};
use super::manolo::{self, Manolo};
use super::theme::{self, Theme};
use anyhow::{Context, Result};
use manolo_core::Signal;
use merlin_domain::settings::ManoloMode;
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

/// Las teclas y la señal que manda cada una.
const KEYS: [(char, &str, Signal); 8] = [
    ('t', "trabaja", Signal::ToolsStarted),
    ('f', "termina", Signal::ToolsFinished),
    ('a', "pide aprobación", Signal::ApprovalRequested),
    ('r', "le respondes", Signal::ApprovalResolved),
    ('b', "Melba encuentra un bug", Signal::BugCaught),
    ('c', "checks en verde", Signal::Success),
    ('x', "falla el turno", Signal::HardBlock),
    ('u', "se desbloquea", Signal::Unblocked),
];

pub fn demo(mode: ManoloMode) -> Result<()> {
    let depth = theme::Depth::from_env(
        std::env::var("NO_COLOR").ok().as_deref(),
        std::env::var("COLORTERM").ok().as_deref(),
    );
    let env = detect::Env::from_process(depth != theme::Depth::None);
    let reply = detect::ask(true, mode == ManoloMode::Auto && env.may_have_kitty());
    let th = Theme::new(reply.dark.unwrap_or(true), depth);
    let draw = detect::pick(mode, detect::auto(&env, reply.kitty));

    let mut terminal = ratatui::try_init().context("abriendo la terminal")?;
    let mut kitty = Kitty::new(super::cell_ratio());
    let mut out = std::io::stdout();
    let mut m = Manolo::default();
    let res = (|| -> Result<()> {
        loop {
            m.tick(super::now_ms());
            let mut spot = None;
            terminal.draw(|f| spot = frame(f, &m, draw, &th))?;
            Kitty::write_to(&kitty.sync(spot), &mut out)?;
            if !event::poll(m.frame_every())? {
                continue;
            }
            match event::read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => match k.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                        return Ok(());
                    }
                    KeyCode::Char(c) => {
                        if let Some((_, _, s)) = KEYS.iter().find(|(k, _, _)| *k == c) {
                            m.signal(*s);
                        }
                    }
                    _ => {}
                },
                Event::Resize(..) => kitty.forget_placement(),
                _ => {}
            }
        }
    })();
    let _ = Kitty::write_to(&kitty.close(), &mut out);
    ratatui::restore();
    res
}

/// Un cuadro de la demo; devuelve dónde colocar la imagen con gráficos.
fn frame(f: &mut Frame<'_>, m: &Manolo, draw: Draw, th: &Theme) -> Option<Spot> {
    let area = f.area();
    f.render_widget(Block::new().style(th.base()), area);
    let level = match draw {
        Draw::Graphics => "gráficos (protocolo Kitty)",
        Draw::Blocks => "medios bloques",
        Draw::Off => "apagado: solo la piedra",
    };
    let gem = m.gem(0.5);
    let mut lines = vec![
        Line::from(vec![
            Span::styled(" Manolo ", th.strong()),
            Span::styled(format!("· {level}"), th.muted()),
        ]),
        Line::from(vec![
            Span::styled(
                format!(" {} ", manolo::gem_glyph(gem.fill)),
                th.rgb(gem.state.rgb()),
            ),
            Span::raw(format!(
                "{} · escena {}",
                manolo::gem_word(gem.state),
                m.scene_now().map_or("—", |s| s.key())
            )),
        ]),
        Line::raw(""),
    ];
    let top = u16::try_from(lines.len()).unwrap_or(3);
    let stage = Rect::new(
        area.x,
        area.y + top,
        area.width.min(manolo::COLS + 2),
        manolo::ROWS.min(area.height.saturating_sub(top)),
    );
    lines.extend(std::iter::repeat_n(
        Line::raw(""),
        usize::from(manolo::ROWS),
    ));
    lines.push(Line::raw(""));
    for (k, what, _) in KEYS {
        lines.push(Line::from(vec![
            Span::styled(format!(" {k} "), th.strong()),
            Span::styled(what, th.muted()),
        ]));
    }
    lines.push(Line::from(vec![
        Span::styled(" q ", th.strong()),
        Span::styled("sale · quieto 20 s, se duerme", th.muted()),
    ]));
    f.render_widget(Paragraph::new(lines), area);
    let spot = match draw {
        Draw::Blocks => {
            m.draw_blocks(stage, f.buffer_mut(), th);
            None
        }
        Draw::Graphics => m.cell().map(|c| Spot {
            area: Rect::new(stage.x + 1, stage.y, manolo::COLS, stage.height),
            src: manolo_core::term::sheet_rect(&c),
        }),
        Draw::Off => return None,
    };
    m.draw_overlays(stage, f.buffer_mut(), th);
    spot
}
