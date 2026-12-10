//! Manolo con el protocolo gráfico Kitty (HU #175, ADR-0022 §2).
//!
//! La hoja chica (`manolo_core::term::SHEET_PNG`) se sube **una vez** con un
//! id fijo; cada cuadro es solo una colocación con el rectángulo de la celda
//! (`a=p` con `x,y,w,h`), unas decenas de bytes. Solo se escribe cuando
//! cambia la celda o el lugar. Al salir se borra la imagen.

use manolo_core::term::SHEET_PNG;
use ratatui::layout::Rect;
use std::io::Write;

/// Id de la hoja de Manolo en la terminal.
const IMAGE: u32 = 0x4d61; // «Ma»
/// Id de su única colocación: colocar otra vez la reemplaza.
const PLACEMENT: u32 = 1;
/// Base64 por trozo (el protocolo pide trozos de hasta 4096 bytes).
const CHUNK: usize = 4096;

/// Dónde y qué celda: lo que se colocó por última vez.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    /// Rectángulo de la pantalla (columnas y filas) donde va Manolo.
    pub area: Rect,
    /// Rectángulo de la celda dentro de la hoja chica, en píxeles.
    pub src: (u32, u32, u32, u32),
}

/// Lo que ya se mandó a la terminal.
#[derive(Debug, Default)]
pub struct Kitty {
    uploaded: bool,
    placed: Option<Spot>,
    /// Alto de una celda de la terminal sobre su ancho (≈ 2).
    cell_ratio: Option<f64>,
}

impl Kitty {
    pub fn new(cell_ratio: Option<f64>) -> Self {
        Self {
            cell_ratio,
            ..Self::default()
        }
    }

    /// Lo que hay que escribir para que la pantalla muestre `want` (o nada).
    /// Vacío si ya está así.
    pub fn sync(&mut self, want: Option<Spot>) -> Vec<u8> {
        let mut out = Vec::new();
        if want == self.placed {
            return out;
        }
        match want {
            Some(spot) => {
                if !self.uploaded {
                    upload(&mut out);
                    self.uploaded = true;
                }
                place(&mut out, spot, self.cell_ratio.unwrap_or(2.0));
            }
            None => hide(&mut out),
        }
        self.placed = want;
        out
    }

    /// Al salir: se borra la imagen y lo que ocupaba en la terminal.
    pub fn close(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        if self.uploaded {
            out.extend_from_slice(format!("\x1b_Ga=d,d=I,i={IMAGE},q=2\x1b\\").as_bytes());
        }
        self.uploaded = false;
        self.placed = None;
        out
    }

    /// La terminal se borró (cambió de tamaño): la próxima vez se coloca
    /// de nuevo aunque nada haya cambiado.
    pub fn forget_placement(&mut self) {
        self.placed = None;
    }

    /// Escribe lo que pida `sync` en `w`.
    pub fn write_to(bytes: &[u8], w: &mut impl Write) -> std::io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        w.write_all(bytes)?;
        w.flush()
    }
}

/// La hoja en PNG, en trozos (`f=100`: la terminal la decodifica).
fn upload(out: &mut Vec<u8>) {
    let data = base64(SHEET_PNG);
    let chunks: Vec<&[u8]> = data.chunks(CHUNK).collect();
    for (i, c) in chunks.iter().enumerate() {
        let more = u8::from(i + 1 < chunks.len());
        if i == 0 {
            out.extend_from_slice(
                format!("\x1b_Ga=t,f=100,t=d,i={IMAGE},q=2,m={more};").as_bytes(),
            );
        } else {
            out.extend_from_slice(format!("\x1b_Gm={more};").as_bytes());
        }
        out.extend_from_slice(c);
        out.extend_from_slice(b"\x1b\\");
    }
}

