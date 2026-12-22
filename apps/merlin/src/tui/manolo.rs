//! Manolo en la TUI (HU #172, ADR-0022 §1 y §3): las señales salen de los
//! eventos que ya existen, sin cambiar el protocolo ni el store, y la
//! piedra del sombrero va siempre en la línea de estado.
//!
//! - [`manolo_signal`] es la tabla del ADR para las filas que dependen solo
//!   del evento.
//! - [`Tracker`] suma las dos filas que necesitan memoria: «no queda
//!   ninguna tool corriendo» y «nuevo turno después de un bloqueo».
//! - [`Manolo`] junta todo con el motor de `manolo-core`. Los eventos viejos
//!   (el replay al abrir una sesión) solo mueven el estado: el motor
//!   arranca donde dejó el último, sin animar lo que ya pasó.
//! - [`Manolo::draw_blocks`] lo dibuja entero en medios bloques (HU #174,
//!   ADR-0022 §2): en el Inicio y arriba del panel lateral.

use super::theme::Theme;
use manolo_core::term::{BLOCK_PX, block_cell};
use manolo_core::{Engine, Gem, GemState, Library, Overlay, SceneId, Signal};
use merlin_domain::{Decision, ToolCallId, TurnState};
use merlin_protocol::{Event, Verdict};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use std::collections::HashSet;
use std::time::Duration;

/// Manolo entero en medios bloques: 24 columnas × 12 filas (`▀`, 2 px por fila).
pub const COLS: u16 = BLOCK_PX as u16;
pub const ROWS: u16 = (BLOCK_PX / 2) as u16;
/// Terminal mínima para verlo entero; más chica, solo la piedra (ADR-0022 §3).
pub const MIN_W: u16 = 100;
pub const MIN_H: u16 = 30;
/// Las «z» de dormir, arriba a la derecha del sombrero (columna y fila
/// dentro de las 24×12 de Manolo): aparecen de a una y se apagan juntas.
const ZZZ: [(&str, u16, u16); 3] = [("z", 16, 3), ("z", 18, 2), ("Z", 20, 1)];
/// Cada cuánto aparece otra «z»: un paso por cuadro dormido.
const ZZZ_STEP_MS: u32 = 500;
/// Redibujo con Manolo a la vista: 10 cuadros por segundo despierto, 2
/// dormido (ADR-0022 §4).
const AWAKE: Duration = Duration::from_millis(100);
const ASLEEP: Duration = Duration::from_millis(500);

/// Un evento con más de esto de antigüedad es historia: no se anima.
pub const STALE_MS: u64 = 5_000;

/// Las filas de la tabla del ADR-0022 que dependen solo del evento.
pub fn manolo_signal(ev: &Event) -> Option<Signal> {
    match ev {
        Event::ToolCallProposed { decision, .. } => match decision {
            Decision::Allow => Some(Signal::ToolsStarted),
            Decision::Ask => Some(Signal::ApprovalRequested),
            Decision::Deny => None,
        },
        Event::ApprovalResolved { .. } => Some(Signal::ApprovalResolved),
        Event::MelbaFinding { .. } => Some(Signal::BugCaught),
        Event::ReviewFinished {
            verdict,
            findings,
            incomplete,
            ..
        } if *findings == 0 && !*incomplete && *verdict == Verdict::NoFindings => {
            Some(Signal::Success)
        }
        Event::ChecksUpdated {
            passed,
            failed,
            pending,
            timed_out,
            ..
        } if *passed > 0 && *failed == 0 && *pending == 0 && !*timed_out => Some(Signal::Success),
        Event::TurnFinished {
            state: TurnState::Failed(_),
            ..
        } => Some(Signal::HardBlock),
        // La pausa al 85 % espera una decisión, como una aprobación.
        Event::TurnPaused { .. } => Some(Signal::ApprovalRequested),
        Event::PauseResolved { .. } => Some(Signal::ApprovalResolved),
        _ => None,
    }
}

