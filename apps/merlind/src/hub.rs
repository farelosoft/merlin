//! Un canal `broadcast` por sesión. El agente publica sin esperar: si un
//! suscriptor no lee, el canal lo marca atrasado y nadie más se entera.

use merlin_domain::SessionId;
use merlin_protocol::wire::ServerMsg;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::broadcast;

/// Lo que viaja por el canal: compartido, sin copiar el payload por cliente.
pub type Live = Arc<ServerMsg>;

#[derive(Debug)]
pub struct Hub {
    cap: usize,
    channels: Mutex<HashMap<SessionId, broadcast::Sender<Live>>>,
}

impl Hub {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            channels: Mutex::default(),
        }
    }

    /// Emisor de la sesión (lo crea si no existe).
    pub fn sender(&self, session: SessionId) -> broadcast::Sender<Live> {
        let mut map = self.channels.lock().unwrap_or_else(PoisonError::into_inner);
        map.entry(session)
            .or_insert_with(|| broadcast::channel(self.cap).0)
            .clone()
    }

    pub fn subscribe(&self, session: SessionId) -> broadcast::Receiver<Live> {
        self.sender(session).subscribe()
    }

    /// Suelta el canal si ya nadie lo usa (ni suscriptores ni agente vivo):
    /// una sesión vieja que alguien consultó no queda ocupando memoria.
    pub fn release(&self, session: SessionId, live: bool) {
        if live {
            return;
        }
        let mut map = self.channels.lock().unwrap_or_else(PoisonError::into_inner);
        if map.get(&session).is_some_and(|tx| tx.receiver_count() == 0) {
            map.remove(&session);
        }
    }
}
