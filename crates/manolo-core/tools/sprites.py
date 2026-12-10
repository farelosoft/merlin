"""Genera la hoja de sprites de Manolo (realista), box.json y scenes.json."""
import json, math, random, re, subprocess, os
import numpy as np
from PIL import Image
import real3 as R
import terminal
import costume as C
from real3 import f, bez, poly_d, lattice, pip, K, INK

BASE = R.svg
VB_X, VB_Y, VB_W, VB_H = -24, -70, 524, 370   # margen arriba para el sombrero
GROUND = 262            # línea de las patas en coordenadas del dibujo
SCALE = 1.25            # px por unidad -> celda 655x462
CW, CH = round(VB_W * SCALE), round(VB_H * SCALE)
COLS = 5
OUT = "sheet"
os.makedirs(OUT, exist_ok=True)

CLOSED_EYE = (f'<path d="M367 139 Q379 146 392 138" fill="none" stroke="{INK}" stroke-width="2" stroke-linecap="round"/>'
              f'<path d="M371 142.5 l-1 2.6 M379 144.5 l0 2.8 M386 142.8 l1 2.6" stroke="{INK}" stroke-width="0.9" stroke-linecap="round"/>')
HALF_EYE = (f'<path d="M366 139 Q379 131 393 137 Q380 145 366 139 Z" fill="#0d0907" stroke="{INK}" stroke-width="1.1"/>'
            f'<circle cx="381" cy="137.6" r="1.3" fill="#fff"/>')

GEMS = {}      # nombre de cuadro -> (x, y, ángulo) de la piedra en coordenadas del dibujo
EYES = {"smile": C.EYE_SMILE, "open": C.EYE_OPEN}

def standing(head=0, leg=0, hind=0, tail=0, lift=0, squash=1.0, eyes="smile", tongue=0.0, ear=0, gem_key=None):
    s = re.sub(r'viewBox="[^"]+"', f'viewBox="{VB_X} {VB_Y} {VB_W} {VB_H}"', BASE, count=1)
    a = s.index('<g class="we">'); b = s.index('</g>', a) + 4
    s = s[:a] + EYES[eyes] + s[b:]
    s = s.replace(C.HARD_BROW, C.SOFT_BROW, 1)
    s = s.replace('</defs>', C.DEFS + '</defs>', 1)
    if tongue <= 0:
        s = s.replace('<g class="ge"><path class="wq"', '<g class="ge" display="none"><path class="wq"', 1)
    else:
        s = s.replace('<g class="ge"><path class="wq"', f'<g class="ge" transform="translate(452 205) scale({tongue} 1) translate(-452 -205)"><path class="wq"', 1)
    s = s.replace('<g class="wh">', f'<g class="wh" transform="rotate({head} 340 150)">', 1)
    s = s.replace('<g class="wl">', f'<g class="wl" transform="rotate({leg} 300 178)">', 1)
    s = s.replace('<g class="wk">', f'<g class="wk" transform="rotate({hind} 126 170)">', 1)
    s = s.replace('<g class="wt">', f'<g class="wt" transform="rotate({tail} 70 150)">', 1)
    a = s.index('</defs>') + 7
    s = s[:a] + f'<g transform="translate(0 {GROUND}) scale(1 {squash}) translate(0 {-GROUND - lift})">' + s[a:]
    costume = f'<g transform="rotate({head} 340 150)">{C.face_hair()}{C.hat()}</g>'
    s = s.replace('</svg>', costume + '</g></svg>')
    if gem_key:
        p, ang = C.gem_anchor_standing(head, squash, lift, GROUND)
        GEMS[gem_key] = (p[0], p[1], ang)
    return s