/// El estado que hace falta recordar entre eventos.
#[derive(Debug, Default, Clone)]
pub struct Tracker {
    running: HashSet<ToolCallId>,
    /// Llamadas que esperan aprobación (al aprobarse, empiezan a correr).
    asked: HashSet<ToolCallId>,
    waiting: bool,
    blocked: bool,
}

impl Tracker {
    /// Las señales de un evento, con las filas que necesitan memoria.
    pub fn on(&mut self, ev: &Event) -> Vec<Signal> {
        let mut out: Vec<Signal> = Vec::new();
        match ev {
            Event::TurnStarted { .. } if self.blocked => {
                self.blocked = false;
                out.push(Signal::Unblocked);
            }
            Event::ToolCallProposed { call, decision, .. } => match decision {
                Decision::Allow => {
                    self.running.insert(*call);
                }
                Decision::Ask => {
                    self.asked.insert(*call);
                }
                Decision::Deny => {}
            },
            Event::ApprovalResolved { call, approved, .. } => {
                if self.asked.remove(call) && *approved {
                    self.running.insert(*call);
                    out.extend(manolo_signal(ev));
                    out.push(Signal::ToolsStarted);
                    self.sync_waiting(&out);
                    return out;
                }
            }
            Event::ToolCallFinished { call, .. } => {
                if self.running.remove(call) && self.running.is_empty() {
                    out.push(Signal::ToolsFinished);
                }
            }
            // En pausa es la decisión; entre turnos no esperaba nada.
            Event::ContextCleared { .. } if self.waiting => {
                out.push(Signal::ApprovalResolved);
            }
            Event::TurnFinished { .. } => {
                // Un turno cancelado o caído no cierra sus tools una por
                // una: al terminar, no queda nada corriendo ni esperando.
                self.asked.clear();
                if !self.running.is_empty() {
                    self.running.clear();
                    out.push(Signal::ToolsFinished);
                }
                if self.waiting {
                    out.push(Signal::ApprovalResolved);
                }
            }
            _ => {}
        }
        if let Some(s) = manolo_signal(ev) {
            if s == Signal::HardBlock {
                self.blocked = true;
            }
            out.push(s);
        }
        self.sync_waiting(&out);
        out
    }

    fn sync_waiting(&mut self, out: &[Signal]) {
        for s in out {
            match s {
                Signal::ApprovalRequested => self.waiting = true,
                Signal::ApprovalResolved => self.waiting = false,
                _ => {}
            }
        }
    }

    /// Las señales que dejan un motor nuevo en este mismo estado.
    fn state(&self) -> Vec<Signal> {
        let mut out = Vec::new();
        if !self.running.is_empty() {
            out.push(Signal::ToolsStarted);
        }
        if self.waiting {
            out.push(Signal::ApprovalRequested);
        }
        if self.blocked {
            out.push(Signal::HardBlock);
        }
        out
    }

    fn gem_state(&self) -> GemState {
        if self.blocked {
            GemState::Blocked
        } else if self.waiting {
            GemState::Waiting
        } else if !self.running.is_empty() {
            GemState::Working
        } else {
            GemState::Idle
        }
    }
}

/// Manolo de una sesión: el rastreador y el motor.
#[derive(Debug)]
pub struct Manolo {
    tracker: Tracker,
    /// `None` si los recursos embebidos no cargan (no pasa: lo prueba
    /// `manolo-core`); la piedra sale entonces del rastreador.
    engine: Option<Engine>,
    /// Llegaron eventos viejos: el motor se rehace con el estado antes de
    /// la próxima señal o del próximo cuadro.
    stale: bool,
    last_ms: Option<u64>,
}

impl Default for Manolo {
    fn default() -> Self {
        Self {
            tracker: Tracker::default(),
            engine: Library::embedded().ok().map(Engine::new),
            stale: false,
            last_ms: None,
        }
    }
}

