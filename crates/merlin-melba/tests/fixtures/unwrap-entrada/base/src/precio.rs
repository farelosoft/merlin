//! Precio del carrito.

/// Total en centavos.
pub fn total(items: &[u64]) -> u64 {
    items.iter().sum()
}
