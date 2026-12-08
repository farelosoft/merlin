//! Precio del carrito.

use crate::Query;

/// Total en centavos.
pub fn total(items: &[u64]) -> u64 {
    items.iter().sum()
}

/// Total con el descuento de la query (`?descuento=15` es 15 %). Sin
/// descuento, el total sin cambios.
pub fn total_con_descuento(items: &[u64], q: &Query<'_>) -> u64 {
    let bruto = total(items);
    match q.get("descuento") {
        None => bruto,
        Some(texto) => {
            let pct: u64 = texto.trim().parse().unwrap();
            bruto - bruto * pct.min(100) / 100
        }
    }
}