impl Manolo {
    /// Un evento con su hora (`ts`) y la hora de ahora.
    pub fn on(&mut self, ev: &Event, ts: u64, now: u64) {
        let signals = self.tracker.on(ev);
        if ts.saturating_add(STALE_MS) < now {
            self.stale |= !signals.is_empty();
            return;
        }
        self.settle();
        if let Some(e) = &mut self.engine {
            for s in signals {
                e.signal(s);
            }
            // Las escenas en bucle cambian ya, sin esperar el próximo cuadro.
            e.tick(0);
        }
    }

    /// Avanza el reloj del motor hasta `now`.
    pub fn tick(&mut self, now: u64) {
        self.settle();
        let dt = self.last_ms.map_or(0, |l| now.saturating_sub(l));
        self.last_ms = Some(now);
        if let Some(e) = &mut self.engine {
            e.tick(u32::try_from(dt).unwrap_or(u32::MAX));
        }
    }

    /// La piedra va a cambiar sola (termina de celebrar o de comerse un
    /// bug): hay que seguir dando cuadros. Mientras solo se ve la piedra,
    /// es lo único que pide reloj (ADR-0022 §4: sin temporizador quieto).
    pub fn settling(&self) -> bool {
        !self.stale
            && self
                .engine
                .as_ref()
                .is_some_and(|e| e.gem(0.0).state != self.tracker.gem_state())
    }

    #[cfg(test)]
    fn awake(&self) -> bool {
        self.engine
            .as_ref()
            .is_some_and(|e| e.scene() != SceneId::Duerme)
    }

    /// La piedra para `context_used` (fracción de la ventana).
    pub fn gem(&self, context_used: f32) -> Gem {
        match (&self.engine, self.stale) {
            (Some(e), false) => e.gem(context_used),
            _ => Gem {
                state: self.tracker.gem_state(),
                fill: if context_used.is_nan() {
                    0.0
                } else {
                    context_used.clamp(0.0, 1.0)
                },
                glow: 1.0,
            },
        }
    }

    /// Cada cuánto redibujar mientras se ve entero.
    pub fn frame_every(&self) -> Duration {
        let asleep = self
            .engine
            .as_ref()
            .is_none_or(|e| e.scene() == SceneId::Duerme);
        if asleep { ASLEEP } else { AWAKE }
    }

    /// La celda de la hoja que va ahora.
    pub fn cell(&self) -> Option<manolo_core::CellBox> {
        let e = self.engine.as_ref()?;
        e.library().cells.get(usize::from(e.frame().cell)).copied()
    }

    /// Dibuja el cuadro actual en medios bloques, centrado arriba de `area`
    /// (hasta [`COLS`] × [`ROWS`]): el píxel de arriba va en el frente de
    /// `▀` y el de abajo en el fondo; los transparentes, del fondo del tema.
    /// Sin color no dibuja nada: queda la piedra en la línea de estado.
    pub fn draw_blocks(&self, area: Rect, buf: &mut Buffer, th: &Theme) {
        if !th.colored() {
            return;
        }
        let Some(px) = self
            .engine
            .as_ref()
            .and_then(|e| block_cell(e.frame().cell))
        else {
            return;
        };
        let (px, _) = px.as_chunks::<4>();
        let w = area.width.min(COLS);
        let h = area.height.min(ROWS);
        let x0 = area.x + (area.width - w) / 2;
        let side = usize::from(COLS);
        let paint = |p: Option<&[u8; 4]>| match p {
            Some(&[r, g, b, 255]) => Some(th.paint([r, g, b])),
            _ => None,
        };
        for row in 0..h {
            for col in 0..w {
                let at = |y: usize| paint(px.get(y * side + usize::from(col)));
                let (top, bottom) = (at(usize::from(row) * 2), at(usize::from(row) * 2 + 1));
                if top.is_none() && bottom.is_none() {
                    continue;
                }
                if let Some(c) = buf.cell_mut((x0 + col, area.y + row)) {
                    c.set_symbol("▀")
                        .set_fg(top.unwrap_or(th.bg()))
                        .set_bg(bottom.unwrap_or(th.bg()));
                }
            }
        }
    }

