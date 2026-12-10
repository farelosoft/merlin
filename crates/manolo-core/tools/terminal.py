"""Recursos de Manolo para la terminal (ADR-0022), derivados de la hoja grande.

- `manolo-term.png`: hoja chica, mismas celdas que `box.json`, a 160x113 px por celda.
  El protocolo Kitty la recibe tal cual (f=100): merlin no decodifica PNG.
- `manolo-blocks.rgba`: por celda, 24x24 px RGBA crudo (24 columnas x 12 filas con `▀`).
  Alfa cuantizado a 0 o 255: un píxel es Manolo o es el fondo del tema.

`sprites.py` lo llama al final; también corre solo sobre los assets ya generados:
    python3 terminal.py [carpeta-de-assets]
"""
import json, os, sys
from PIL import Image

TERM_W, TERM_H = 160, 113   # celda de la hoja chica
BLK = 24                    # celda en medios bloques: 24x24 px
ALPHA_MIN = 128             # alfa < 128 -> transparente


def cells(sheet, box):
    return [sheet.crop((b["x"], b["y"], b["x"] + b["w"], b["y"] + b["h"])) for b in box["box"]]


def term_sheet(cs, cols):
    rows = (len(cs) + cols - 1) // cols
    out = Image.new("RGBA", (cols * TERM_W, rows * TERM_H), (0, 0, 0, 0))
    for i, c in enumerate(cs):
        out.paste(c.resize((TERM_W, TERM_H), Image.LANCZOS), ((i % cols) * TERM_W, (i // cols) * TERM_H))
    return out


def blocks(cs):
    # Un solo recorte para todas las celdas: el ancla de las patas no se mueve entre cuadros.
    boxes = [c.getbbox() for c in cs if c.getbbox()]
    x0, y0 = min(b[0] for b in boxes), min(b[1] for b in boxes)
    x1, y1 = max(b[2] for b in boxes), max(b[3] for b in boxes)
    w, h = x1 - x0, y1 - y0
    s = BLK / max(w, h)
    nw, nh = max(1, round(w * s)), max(1, round(h * s))
    ox, oy = (BLK - nw) // 2, BLK - nh   # centrado y apoyado abajo
    raw = bytearray()
    for c in cs:
        small = c.crop((x0, y0, x1, y1)).resize((nw, nh), Image.LANCZOS)
        cell = Image.new("RGBA", (BLK, BLK), (0, 0, 0, 0))
        cell.paste(small, (ox, oy))
        px = cell.tobytes()
        for i in range(0, len(px), 4):
            raw += px[i:i + 3] + b"\xff" if px[i + 3] >= ALPHA_MIN else bytes(4)
    return bytes(raw)


def generar(sheet, box, out_dir):
    cs = cells(sheet, box)
    png = os.path.join(out_dir, "manolo-term.png")
    # Paleta de 256 colores con alfa: ~60 KB en vez de ~300 KB en RGBA.
    term_sheet(cs, box["cols"]).quantize(256, method=Image.FASTOCTREE).save(png, optimize=True)
    rgba = os.path.join(out_dir, "manolo-blocks.rgba")
    open(rgba, "wb").write(blocks(cs))
    kb = lambda p: os.path.getsize(p) // 1024
    print(f"terminal: {kb(png)} KB png + {kb(rgba)} KB bloques ({len(cs)} celdas)")


if __name__ == "__main__":
    d = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets")
    generar(Image.open(os.path.join(d, "manolo-sheet.png")).convert("RGBA"),
            json.load(open(os.path.join(d, "box.json"))), d)
