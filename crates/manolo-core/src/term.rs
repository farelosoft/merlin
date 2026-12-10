//! Arte de Manolo pre-escalado para la terminal (ADR-0022).
//!
//! Los genera `tools/terminal.py` desde la hoja grande, con las mismas celdas que
//! `box.json`. La hoja grande de la web no se embebe: estos dos recursos son todo
//! lo que la TUI lleva en el binario, y ninguno necesita un decodificador.

use crate::CellBox;

/// Hoja chica en PNG para el protocolo gráfico Kitty (`f=100`): se envía tal cual.
pub const SHEET_PNG: &[u8] = include_bytes!("../assets/manolo-term.png");
/// Ancho de una celda de [`SHEET_PNG`] en píxeles.
pub const SHEET_CELL_W: u32 = 160;
/// Alto de una celda de [`SHEET_PNG`] en píxeles.
pub const SHEET_CELL_H: u32 = 113;

/// Lado de una celda en medios bloques: 24×24 px = 24 columnas × 12 filas con `▀`.
pub const BLOCK_PX: usize = 24;
/// Bytes de una celda en [`BLOCKS`] (RGBA).
pub const BLOCK_BYTES: usize = BLOCK_PX * BLOCK_PX * 4;
/// Celdas en medios bloques, una tras otra, RGBA crudo por filas.
/// El alfa es 0 (fondo del tema) o 255 (Manolo).
pub const BLOCKS: &[u8] = include_bytes!("../assets/manolo-blocks.rgba");

/// Píxeles RGBA de la celda `cell` en medios bloques, o `None` si no existe.
pub fn block_cell(cell: u16) -> Option<&'static [u8]> {
    let start = usize::from(cell).checked_mul(BLOCK_BYTES)?;
    BLOCKS.get(start..start + BLOCK_BYTES)
}

/// Rectángulo `(x, y, w, h)` de una celda dentro de [`SHEET_PNG`], para colocarla
/// con el protocolo Kitty (`a=p` con `x,y,w,h`).
pub fn sheet_rect(c: &CellBox) -> (u32, u32, u32, u32) {
    let col = c.x / c.w.max(1);
    let row = c.y / c.h.max(1);
    (
        col * SHEET_CELL_W,
        row * SHEET_CELL_H,
        SHEET_CELL_W,
        SHEET_CELL_H,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Library;

    /// Ancho y alto del PNG, leídos del encabezado IHDR (sin decodificar).
    fn png_size(png: &[u8]) -> (u32, u32) {
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "firma PNG");
        assert_eq!(&png[12..16], b"IHDR");
        let be = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        (be(&png[16..20]), be(&png[20..24]))
    }

    #[test]
    fn hoja_chica_tiene_las_celdas_de_box_json() {
        let lib = Library::embedded().expect("assets embebidos");
        let (w, h) = png_size(SHEET_PNG);
        for c in &lib.cells {
            let (x, y, cw, ch) = sheet_rect(c);
            assert!(
                x + cw <= w && y + ch <= h,
                "celda {} fuera de la hoja",
                c.id
            );
        }
        let cols = w / SHEET_CELL_W;
        let rows = (lib.cells.len() as u32).div_ceil(cols);
        assert_eq!((w, h), (cols * SHEET_CELL_W, rows * SHEET_CELL_H));
    }

    #[test]
    fn bloques_tienen_las_celdas_de_box_json() {
        let lib = Library::embedded().expect("assets embebidos");
        assert_eq!(BLOCKS.len(), lib.cells.len() * BLOCK_BYTES);
        for c in &lib.cells {
            let px = block_cell(c.id).expect("celda en bloques");
            assert!(
                px.as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p[3] == 0 || p[3] == 255),
                "alfa cuantizado en la celda {}",
                c.id
            );
            assert!(
                px.as_chunks::<4>().0.iter().any(|p| p[3] == 255),
                "la celda {} está vacía",
                c.id
            );
        }
        assert_eq!(block_cell(lib.cells.len() as u16), None);
    }

    #[test]
    fn recursos_de_terminal_pesan_menos_de_300_kb() {
        assert!(SHEET_PNG.len() + BLOCKS.len() < 300 * 1024);
    }
}
