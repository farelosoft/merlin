//! Lugares para agentes trabajando (ADR-0012, #55): como mucho `max` turnos
//! corren a la vez; los demás esperan en orden de llegada. El tope cambia
//! en caliente: subirlo despierta a los que esperan; bajarlo no corta a
//! nadie, los que sobran terminan su turno y no se reemplazan.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::oneshot;

#[derive(Debug)]
struct Inner {
    max: usize,
    running: usize,
    waiting: VecDeque<oneshot::Sender<Slot>>,
}

#[derive(Debug, Clone)]
pub struct Slots(Arc<Mutex<Inner>>);

/// Un lugar ocupado; se libera al soltarlo.
#[derive(Debug)]
pub struct Slot(Option<Slots>);

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(slots) = self.0.take() {
            let mut g = slots.lock();
            g.running = g.running.saturating_sub(1);
            slots.wake(&mut g);
        }
    }
}

impl Slots {
    pub fn new(max: usize) -> Self {
        Self(Arc::new(Mutex::new(Inner {
            max: max.max(1),
            running: 0,
            waiting: VecDeque::new(),
        })))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Un lugar ya, si hay; si no, `Err` con la espera (en la cola desde
    /// ahora: soltarla la saca).
    pub fn try_take(&self) -> Result<Slot, oneshot::Receiver<Slot>> {
        let mut g = self.lock();
        if g.running < g.max && g.waiting.is_empty() {
            g.running += 1;
            return Ok(Slot(Some(self.clone())));
        }
        let (tx, rx) = oneshot::channel();
        g.waiting.push_back(tx);
        Err(rx)
    }

    pub fn set_max(&self, max: usize) {
        let mut g = self.lock();
        g.max = max.max(1);
        self.wake(&mut g);
    }

    pub fn max(&self) -> usize {
        self.lock().max
    }

    /// Da los lugares libres a los primeros de la cola. El que ya no espera
    /// (soltó su receptor) se salta, y el lugar pasa al siguiente.
    fn wake(&self, g: &mut Inner) {
        while g.running < g.max {
            let Some(tx) = g.waiting.pop_front() else {
                return;
            };
            g.running += 1;
            if let Err(mut slot) = tx.send(Slot(Some(self.clone()))) {
                // Soltar ese `Slot` volvería a tomar el lock: se desarma.
                slot.0 = None;
                g.running -= 1;
            }
        }
    }

    #[cfg(test)]
    fn running(&self) -> usize {
        self.lock().running
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::panic)]
    use super::*;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("rt")
    }

    #[test]
    fn nunca_hay_mas_que_el_tope_y_se_respeta_el_orden() {
        rt().block_on(async {
            let s = Slots::new(2);
            let a = s.try_take().expect("lugar");
            let b = s.try_take().expect("lugar");
            let mut c = s.try_take().expect_err("lleno");
            let mut d = s.try_take().expect_err("lleno");
            assert_eq!(s.running(), 2);
            assert!(c.try_recv().is_err() && d.try_recv().is_err());
            drop(a);
            let c = c.try_recv().expect("c primero");
            assert!(d.try_recv().is_err(), "d sigue esperando");
            assert_eq!(s.running(), 2);
            drop(b);
            let d = d.await.expect("d después");
            drop((c, d));
            assert_eq!(s.running(), 0);
        });
    }

    #[test]
    fn quien_deja_de_esperar_no_se_queda_con_un_lugar() {
        let s = Slots::new(1);
        let a = s.try_take().expect("lugar");
        let c = s.try_take().expect_err("lleno");
        let mut d = s.try_take().expect_err("lleno");
        drop(c); // se canceló en la cola
        drop(a);
        let d = d.try_recv();
        assert!(d.is_ok(), "el lugar pasa al siguiente");
        assert_eq!(s.running(), 1);
    }

    #[test]
    fn el_tope_cambia_en_caliente() {
        let s = Slots::new(1);
        let a = s.try_take().expect("lugar");
        let mut b = s.try_take().expect_err("lleno");
        s.set_max(2);
        let b = b.try_recv().expect("subir el tope despierta");
        // Bajarlo no corta a nadie; el lugar que se libera no se reemplaza.
        s.set_max(1);
        assert_eq!(s.running(), 2);
        let mut c = s.try_take().expect_err("lleno");
        drop(a);
        assert!(c.try_recv().is_err(), "todavía hay uno de más");
        drop(b);
        assert!(c.try_recv().is_ok());
        assert_eq!(s.max(), 1);
        assert_eq!(Slots::new(0).max(), 1, "como mínimo uno");
    }

    #[test]
    fn con_cola_nadie_se_cuela() {
        let s = Slots::new(1);
        let a = s.try_take().expect("lugar");
        let mut b = s.try_take().expect_err("lleno");
        s.set_max(1);
        drop(a);
        // El lugar es de b, aunque c pida justo ahora.
        assert!(s.try_take().is_err());
        assert!(b.try_recv().is_ok());
    }
}
