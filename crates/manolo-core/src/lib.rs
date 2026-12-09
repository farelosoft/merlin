//! `manolo-core`: motor de animación de Manolo, la mascota de merlin.
//!
//! Puro y determinista: no hace I/O, no conoce el reloj ni el renderizador.
//! El host (TUI con protocolo gráfico Kitty, o web con `<canvas>`) llama a
//! [`Engine::tick`] con el tiempo transcurrido, le pasa [`Signal`]s del harness
//! y pide [`Engine::frame`] para saber qué celda de la hoja dibujar.
//!
//! El arte vive en una hoja de sprites (`assets/manolo-sheet.webp`) descrita por
//! `assets/box.json`; las escenas, en `assets/scenes.json`. Cambiar el arte no
//! toca este código mientras se respete el contrato de celdas. Para la terminal,
//! [`term`] trae la hoja chica y los medios bloques ya escalados.
#![forbid(unsafe_code)]

pub mod term;

use serde::Deserialize;
use std::collections::HashMap;

/// Paso de tiempo máximo por tick: si se pierden cuadros, Manolo no salta escenas enteras.
pub const MAX_DT_MS: u32 = 100;
/// Fundido entre la celda actual y la siguiente al final de cada cuadro en escenas en bucle.
pub const BLEND_MS: u32 = 90;
/// Sin actividad durante este tiempo, Manolo se enrolla a dormir.
pub const IDLE_TO_SLEEP_MS: u32 = 20_000;
/// Mantener pulsado este tiempo sin mover = caricia.
pub const PET_HOLD_MS: u32 = 500;
/// Periodo de la respiración de pie.
const BREATH_MS: u32 = 3200;
/// Periodo de la respiración enrollado y del pulso de la piedra en reposo.
const SLOW_MS: u32 = 4000;
/// El reloj de fase da la vuelta en el mínimo común múltiplo de los periodos:
/// así nunca hay saltos y el contador no se desborda.
const PHASE_WRAP_MS: u32 = 16_000;

/// Escenas disponibles. El nombre coincide con la clave en `scenes.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SceneId {
    Duerme,
    Despierta,
    Enrolla,
    Reposo,
    Atento,
    Escarba,
    Come,
    Celebra,
    Caricia,
    Bloqueo,
}

impl SceneId {
    pub const ALL: [SceneId; 10] = [
        SceneId::Duerme,
        SceneId::Despierta,
        SceneId::Enrolla,
        SceneId::Reposo,
        SceneId::Atento,
        SceneId::Escarba,
        SceneId::Come,
        SceneId::Celebra,
        SceneId::Caricia,
        SceneId::Bloqueo,
    ];
    pub fn key(self) -> &'static str {
        match self {
            SceneId::Duerme => "duerme",
            SceneId::Despierta => "despierta",
            SceneId::Enrolla => "enrolla",
            SceneId::Reposo => "reposo",
            SceneId::Atento => "atento",
            SceneId::Escarba => "escarba",
            SceneId::Come => "come",
            SceneId::Celebra => "celebra",
            SceneId::Caricia => "caricia",
            SceneId::Bloqueo => "bloqueo",
        }
    }
    /// Escenas en las que Manolo está enrollado (no puede escarbar ni celebrar sin desenrollarse).
    pub fn is_curled(self) -> bool {
        matches!(self, SceneId::Duerme | SceneId::Bloqueo)
    }
}

/// Señales que llegan del harness (y de la interacción del usuario).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// Empezó a correr al menos una tool.
    ToolsStarted,
    /// Ya no hay tools corriendo.
    ToolsFinished,
    /// Un sensor o Melba encontró un bug, o se corrigió uno.
    BugCaught,
    /// Se pidió aprobación humana.
    ApprovalRequested,
    /// La aprobación se resolvió (aprobada o denegada).
    ApprovalResolved,
    /// CI en verde o PR mergeado.
    Success,
    /// Bloqueo duro (H1–H5).
    HardBlock,
    /// El bloqueo se resolvió.
    Unblocked,
    /// Clic del usuario sobre Manolo.
    Click,
    /// Empezó a mantener pulsado.
    PressStart,
    /// Soltó.
    PressEnd,
}

