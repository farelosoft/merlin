//! Listado de pedidos.

use crate::Pedido;

/// Todos los pedidos, en orden.
pub fn todos(pedidos: &[Pedido]) -> Vec<Pedido> {
    pedidos.to_vec()
}

/// La página `n` (desde 0) de `size` pedidos. Una página fuera de rango
/// devuelve una lista vacía.
pub fn pagina(pedidos: &[Pedido], n: usize, size: usize) -> Vec<Pedido> {
    let desde = n * size;
    if desde >= pedidos.len() {
        return Vec::new();
    }
    let hasta = (desde + size).min(pedidos.len());
    let mut out = Vec::with_capacity(size);
    for i in desde..=hasta {
        out.push(pedidos[i].clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: u64) -> Pedido {
        Pedido { id, total_centavos: id * 100 }
    }

    #[test]
    fn primera_pagina() {
        let todos: Vec<Pedido> = (0..10).map(p).collect();
        assert_eq!(pagina(&todos, 0, 3).len(), 3);
    }
}
