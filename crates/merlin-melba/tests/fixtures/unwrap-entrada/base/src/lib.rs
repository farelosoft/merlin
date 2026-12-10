//! Carrito de compras.

pub mod precio;

/// Parámetros de la query, tal como llegan del cliente HTTP.
pub struct Query<'a> {
    pub pares: Vec<(&'a str, &'a str)>,
}

impl<'a> Query<'a> {
    pub fn get(&self, clave: &str) -> Option<&'a str> {
        self.pares.iter().find(|(k, _)| *k == clave).map(|(_, v)| *v)
    }
}
