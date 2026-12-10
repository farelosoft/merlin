//! Listado de pedidos.

use crate::Pedido;

/// Todos los pedidos, en orden.
pub fn todos(pedidos: &[Pedido]) -> Vec<Pedido> {
    pedidos.to_vec()
}