/// Coloca la celda apoyada abajo y centrada en `spot.area`, sin mover el
/// cursor de la TUI.
fn place(out: &mut Vec<u8>, spot: Spot, ratio: f64) {
    let (x, y, w, h) = spot.src;
    let a = spot.area;
    // Columnas: todo el ancho; filas: las que pide la proporción de la celda.
    let cols = a.width;
    let rows = (f64::from(cols) * f64::from(h) / f64::from(w) / ratio)
        .round()
        .clamp(1.0, f64::from(a.height.max(1)));
    let rows = rows as u16;
    let top = a.y + a.height.saturating_sub(rows);
    out.extend_from_slice(
        format!(
            "\x1b7\x1b[{};{}H\x1b_Ga=p,i={IMAGE},p={PLACEMENT},x={x},y={y},w={w},h={h},c={cols},r={rows},C=1,q=2\x1b\\\x1b8",
            top + 1,
            a.x + 1,
        )
        .as_bytes(),
    );
}

/// Quita la colocación; la hoja sigue en la terminal para la próxima.
fn hide(out: &mut Vec<u8>) {
    out.extend_from_slice(format!("\x1b_Ga=d,d=i,i={IMAGE},p={PLACEMENT},q=2\x1b\\").as_bytes());
}

/// Base64 estándar con relleno.
fn base64(data: &[u8]) -> Vec<u8> {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let sym = |i: u32| A[(i & 63) as usize];
    let mut out = Vec::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let b = |k: usize| u32::from(c.get(k).copied().unwrap_or(0));
        let n = (b(0) << 16) | (b(1) << 8) | b(2);
        out.push(sym(n >> 18));
        out.push(sym(n >> 12));
        out.push(if c.len() > 1 { sym(n >> 6) } else { b'=' });
        out.push(if c.len() > 2 { sym(n) } else { b'=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(x: u16, cell: u32) -> Spot {
        Spot {
            area: Rect::new(x, 2, 24, 12),
            src: (cell * 160, 0, 160, 113),
        }
    }

    fn text(b: &[u8]) -> String {
        String::from_utf8_lossy(b).into_owned()
    }

    #[test]
    fn base64_como_el_estandar() {
        assert_eq!(base64(b""), b"");
        assert_eq!(base64(b"f"), b"Zg==");
        assert_eq!(base64(b"fo"), b"Zm8=");
        assert_eq!(base64(b"foo"), b"Zm9v");
        assert_eq!(base64(b"foobar"), b"Zm9vYmFy");
    }

    #[test]
    fn sube_la_hoja_una_vez_y_cada_cuadro_es_una_colocacion() {
        let mut k = Kitty::new(Some(2.0));
        let first = k.sync(Some(spot(80, 0)));
        let s = text(&first);
        assert_eq!(s.matches("a=t,f=100").count(), 1, "una subida");
        assert!(s.ends_with("m=0;") || s.contains("m=0;"), "último trozo");
        assert!(first.len() > SHEET_PNG.len(), "la hoja entera en base64");
        // Mismo lugar y celda: nada.
        assert!(k.sync(Some(spot(80, 0))).is_empty());
        // Otra celda: solo la colocación, unas decenas de bytes.
        let next = k.sync(Some(spot(80, 1)));
        let s = text(&next);
        assert!(!s.contains("a=t"), "{s}");
        assert!(
            s.contains("a=p,i=19809,p=1,x=160,y=0,w=160,h=113,c=24,r=8"),
            "{s}"
        );
        assert!(next.len() < 120, "{} bytes", next.len());
        // Apoyado abajo: 12 filas de lugar y 8 de dibujo → empieza en la 7.
        assert!(s.starts_with("\x1b7\x1b[7;81H"), "{s:?}");
        assert!(s.ends_with("\x1b8"));
    }

    #[test]
    fn esconder_deja_la_hoja_y_cerrar_la_borra() {
        let mut k = Kitty::new(None);
        assert!(k.close().is_empty(), "sin subir no hay nada que borrar");
        k.sync(Some(spot(0, 0)));
        let s = text(&k.sync(None));
        assert_eq!(s, "\x1b_Ga=d,d=i,i=19809,p=1,q=2\x1b\\");
        assert!(k.sync(None).is_empty());
        // Volver a mostrarlo no la sube otra vez.
        assert!(!text(&k.sync(Some(spot(0, 0)))).contains("a=t"));
        assert_eq!(text(&k.close()), "\x1b_Ga=d,d=I,i=19809,q=2\x1b\\");
        assert!(k.close().is_empty());
    }
}