# --------------------------------------------------------------- bola realista
def ball(face=True, eyes="closed", open_amt=0.0):
    random.seed(4)
    cx, cy, Rr = 230, 160, 100
    d = [f'<defs>{R.defs}</defs>']
    btc = bez((cx-0.62*Rr, cy+0.12*Rr), (cx-1.14*Rr, cy+1.2*Rr), (cx+0.48*Rr, cy+1.3*Rr), (cx+0.95*Rr, cy+0.92*Rr), 50)
    seg = np.diff(btc, axis=0); Lp, Rp = [], []
    for k in range(len(btc)):
        j = min(k, len(btc)-2); tan = seg[j]/np.linalg.norm(seg[j]); n = np.array([-tan[1], tan[0]])
        w = 19 * (1 - k/(len(btc)-1))**0.85 + 2.4
        Lp.append(btc[k] + n*w); Rp.append(btc[k] - n*w)
    TP = Lp + Rp[::-1]; T = poly_d(TP)
    rings = []
    for k in range(2, int(len(btc)*0.7), 3):
        tan = seg[k]/np.linalg.norm(seg[k]); n = np.array([-tan[1], tan[0]])
        a = btc[k] + n*20; b = btc[k] - n*20; m = btc[k] + tan*3
        rings.append(f'<path d="M{f(a[0])} {f(a[1])} Q{f(m[0])} {f(m[1])} {f(b[0])} {f(b[1])}" fill="none" stroke="{INK}" stroke-width="1.2"/>')
    d.append(f'<clipPath id="btl"><path d="{T}"/></clipPath><g clip-path="url(#btl)"><path d="{T}" fill="url(#rtail)"/>{"".join(rings)}</g><path d="{T}" fill="none" stroke="{INK}" stroke-width="1.6" stroke-linejoin="round"/>')
    inner = [f'<circle cx="{cx}" cy="{cy}" r="{Rr}" fill="{K["shell"]}"/>']
    inner.append(lattice((cx, cy), (7.4, -5.0), (7.4, 5.0), lambda c: (c[0]-cx)**2 + (c[1]-cy)**2 < (Rr+10)**2, [K["scute"], K["scute_d"], K["scute"]], 0.7, 30))
    us = np.linspace(-0.62, 0.62, 10)
    for i in range(9):
        ua, ub = us[i]*Rr, us[i+1]*Rr
        band = f"M{f(cx+ua)} {cy-Rr-6} Q{f(cx+ua*1.45)} {cy} {f(cx+ua)} {cy+Rr+6} L{f(cx+ub)} {cy+Rr+6} Q{f(cx+ub*1.45)} {cy} {f(cx+ub)} {cy-Rr-6} Z"
        cells = []
        for y in np.arange(cy+4, cy+Rr+4, 4.4):
            t = (y-cy)/Rr; bend = 1 + 0.45*(1-t*t); x = cx + ua*bend - 4
            while x < cx + ub*bend + 4:
                cells.append(f'<path d="M{f(x)} {f(y)} a2.6 3.1 0 0 0 5.2 0" fill="{K["scute"]}" stroke="{INK}" stroke-width="0.5"/>'); x += 5.2
        inner.append(f'<clipPath id="bb{i}"><path d="{band}"/></clipPath><g clip-path="url(#bb{i})"><path d="{band}" fill="url(#rband)"/>{"".join(cells)}</g><path d="{band}" fill="none" stroke="{INK}" stroke-width="1.3"/>')
    inner.append(f'<circle cx="{cx}" cy="{cy}" r="{Rr}" fill="url(#rvol)"/>')
    d.append(f'<clipPath id="bcl"><circle cx="{cx}" cy="{cy}" r="{Rr}"/></clipPath><g transform="rotate(-24 {cx} {cy})"><g clip-path="url(#bcl)">{"".join(inner)}</g></g>')
    d.append(f'<circle cx="{cx}" cy="{cy}" r="{Rr}" fill="none" stroke="{INK}" stroke-width="2.2"/>')
    d.append(f'<path d="M{cx-84} {cy-38} A92 92 0 0 1 {cx-14} {cy-90}" fill="none" stroke="#fff6e6" stroke-width="3" stroke-linecap="round" opacity="0.35"/>')
    if face:
        fx, fy = cx + 0.57*Rr, cy + 0.62*Rr
        d.append(f'<g transform="translate({fx-4} {fy-12}) rotate(-58)"><path d="M0 0 C-9 -6 -10 -30 -2 -40 C6 -32 9 -12 6 0 Z" fill="url(#rskin)" stroke="{INK}" stroke-width="1.3"/><path d="M1 -4 C-4 -11 -4 -26 -1 -33 C2 -26 4 -12 3 -4 Z" fill="#b98a80" opacity="0.75"/></g>')
        head = f"M{fx-28} {fy-4} C{fx-22} {fy-24} {fx+6} {fy-26} {fx+22} {fy-13} C{fx+34} {fy-4} {fx+46} {fy+3} {fx+50} {fy+8} C{fx+50} {fy+15} {fx+34} {fy+17} {fx+16} {fy+15} C{fx-6} {fy+14} {fx-26} {fy+9} {fx-28} {fy-4} Z"
        d.append(f'<path d="{head}" fill="url(#rskin)" stroke="{INK}" stroke-width="1.6"/>')
        cap = f"M{fx-25} {fy-10} C{fx-17} {fy-26} {fx+6} {fy-28} {fx+27} {fy-11} C{fx+10} {fy-14} {fx-6} {fy-12} {fx-25} {fy-10} Z"
        capp = [(fx-25, fy-10), (fx-17, fy-22), (fx, fy-27), (fx+15, fy-22), (fx+27, fy-11), (fx+10, fy-14), (fx-6, fy-12)]
        d.append(f'<clipPath id="bcap"><path d="{cap}"/></clipPath><g clip-path="url(#bcap)"><path d="{cap}" fill="{K["shell"]}"/>' +
                 lattice((fx-26, fy-14), (4.6, -3.0), (4.6, 3.0), lambda c: abs(c[0]-fx) < 34 and fy-32 < c[1] < fy-4, [K["scute"], K["scute_d"]], 0.55, 14) +
                 f'</g><path d="{cap}" fill="none" stroke="{INK}" stroke-width="1.2"/>')
        ex, ey = fx + 4, fy - 1
        if eyes == "closed":
            d.append(f'<path d="M{ex-6} {ey-1} q6 5 12 0" fill="none" stroke="{INK}" stroke-width="1.9" stroke-linecap="round"/>')
        else:
            d.append(f'<ellipse cx="{ex}" cy="{ey}" rx="5.4" ry="{f(4.4*open_amt)}" fill="url(#reye)" stroke="{INK}" stroke-width="1"/><circle cx="{ex+1.6}" cy="{ey-1.2}" r="1.4" fill="#fff"/>'
                     f'<path d="M{ex-7} {ey-2} Q{ex} {ey-8} {ex+8} {ey-3}" fill="none" stroke="{INK}" stroke-width="1.5" stroke-linecap="round"/>')
        d.append(f'<path d="M{fx+44} {fy+2} C{fx+52} {fy} {fx+58} {fy+5} {fx+57} {fy+11} C{fx+55} {fy+17} {fx+46} {fy+17} {fx+43} {fy+12} C{fx+41} {fy+8} {fx+41} {fy+4} {fx+44} {fy+2} Z" fill="#8f7066" stroke="{INK}" stroke-width="1.3"/><ellipse cx="{fx+51}" cy="{fy+10}" rx="1.9" ry="1.3" fill="{INK}"/>')
    d.append(R.foot((cx-0.5*Rr, cy+Rr-6), (1, 0.4), 4, 14))
    # el sombrero queda apoyado encima de la bola, con la piedra visible
    d.append(f'<g transform="translate({BALL_HAT[0]} {BALL_HAT[1]}) rotate({BALL_HAT[2]}) translate(-398 -100)">{C.hat(with_shadow=False)}</g>')
    d[0] = d[0].replace('</defs>', C.DEFS + '</defs>')
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{VB_X} {VB_Y} {VB_W} {VB_H}">{"".join(d)}</svg>'