/// Algo que el renderizador dibuja encima de la hoja (no está en el arte).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Overlay {
    Zzz,
    Tierra,
    Hormigas,
    Destellos,
    Corazones,
    Pregunta,
    Alerta,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub cell: u16,
    pub ms: u32,
}

#[derive(Debug, Clone)]
pub struct Scene {
    pub id: SceneId,
    pub frames: Vec<Frame>,
    pub looped: bool,
    pub overlays: Vec<Overlay>,
}

impl Scene {
    pub fn duration(&self) -> u32 {
        self.frames.iter().map(|f| f.ms).sum()
    }
}

/// Dónde va la piedra del sombrero dentro de una celda (px de la celda).
///
/// La hoja trae el engaste vacío; el renderizador pinta la piedra encima con el
/// color y el nivel de [`Gem`], así el estado se ve en cualquier escena.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct GemAnchor {
    pub x: f32,
    pub y: f32,
    /// Grados, sentido horario (inclinación del sombrero en esa celda).
    pub rot: f32,
    /// Radio del hexágono.
    pub r: f32,
}

/// Estado que muestra la piedra del sombrero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GemState {
    /// Sin actividad: ámbar tenue que pulsa lento.
    Idle,
    /// Corren tools o se está comiendo un bug: ámbar fuerte.
    Working,
    /// Espera aprobación humana: azul.
    Waiting,
    /// CI en verde o PR mergeado: verde.
    Success,
    /// Bloqueo duro: rojo.
    Blocked,
}

impl GemState {
    /// Color sRGB de la piedra.
    pub const fn rgb(self) -> [u8; 3] {
        match self {
            GemState::Idle => [0xc9, 0x8a, 0x3a],
            GemState::Working => [0xff, 0x9a, 0x2e],
            GemState::Waiting => [0x4f, 0x9d, 0xff],
            GemState::Success => [0x3f, 0xcf, 0x6a],
            GemState::Blocked => [0xff, 0x3b, 0x30],
        }
    }
}

/// Qué pintar en la piedra: color por estado y nivel de llenado = contexto usado.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gem {
    pub state: GemState,
    /// 0.0 = vacía, 1.0 = llena (fracción de la ventana de contexto usada).
    pub fill: f32,
    /// Intensidad del brillo (0.0..=1.0); en `Idle` pulsa lento.
    pub glow: f32,
}

/// Celda de la hoja + cómo anclarla (contrato con el arte).
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct CellBox {
    pub id: u16,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    /// Centro horizontal del dibujo dentro de la celda.
    pub cx: u32,
    /// Fila de las patas dentro de la celda: el renderizador ancla aquí para que no "baile".
    pub foot: u32,
    /// Posición de la piedra del sombrero (opcional: una hoja sin sombrero no la trae).
    #[serde(default)]
    pub gem: Option<GemAnchor>,
}