    /// Los overlays del motor que se ven en la terminal, encima del
    /// rectángulo de Manolo en `area` (el mismo que en [`Self::draw_blocks`]).
    /// Por ahora, las «z» al dormir. Sin color también: son letras.
    pub fn draw_overlays(&self, area: Rect, buf: &mut Buffer, th: &Theme) {
        let Some(e) = &self.engine else { return };
        if !e.overlays().contains(&Overlay::Zzz) {
            return;
        }
        // Con el reloj de pared: el motor limita cada paso a 100 ms y a 2
        // cuadros por segundo sus «z» irían a un quinto de velocidad.
        let now = self.last_ms.unwrap_or(0);
        let shown = usize::try_from(now / u64::from(ZZZ_STEP_MS) % 4).unwrap_or(0);
        let w = area.width.min(COLS);
        let x0 = area.x + (area.width - w) / 2;
        for &(z, col, row) in ZZZ.iter().take(shown) {
            if col < w && row < area.height {
                buf.set_string(x0 + col, area.y + row, z, th.muted());
            }
        }
    }

    /// Una señal directa, sin evento (la demo de `merlin manolo`).
    pub fn signal(&mut self, s: Signal) {
        self.settle();
        if let Some(e) = &mut self.engine {
            e.signal(s);
            e.tick(0);
        }
    }

    /// La escena de ahora, para mostrarla en la demo.
    pub fn scene_now(&self) -> Option<SceneId> {
        self.engine.as_ref().map(Engine::scene)
    }

    /// Tras el replay, un motor nuevo que arranca en el estado del último
    /// evento: sin escenas de lo que ya pasó.
    fn settle(&mut self) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        if let Ok(lib) = Library::embedded() {
            let mut e = Engine::new(lib);
            for s in self.tracker.state() {
                e.signal(s);
            }
            self.engine = Some(e);
        }
    }

    #[cfg(test)]
    fn scene(&self) -> Option<SceneId> {
        self.engine.as_ref().map(Engine::scene)
    }
}

/// El dibujo de la piedra en una celda: vacía, media o llena.
pub fn gem_glyph(fill: f32) -> &'static str {
    if fill.is_nan() || fill < 1.0 / 3.0 {
        "◇"
    } else if fill < 2.0 / 3.0 {
        "◈"
    } else {
        "◆"
    }
}