BALL_HAT = (246, 64, -14)
def ball_gem():
    p = C._rot(C.GEM_CENTER, C.HAT_ROT, C.HAT_PIVOT)
    p = (p[0] + C.HAT_TX - 398, p[1] + C.HAT_TY - 100)
    p = C._rot(p, BALL_HAT[2], (0, 0))
    return (p[0] + BALL_HAT[0], p[1] + BALL_HAT[1], C.HAT_ROT + BALL_HAT[2])

# --------------------------------------------------------------- cuadros
FRAMES = []   # (name, svg)
def add(name, svg): FRAMES.append((name, svg))
def std(**k): return standing(**k).replace('<svg ', '<svg xmlns="http://www.w3.org/2000/svg" ', 1)

add("pie", std(gem_key="pie"))
add("pie_parpadeo", std(gem_key="pie_parpadeo"))
add("atento", std(head=-6, ear=1, eyes="open", gem_key="atento"))
add("atento_parpadeo", std(head=-6, gem_key="atento_parpadeo"))
for i, (lg, hd) in enumerate([(-6, 8), (-20, 10), (-30, 11), (-18, 9)]):
    add(f"escarba_{i}", std(head=hd, leg=lg, hind=2, gem_key=f"escarba_{i}"))
for i, tg in enumerate([0.0, 0.5, 1.0]):
    add(f"come_{i}", std(head=13, tongue=tg, gem_key=f"come_{i}"))
add("celebra_agacha", std(head=6, squash=0.93, tail=4, gem_key="celebra_agacha"))
add("celebra_salto", std(head=-9, tail=-14, lift=20, leg=-12, hind=10, gem_key="celebra_salto"))
add("celebra_cae", std(head=-4, tail=-6, lift=6, squash=1.0, gem_key="celebra_cae"))
add("caricia_0", std(head=-3, gem_key="caricia_0"))
add("caricia_1", std(head=-7, tail=-5, gem_key="caricia_1"))
add("enrolla_0", std(head=12, squash=0.95, tail=6, hind=-6, leg=8, gem_key="enrolla_0"))
add("enrolla_1", std(head=22, squash=0.86, tail=12, hind=-12, leg=16, gem_key="enrolla_1"))
add("bola_duerme", ball(True, "closed"))
add("bola_despierta", ball(True, "open", 0.55))
add("bola_cerrada", ball(False))
for n in ("bola_duerme", "bola_despierta", "bola_cerrada"):
    GEMS[n] = ball_gem()