/// Qué dibujar en este instante.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pick {
    pub scene: SceneId,
    pub cell: u16,
    /// Celda hacia la que se funde (escenas en bucle, últimos [`BLEND_MS`] del cuadro).
    pub blend_to: Option<u16>,
    /// 0.0 = solo `cell`, 1.0 = solo `blend_to`.
    pub blend: f32,
    /// Escala vertical de respiración (≈1.0 ± 0.02).
    pub breath: f32,
    /// Tiempo dentro de la escena, para animar overlays.
    pub t_ms: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("json inválido: {0}")]
    Json(String),
    #[error("falta la escena `{0}`")]
    MissingScene(&'static str),
    #[error("la escena `{0}` no tiene cuadros")]
    EmptyScene(&'static str),
    #[error("la escena `{scene}` usa la celda {cell}, que no existe en la hoja")]
    UnknownCell { scene: &'static str, cell: u16 },
}

#[derive(Deserialize)]
struct RawScene {
    #[serde(rename = "loop")]
    looped: bool,
    frames: Vec<(u16, u32)>,
}
#[derive(Deserialize)]
struct RawScenes {
    scenes: HashMap<String, RawScene>,
    #[serde(default)]
    overlays: HashMap<String, Vec<Overlay>>,
}
#[derive(Deserialize)]
struct RawBox {
    #[serde(rename = "box")]
    cells: Vec<CellBox>,
}

/// Datos de animación validados (hoja + escenas).
#[derive(Debug, Clone)]
pub struct Library {
    pub cells: Vec<CellBox>,
    scenes: Vec<Scene>,
}

impl Library {
    /// Hoja y escenas embebidas en el binario (autocontenido).
    ///
    /// Solo falla si los assets del crate están rotos; el test
    /// `assets_embebidos_validos` lo garantiza en CI.
    pub fn embedded() -> Result<Self, LoadError> {
        Self::from_json(
            include_str!("../assets/box.json"),
            include_str!("../assets/scenes.json"),
        )
    }

    pub fn from_json(box_json: &str, scenes_json: &str) -> Result<Self, LoadError> {
        let b: RawBox =
            serde_json::from_str(box_json).map_err(|e| LoadError::Json(e.to_string()))?;
        let s: RawScenes =
            serde_json::from_str(scenes_json).map_err(|e| LoadError::Json(e.to_string()))?;
        let mut scenes = Vec::with_capacity(SceneId::ALL.len());
        for id in SceneId::ALL {
            let raw = s
                .scenes
                .get(id.key())
                .ok_or(LoadError::MissingScene(id.key()))?;
            if raw.frames.is_empty() {
                return Err(LoadError::EmptyScene(id.key()));
            }
            let frames: Vec<Frame> = raw
                .frames
                .iter()
                .map(|&(cell, ms)| Frame {
                    cell,
                    ms: ms.max(1),
                })
                .collect();
            if let Some(f) = frames.iter().find(|f| f.cell as usize >= b.cells.len()) {
                return Err(LoadError::UnknownCell {
                    scene: id.key(),
                    cell: f.cell,
                });
            }
            let overlays = s.overlays.get(id.key()).cloned().unwrap_or_default();
            scenes.push(Scene {
                id,
                frames,
                looped: raw.looped,
                overlays,
            });
        }
        Ok(Self {
            cells: b.cells,
            scenes,
        })
    }

    pub fn scene(&self, id: SceneId) -> &Scene {
        &self.scenes[id as usize]
    }
}

/// Estado que el harness le comunica a Manolo; la escena se deriva de aquí.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Mood {
    working: bool,
    waiting: bool,
    blocked: bool,
    pending_bug: bool,
    pending_success: bool,
    petting: bool,
}

/// El motor: una instancia compartida por todas las vistas (TUI y web ven la misma escena).
#[derive(Debug, Clone)]
pub struct Engine {
    lib: Library,
    scene: SceneId,
    /// Tiempo dentro de la escena actual (vuelve a 0 al cambiar o al cerrar el bucle).
    t_ms: u32,
    /// Reloj continuo para respiración y pulso: no se reinicia con la escena.
    phase_ms: u32,
    idle_ms: u32,
    press_ms: Option<u32>,
    mood: Mood,
}

impl Engine {
    pub fn new(lib: Library) -> Self {
        Self {
            lib,
            scene: SceneId::Duerme,
            t_ms: 0,
            phase_ms: 0,
            idle_ms: 0,
            press_ms: None,
            mood: Mood::default(),
        }
    }

    pub fn scene(&self) -> SceneId {
        self.scene
    }
    pub fn library(&self) -> &Library {
        &self.lib
    }
    /// Piedra del sombrero para este instante. `context_used` es la fracción de la
    /// ventana de contexto en uso; se limita a `0.0..=1.0` (NaN cuenta como 0).
    pub fn gem(&self, context_used: f32) -> Gem {
        let m = self.mood;
        let state = if m.blocked {
            GemState::Blocked
        } else if m.waiting {
            GemState::Waiting
        } else if m.pending_success || self.scene == SceneId::Celebra {
            GemState::Success
        } else if m.working
            || m.pending_bug
            || matches!(self.scene, SceneId::Escarba | SceneId::Come)
        {
            GemState::Working
        } else {
            GemState::Idle
        };
        let fill = if context_used.is_nan() {
            0.0
        } else {
            context_used.clamp(0.0, 1.0)
        };
        let glow = match state {
            GemState::Idle => 0.35 + 0.25 * self.wave(SLOW_MS),
            _ => 1.0,
        };
        Gem { state, fill, glow }
    }

    pub fn overlays(&self) -> &[Overlay] {
        &self.lib.scene(self.scene).overlays
    }

    /// Avanza el reloj. `dt_ms` se limita a [`MAX_DT_MS`].
    pub fn tick(&mut self, dt_ms: u32) {
        let dt = dt_ms.min(MAX_DT_MS);
        if let Some(p) = self.press_ms.as_mut() {
            *p += dt;
            if *p >= PET_HOLD_MS && !self.mood.petting {
                self.mood.petting = true;
                self.switch_to(self.desired());
            }
        }
        let busy = self.mood.working || self.mood.waiting || self.mood.blocked || self.mood.petting;
        self.idle_ms = if busy {
            0
        } else {
            self.idle_ms.saturating_add(dt)
        };
        self.t_ms += dt;
        self.phase_ms = (self.phase_ms + dt) % PHASE_WRAP_MS;
        let sc = self.lib.scene(self.scene);
        let dur = sc.duration();
        if sc.looped {
            self.t_ms %= dur;
            // En bucle, cambia en cuanto el deseo es otro (sin esperar al final).
            let want = self.desired();
            if want != self.scene {
                self.switch_to(want);
            }
        } else if self.t_ms >= dur {
            let next = self.next_scene();
            self.switch_to(next);
        }
    }

    /// Una señal del harness o del usuario.
    pub fn signal(&mut self, s: Signal) {
        let m = &mut self.mood;
        match s {
            Signal::ToolsStarted => m.working = true,
            Signal::ToolsFinished => m.working = false,
            Signal::BugCaught => m.pending_bug = true,
            Signal::ApprovalRequested => m.waiting = true,
            Signal::ApprovalResolved => m.waiting = false,
            Signal::Success => m.pending_success = true,
            Signal::HardBlock => m.blocked = true,
            Signal::Unblocked => m.blocked = false,
            Signal::Click => {}
            Signal::PressStart => self.press_ms = Some(0),
            Signal::PressEnd => {
                self.press_ms = None;
                m.petting = false;
            }
        }
        self.idle_ms = 0;
        // Un clic lo despierta (salvo que esté enrollado por un bloqueo duro).
        if s == Signal::Click && self.scene == SceneId::Duerme {
            self.switch_to(SceneId::Despierta);
            return;
        }
        // Interrupciones inmediatas: bloqueo y despertar no esperan al final del bucle.
        let want = self.desired();
        let interrupt =
            self.mood.blocked && self.scene != SceneId::Bloqueo && self.scene != SceneId::Enrolla
                || (self.scene == SceneId::Duerme && want != SceneId::Duerme);
        if interrupt {
            self.switch_to(want);
        }
    }

    /// Qué celda dibujar ahora.
    pub fn frame(&self) -> Pick {
        let sc = self.lib.scene(self.scene);
        let mut acc = 0;
        let mut i = 0;
        for (k, f) in sc.frames.iter().enumerate() {
            if self.t_ms < acc + f.ms {
                i = k;
                break;
            }
            acc += f.ms;
            i = k;
        }
        let f = sc.frames[i];
        let into = self.t_ms.saturating_sub(acc).min(f.ms);
        let (blend_to, blend) =
            if sc.looped && sc.frames.len() > 1 && f.ms > BLEND_MS && into + BLEND_MS > f.ms {
                let next = sc.frames[(i + 1) % sc.frames.len()].cell;
                let b = (into + BLEND_MS - f.ms) as f32 / BLEND_MS as f32;
                (Some(next), b.clamp(0.0, 1.0))
            } else {
                (None, 0.0)
            };
        let period = if self.scene.is_curled() {
            SLOW_MS
        } else {
            BREATH_MS
        };
        Pick {
            scene: self.scene,
            cell: f.cell,
            blend_to,
            blend,
            breath: 1.0 + 0.018 * self.wave(period),
            t_ms: self.t_ms,
        }
    }

    /// Seno del reloj continuo con el periodo dado (debe dividir a [`PHASE_WRAP_MS`]).
    fn wave(&self, period_ms: u32) -> f32 {
        let p = (self.phase_ms % period_ms) as f32 / period_ms as f32;
        (p * std::f32::consts::TAU).sin()
    }

    /// Escena que corresponde al estado actual (sin considerar transiciones).
    fn desired(&self) -> SceneId {
        let m = self.mood;
        let curled = self.scene.is_curled();
        if m.blocked {
            return if curled {
                SceneId::Bloqueo
            } else {
                SceneId::Enrolla
            };
        }
        let active = m.working || m.waiting || m.petting || m.pending_bug || m.pending_success;
        if curled && (active || self.scene == SceneId::Bloqueo) {
            return SceneId::Despierta;
        }
        if self.scene == SceneId::Duerme {
            return SceneId::Duerme;
        }
        if m.petting {
            SceneId::Caricia
        } else if m.pending_success {
            SceneId::Celebra
        } else if m.pending_bug {
            SceneId::Come
        } else if m.waiting {
            SceneId::Atento
        } else if m.working {
            SceneId::Escarba
        } else if self.idle_ms >= IDLE_TO_SLEEP_MS {
            SceneId::Enrolla
        } else {
            SceneId::Reposo
        }
    }

    /// Máquina de estados al terminar una escena de una sola pasada.
    fn next_scene(&mut self) -> SceneId {
        match self.scene {
            SceneId::Enrolla => {
                if self.mood.blocked {
                    SceneId::Bloqueo
                } else {
                    SceneId::Duerme
                }
            }
            SceneId::Come => {
                self.mood.pending_bug = false;
                self.after_standing()
            }
            SceneId::Celebra => {
                self.mood.pending_success = false;
                self.after_standing()
            }
            SceneId::Despierta => self.after_standing(),
            other => other,
        }
    }

    fn after_standing(&self) -> SceneId {
        // Ya está de pie: re-evalúa como si estuviera en reposo.
        let mut probe = self.clone();
        probe.scene = SceneId::Reposo;
        probe.desired()
    }

    fn switch_to(&mut self, s: SceneId) {
        if s != self.scene {
            self.scene = s;
            self.t_ms = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Engine {
        Engine::new(Library::embedded().expect("assets embebidos"))
    }
    fn run(e: &mut Engine, ms: u32) {
        let mut left = ms;
        while left > 0 {
            let d = left.min(16);
            e.tick(d);
            left -= d;
        }
    }

    #[test]
    fn assets_embebidos_validos() {
        let lib = Library::embedded().expect("assets embebidos");
        assert!(lib.cells.len() >= 20);
        for id in SceneId::ALL {
            assert!(lib.scene(id).duration() > 0, "{id:?}");
        }
    }

    #[test]
    fn escenas_indexadas_por_su_id() {
        let lib = Library::embedded().expect("assets embebidos");
        for (i, id) in SceneId::ALL.iter().enumerate() {
            assert_eq!(*id as usize, i, "ALL debe seguir el orden del enum");
            assert_eq!(lib.scene(*id).id, *id);
        }
    }

    #[test]
    fn periodos_dividen_el_reloj_de_fase() {
        assert_eq!(PHASE_WRAP_MS % BREATH_MS, 0);
        assert_eq!(PHASE_WRAP_MS % SLOW_MS, 0);
    }

    #[test]
    fn respiracion_y_pulso_continuos_al_cerrar_el_bucle() {
        let mut e = engine();
        e.signal(Signal::Click);
        run(&mut e, 3000);
        assert_eq!(e.scene(), SceneId::Reposo);
        let dur = e.lib.scene(SceneId::Reposo).duration();
        // Avanza hasta justo antes de que el bucle de reposo vuelva a 0.
        let left = dur - e.frame().t_ms - 8;
        run(&mut e, left);
        let (b0, g0) = (e.frame().breath, e.gem(0.0).glow);
        run(&mut e, 16);
        assert!(e.frame().t_ms < 16, "el bucle debió reiniciarse");
        let (b1, g1) = (e.frame().breath, e.gem(0.0).glow);
        // En 16 ms la onda casi no se mueve: un salto indicaría reloj reiniciado.
        assert!((b1 - b0).abs() < 0.001, "respiración salta: {b0} → {b1}");
        assert!((g1 - g0).abs() < 0.01, "pulso salta: {g0} → {g1}");
    }

    #[test]
    fn arranca_dormido_y_despierta_al_trabajar() {
        let mut e = engine();
        assert_eq!(e.scene(), SceneId::Duerme);
        e.signal(Signal::ToolsStarted);
        assert_eq!(e.scene(), SceneId::Despierta);
        run(&mut e, 3000);
        assert_eq!(e.scene(), SceneId::Escarba);
    }

    #[test]
    fn dt_se_limita_para_no_saltar_escenas() {
        let mut e = engine();
        e.signal(Signal::ToolsStarted);
        e.tick(60_000); // pestaña oculta mucho tiempo
        assert_eq!(e.frame().t_ms, MAX_DT_MS);
        assert_eq!(e.scene(), SceneId::Despierta);
    }

    #[test]
    fn bug_se_come_y_vuelve_a_escarbar() {
        let mut e = engine();
        e.signal(Signal::ToolsStarted);
        run(&mut e, 3000);
        e.signal(Signal::BugCaught);
        run(&mut e, 50);
        assert_eq!(e.scene(), SceneId::Come);
        run(&mut e, 3000);
        assert_eq!(e.scene(), SceneId::Escarba);
    }

    #[test]
    fn bloqueo_duro_se_enrolla_y_se_desbloquea() {
        let mut e = engine();
        e.signal(Signal::ToolsStarted);
        run(&mut e, 3000);
        e.signal(Signal::HardBlock);
        assert_eq!(e.scene(), SceneId::Enrolla);
        run(&mut e, 2000);
        assert_eq!(e.scene(), SceneId::Bloqueo);
        assert!(e.overlays().contains(&Overlay::Alerta));
        e.signal(Signal::Unblocked);
        run(&mut e, 50);
        assert_eq!(e.scene(), SceneId::Despierta);
        run(&mut e, 3000);
        assert_eq!(e.scene(), SceneId::Escarba);
    }

    #[test]
    fn exito_celebra_y_luego_reposa() {
        let mut e = engine();
        e.signal(Signal::ToolsStarted);
        run(&mut e, 3000);
        e.signal(Signal::ToolsFinished);
        e.signal(Signal::Success);
        run(&mut e, 50);
        assert_eq!(e.scene(), SceneId::Celebra);
        run(&mut e, 3000);
        assert_eq!(e.scene(), SceneId::Reposo);
    }

    #[test]
    fn aprobacion_pone_atento_con_pregunta() {
        let mut e = engine();
        e.signal(Signal::ApprovalRequested);
        run(&mut e, 3000);
        assert_eq!(e.scene(), SceneId::Atento);
        assert!(e.overlays().contains(&Overlay::Pregunta));
    }

    #[test]
    fn caricia_tras_mantener_pulsado() {
        let mut e = engine();
        e.signal(Signal::Click);
        run(&mut e, 3000);
        e.signal(Signal::PressStart);
        run(&mut e, PET_HOLD_MS + 20);
        assert_eq!(e.scene(), SceneId::Caricia);
        e.signal(Signal::PressEnd);
        run(&mut e, 100);
        assert_eq!(e.scene(), SceneId::Reposo);
    }

    #[test]
    fn sin_actividad_se_duerme() {
        let mut e = engine();
        e.signal(Signal::Click);
        run(&mut e, 3000);
        assert_eq!(e.scene(), SceneId::Reposo);
        run(&mut e, IDLE_TO_SLEEP_MS + 8000);
        assert_eq!(e.scene(), SceneId::Duerme);
    }

    #[test]
    fn fundido_solo_al_final_del_cuadro_en_bucle() {
        let mut e = engine();
        e.signal(Signal::ToolsStarted);
        run(&mut e, 3000);
        assert_eq!(e.scene(), SceneId::Escarba);
        let f0 = e.lib.scene(SceneId::Escarba).frames[0];
        // Re-sincroniza al inicio de la escena.
        e.t_ms = 0;
        assert_eq!(e.frame().blend_to, None);
        e.t_ms = f0.ms - BLEND_MS / 2;
        let p = e.frame();
        assert!(p.blend_to.is_some());
        assert!((p.blend - 0.5).abs() < 0.05);
    }

    #[test]
    fn json_con_celda_inexistente_falla() {
        let b = r#"{"box":[{"id":0,"x":0,"y":0,"w":10,"h":10,"cx":5,"foot":9}]}"#;
        let mut s = String::from(r#"{"scenes":{"#);
        let parts: Vec<String> = SceneId::ALL
            .iter()
            .map(|id| format!(r#""{}":{{"loop":true,"frames":[[0,100]]}}"#, id.key()))
            .collect();
        s.push_str(&parts.join(","));
        s.push_str("}}");
        assert!(Library::from_json(b, &s).is_ok());
        let bad = s.replacen("[[0,100]]", "[[7,100]]", 1);
        assert!(matches!(
            Library::from_json(b, &bad),
            Err(LoadError::UnknownCell { .. })
        ));
    }

    #[test]
    fn todas_las_celdas_traen_ancla_de_piedra() {
        let lib = Library::embedded().expect("assets embebidos");
        for c in &lib.cells {
            let g = c.gem.expect("celda sin ancla de piedra");
            assert!(
                g.x > 0.0 && g.x < c.w as f32 && g.y > 0.0 && g.y < c.h as f32,
                "piedra fuera de la celda {}",
                c.id
            );
        }
    }

    #[test]
    fn la_piedra_sigue_al_estado_del_harness() {
        let mut m = Engine::new(Library::embedded().expect("assets embebidos"));
        assert_eq!(m.gem(0.2).state, GemState::Idle);
        m.signal(Signal::ToolsStarted);
        assert_eq!(m.gem(0.2).state, GemState::Working);
        m.signal(Signal::ApprovalRequested);
        assert_eq!(m.gem(0.2).state, GemState::Waiting);
        m.signal(Signal::HardBlock);
        assert_eq!(m.gem(0.2).state, GemState::Blocked);
    }

    #[test]
    fn el_llenado_se_limita() {
        let m = Engine::new(Library::embedded().expect("assets embebidos"));
        assert_eq!(m.gem(1.7).fill, 1.0);
        assert_eq!(m.gem(-0.3).fill, 0.0);
        assert_eq!(m.gem(f32::NAN).fill, 0.0);
    }
}