/// En palabras, para el modo sin color y los lectores de pantalla.
pub fn gem_word(state: GemState) -> &'static str {
    match state {
        GemState::Idle => "quieto",
        GemState::Working => "trabajando",
        GemState::Waiting => "esperándote",
        GemState::Success => "todo verde",
        GemState::Blocked => "bloqueado",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_domain::{Finding, Location, PermissionClass, Severity, TurnFailure, TurnId, Usage};

    fn call(n: u32) -> ToolCallId {
        ToolCallId::new(n)
    }

    fn proposed(n: u32, decision: Decision) -> Event {
        Event::ToolCallProposed {
            turn: TurnId::new(1),
            call: call(n),
            tool_use_id: format!("t{n}"),
            tool: "fs.read".into(),
            class: PermissionClass::Read,
            args_json: "{}".into(),
            paths: vec![],
            decision,
        }
    }

    fn finished(n: u32) -> Event {
        Event::ToolCallFinished {
            call: call(n),
            tool_use_id: format!("t{n}"),
            head: String::new(),
            artifact: None,
            total_bytes: 0,
            is_error: false,
        }
    }

    fn resolved(n: u32, approved: bool) -> Event {
        Event::ApprovalResolved {
            call: call(n),
            approved,
            note: None,
        }
    }

    fn turn_finished(state: TurnState) -> Event {
        Event::TurnFinished {
            turn: TurnId::new(1),
            state,
            usage: Usage::default(),
        }
    }

    fn failed() -> Event {
        turn_finished(TurnState::Failed(TurnFailure::Error("cuota".into())))
    }

    fn started() -> Event {
        Event::TurnStarted {
            turn: TurnId::new(2),
            prompt: "otra vez".into(),
        }
    }

    fn review(verdict: Verdict, findings: u32) -> Event {
        Event::ReviewFinished {
            verdict,
            findings,
            suggestions: 0,
            files_read: 2,
            files_changed: 1,
            rejected: 0,
            discarded: 0,
            incomplete: false,
            cost_micro_usd: None,
            review_session: None,
            diff_hash: None,
            usage: None,
            criteria: Vec::new(),
        }
    }

    fn checks(passed: u32, failed: u32, pending: u32) -> Event {
        Event::ChecksUpdated {
            sha: "abc".into(),
            passed,
            failed,
            pending,
            failed_names: vec![],
            failed_ids: vec![],
            timed_out: false,
        }
    }

    // Una fila por fila de la tabla del ADR-0022.

    #[test]
    fn tool_permitida_o_aprobada_empieza_a_trabajar() {
        assert_eq!(
            manolo_signal(&proposed(1, Decision::Allow)),
            Some(Signal::ToolsStarted)
        );
        let mut t = Tracker::default();
        t.on(&proposed(1, Decision::Ask));
        assert_eq!(
            t.on(&resolved(1, true)),
            vec![Signal::ApprovalResolved, Signal::ToolsStarted]
        );
        assert_eq!(t.on(&finished(1)), vec![Signal::ToolsFinished]);
    }

    #[test]
    fn tools_terminadas_solo_cuando_no_queda_ninguna() {
        let mut t = Tracker::default();
        t.on(&proposed(1, Decision::Allow));
        t.on(&proposed(2, Decision::Allow));
        assert_eq!(t.on(&finished(1)), vec![]);
        assert_eq!(t.on(&finished(2)), vec![Signal::ToolsFinished]);
        // Una que no estaba corriendo no cuenta.
        assert_eq!(t.on(&finished(9)), vec![]);
    }

    #[test]
    fn pedir_aprobacion_y_resolverla() {
        assert_eq!(
            manolo_signal(&proposed(1, Decision::Ask)),
            Some(Signal::ApprovalRequested)
        );
        assert_eq!(manolo_signal(&proposed(1, Decision::Deny)), None);
        let mut t = Tracker::default();
        t.on(&proposed(1, Decision::Ask));
        assert_eq!(t.gem_state(), GemState::Waiting);
        assert_eq!(t.on(&resolved(1, false)), vec![Signal::ApprovalResolved]);
        assert_eq!(t.gem_state(), GemState::Idle);
    }

    #[test]
    fn un_hallazgo_de_melba_es_un_bug() {
        let f = Event::MelbaFinding {
            id: 1,
            finding: Finding::new(
                Location::new("src/a.rs", 3).expect("lugar"),
                Severity::High,
                "off-by-one",
                "el bucle se pasa",
                None,
            )
            .expect("hallazgo"),
            flags: vec![],
        };
        assert_eq!(manolo_signal(&f), Some(Signal::BugCaught));
    }

    #[test]
    fn revision_limpia_o_checks_en_verde_celebran() {
        assert_eq!(
            manolo_signal(&review(Verdict::NoFindings, 0)),
            Some(Signal::Success)
        );
        assert_eq!(manolo_signal(&review(Verdict::Superficial, 0)), None);
        assert_eq!(manolo_signal(&review(Verdict::Rejected, 2)), None);
        assert_eq!(manolo_signal(&checks(4, 0, 0)), Some(Signal::Success));
        assert_eq!(manolo_signal(&checks(3, 1, 0)), None);
        assert_eq!(manolo_signal(&checks(3, 0, 1)), None);
    }

    #[test]
    fn turno_fallido_bloquea_y_el_siguiente_desbloquea() {
        assert_eq!(manolo_signal(&failed()), Some(Signal::HardBlock));
        assert_eq!(manolo_signal(&turn_finished(TurnState::Cancelled)), None);
        let mut t = Tracker::default();
        assert_eq!(t.on(&started()), vec![], "sin bloqueo no hay desbloqueo");
        t.on(&failed());
        assert_eq!(t.gem_state(), GemState::Blocked);
        assert_eq!(t.on(&started()), vec![Signal::Unblocked]);
        assert_eq!(t.gem_state(), GemState::Idle);
    }

    #[test]
    fn la_pausa_al_85_espera_una_decision() {
        let paused = Event::TurnPaused {
            turn: TurnId::new(1),
            used: 170_000,
            window: 200_000,
            extend_to: None,
            parts: None,
        };
        assert_eq!(manolo_signal(&paused), Some(Signal::ApprovalRequested));
        let mut t = Tracker::default();
        t.on(&paused);
        assert_eq!(t.gem_state(), GemState::Waiting);
        t.on(&Event::PauseResolved {
            turn: TurnId::new(1),
            extend_to: None,
        });
        assert_eq!(t.gem_state(), GemState::Idle);
    }

    #[test]
    fn un_turno_cancelado_suelta_tools_y_aprobaciones() {
        let mut t = Tracker::default();
        t.on(&proposed(1, Decision::Allow));
        t.on(&proposed(2, Decision::Ask));
        assert_eq!(
            t.on(&turn_finished(TurnState::Cancelled)),
            vec![Signal::ToolsFinished, Signal::ApprovalResolved]
        );
        assert_eq!(t.gem_state(), GemState::Idle);
    }

    #[test]
    fn el_replay_no_anima_eventos_viejos() {
        let now = 1_000_000;
        let old = now - 60_000;
        let mut m = Manolo::default();
        // Una sesión vieja: trabajó, Melba encontró un bug, los checks
        // pasaron y quedó esperando una aprobación.
        for ev in [
            proposed(1, Decision::Allow),
            finished(1),
            checks(2, 0, 0),
            proposed(2, Decision::Ask),
        ] {
            m.on(&ev, old, now);
        }
        m.tick(now);
        assert_eq!(m.gem(0.5).state, GemState::Waiting);
        // Arranca despertando para atender, no celebrando lo de antes.
        assert_ne!(m.scene(), Some(SceneId::Celebra));
        for i in 1..=200 {
            m.tick(now + i * 100);
            assert_ne!(m.scene(), Some(SceneId::Celebra), "cuadro {i}");
        }
        // Lo que llega en vivo sí se anima.
        let live = now + 20_000;
        m.on(&resolved(2, true), live, live);
        assert_eq!(m.gem(0.5).state, GemState::Working);
    }

    #[test]
    fn una_sesion_vieja_y_quieta_abre_dormida_y_sin_timer() {
        let now = 1_000_000;
        let mut m = Manolo::default();
        m.on(&proposed(1, Decision::Allow), now - 90_000, now);
        m.on(&finished(1), now - 89_000, now);
        m.on(&turn_finished(TurnState::Finished), now - 88_000, now);
        m.tick(now);
        assert_eq!(m.gem(0.0).state, GemState::Idle);
        assert!(!m.awake(), "abre dormido");
        assert!(!m.settling(), "el bucle no redibuja por Manolo");
    }

    #[test]
    fn celebrar_pide_cuadros_hasta_que_termina() {
        let mut m = Manolo::default();
        m.tick(0);
        m.on(&checks(3, 0, 0), 0, 0);
        assert_eq!(m.gem(0.0).state, GemState::Success);
        assert!(m.settling());
        let mut t = 0;
        while m.settling() && t < 60_000 {
            t += 100;
            m.tick(t);
        }
        assert!(!m.settling(), "a los {t} ms sigue celebrando");
        assert_eq!(m.gem(0.0).state, GemState::Idle);
        // Trabajar no pide cuadros: la piedra no cambia sola.
        m.on(&proposed(1, Decision::Allow), t, t);
        assert_eq!(m.gem(0.0).state, GemState::Working);
        assert!(!m.settling());
    }

    #[test]
    fn despierto_10_cuadros_por_segundo_y_dormido_2() {
        let mut m = Manolo::default();
        m.tick(0);
        assert_eq!(m.frame_every(), ASLEEP, "abre dormido");
        m.on(&proposed(1, Decision::Allow), 0, 0);
        assert_eq!(m.frame_every(), AWAKE);
        m.on(&finished(1), 0, 0);
        // 20 s sin actividad: se enrolla y vuelve a dormir.
        let mut t = 0;
        while m.frame_every() == AWAKE && t < 60_000 {
            t += 100;
            m.tick(t);
        }
        assert_eq!(m.frame_every(), ASLEEP, "a los {t} ms sigue despierto");
        assert!(t >= 20_000, "se durmió a los {t} ms");
    }

    #[test]
    fn dibuja_con_medio_bloque_arte_arriba_y_fondo_abajo() {
        use crate::tui::theme::Depth;
        use ratatui::style::Color;
        let mut m = Manolo::default();
        m.tick(0);
        let th = Theme::new(true, Depth::True);
        let area = Rect::new(0, 0, 30, 14);
        let mut buf = Buffer::empty(area);
        m.draw_blocks(area, &mut buf, &th);
        let drawn: Vec<_> = buf.content.iter().filter(|c| c.symbol() == "▀").collect();
        assert!(drawn.len() > 50);
        // Centrado: 3 columnas libres a cada lado y nada debajo de la fila 12.
        for (i, c) in buf.content.iter().enumerate() {
            let (x, y) = (i % 30, i / 30);
            if c.symbol() == "▀" {
                assert!((3..27).contains(&x) && y < 12, "({x}, {y})");
            }
        }
        // Las celdas con un solo píxel de arte llevan el fondo del tema en
        // la otra mitad.
        assert!(drawn.iter().any(|c| c.bg == th.bg()));
        assert!(drawn.iter().all(|c| matches!(c.fg, Color::Rgb(..))));
        // Sin color no dibuja: queda la piedra.
        let mut buf = Buffer::empty(area);
        m.draw_blocks(area, &mut buf, &Theme::new(true, Depth::None));
        assert!(buf.content.iter().all(|c| c.symbol() == " "));
    }

    #[test]
    fn dormido_salen_las_z_de_a_una() {
        use crate::tui::theme::Depth;
        let mut m = Manolo::default();
        m.tick(0);
        let th = Theme::new(true, Depth::True);
        let area = Rect::new(0, 0, 24, 12);
        let zs = |m: &Manolo| {
            let mut buf = Buffer::empty(area);
            m.draw_overlays(area, &mut buf, &th);
            buf.content
                .iter()
                .filter(|c| c.symbol().eq_ignore_ascii_case("z"))
                .count()
        };
        let mut seen = Vec::new();
        for t in (0..=2_000).step_by(500) {
            m.tick(t);
            seen.push(zs(&m));
        }
        assert_eq!(seen, [0, 1, 2, 3, 0], "aparecen de a una y se apagan");
        // Despierto, sin «z».
        m.signal(Signal::ToolsStarted);
        m.tick(2_100);
        assert_eq!(zs(&m), 0);
    }

    #[test]
    fn la_piedra_se_llena_con_el_contexto() {
        assert_eq!(gem_glyph(0.0), "◇");
        assert_eq!(gem_glyph(0.5), "◈");
        assert_eq!(gem_glyph(0.9), "◆");
        assert_eq!(gem_glyph(f32::NAN), "◇");
        let m = Manolo::default();
        assert_eq!(m.gem(f32::NAN).fill, 0.0);
        assert_eq!(m.gem(2.0).fill, 1.0);
    }
}