# render + hoja
cells = []
for name, svg in FRAMES:
    open(f"{OUT}/{name}.svg", "w").write(svg)
render = os.path.join(os.path.dirname(os.path.abspath(__file__)), "render.js")
subprocess.run(["node", render, str(CW), str(CH), OUT] + [n for n, _ in FRAMES], check=True)
for name, _ in FRAMES:
    cells.append(Image.open(f"{OUT}/{name}.png").convert("RGBA"))
rows = math.ceil(len(cells) / COLS)
sheet = Image.new("RGBA", (COLS*CW, rows*CH), (0, 0, 0, 0))
box = []
for i, im in enumerate(cells):
    x, y = (i % COLS)*CW, (i // COLS)*CH
    sheet.paste(im, (x, y))
    bb = im.getbbox() or (0, 0, CW, CH)
    box.append({"id": i, "name": FRAMES[i][0], "x": x, "y": y, "w": CW, "h": CH,
                "cx": round((bb[0]+bb[2])/2), "foot": round((GROUND - VB_Y) * SCALE), "bw": bb[2]-bb[0], "bh": bb[3]-bb[1],
                "gem": {"x": round((GEMS[FRAMES[i][0]][0] - VB_X) * SCALE, 1), "y": round((GEMS[FRAMES[i][0]][1] - VB_Y) * SCALE, 1),
                        "rot": round(GEMS[FRAMES[i][0]][2], 1), "r": round(7.5 * C.GEM_SCALE * SCALE, 1)}})
sheet.save("manolo-sheet.png", optimize=True)
sheet.save("manolo-sheet.webp", quality=88, method=6)
idx = {b["name"]: b["id"] for b in box}

# --------------------------------------------------------------- escenas  [celda, ms]
S = lambda *seq: [[idx[n], ms] for n, ms in seq]
scenes = {
    "duerme":      {"loop": True,  "frames": S(("bola_duerme", 4000))},
    "despierta":   {"loop": False, "frames": S(("bola_despierta", 280), ("bola_duerme", 120), ("bola_despierta", 320), ("enrolla_1", 160), ("enrolla_0", 160), ("pie", 200))},
    "enrolla":     {"loop": False, "frames": S(("pie", 120), ("enrolla_0", 160), ("enrolla_1", 180), ("bola_duerme", 200))},
    "reposo":      {"loop": True,  "frames": S(("pie", 2600), ("pie_parpadeo", 140), ("pie", 1800), ("atento", 900), ("pie", 1200))},
    "atento":      {"loop": True,  "frames": S(("atento", 2200), ("atento_parpadeo", 140), ("atento", 1600))},
    "escarba":     {"loop": True,  "frames": S(("escarba_0", 110), ("escarba_1", 110), ("escarba_2", 120), ("escarba_3", 110))},
    "come":        {"loop": False, "frames": S(("come_0", 220), ("come_1", 90), ("come_2", 160), ("come_1", 90), ("come_0", 180), ("come_1", 90), ("come_2", 160), ("come_1", 90), ("come_0", 240))},
    "celebra":     {"loop": False, "frames": S(("celebra_agacha", 160), ("celebra_salto", 260), ("celebra_cae", 140), ("celebra_agacha", 120), ("celebra_salto", 240), ("celebra_cae", 140), ("pie", 300))},
    "caricia":     {"loop": True,  "frames": S(("caricia_0", 420), ("caricia_1", 420))},
    "bloqueo":     {"loop": True,  "frames": S(("bola_cerrada", 3000))},
}
# overlays que dibuja el motor por escena
overlays = {"duerme": ["zzz"], "escarba": ["tierra"], "come": ["hormigas"], "celebra": ["destellos"],
            "caricia": ["corazones"], "atento": ["pregunta"], "bloqueo": ["alerta"]}
json.dump({"cell": {"w": CW, "h": CH}, "cols": COLS, "foot": round((GROUND - VB_Y)*SCALE), "scale": SCALE, "box": box}, open("box.json", "w"), indent=1)
json.dump({"scenes": scenes, "overlays": overlays}, open("scenes.json", "w"), indent=1)
terminal.generar(sheet, json.load(open("box.json")), ".")
print(len(FRAMES), "cuadros", sheet.size, os.path.getsize("manolo-sheet.webp")//1024, "KB webp", os.path.getsize("manolo-sheet.png")//1024, "KB png")
