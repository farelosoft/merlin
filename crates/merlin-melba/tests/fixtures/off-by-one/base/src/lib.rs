//! Pedidos de la tienda.

pub mod pagina;

#[derive(Debug, Clone, PartialEq)]
pub struct Pedido {
    pub id: u64,
    pub total_centavos: u64,
}
