import math, random
import numpy as np

random.seed(9)
def f(v): return f"{v:.1f}".rstrip('0').rstrip('.')
def bez(p0, p1, p2, p3, n):
    t = np.linspace(0, 1, n)[:, None]
    p0, p1, p2, p3 = map(np.array, (p0, p1, p2, p3))
    return ((1-t)**3)*p0 + 3*((1-t)**2)*t*p1 + 3*(1-t)*(t**2)*p2 + (t**3)*p3
def poly_d(pts): return "M" + " L".join(f"{f(x)} {f(y)}" for x, y in pts) + " Z"
def pip(pt, poly):
    x, y = pt; ins = False
    for i in range(len(poly)):
        x1, y1 = poly[i]; x2, y2 = poly[(i+1) % len(poly)]
        if (y1 > y) != (y2 > y) and x < x1 + (y-y1)*(x2-x1)/(y2-y1): ins = not ins
    return ins

INK = "#2b2119"
K = dict(shell="#a08c74", band="#b39d82", band_hi="#d4c0a4", band_lo="#7d6a55", scute="#b7a185", scute_d="#968167",
         skin="#c7a596", skin_hi="#e3c8ba", skin_lo="#9b7d70", claw="#3a322c", gap="#4a3c30")

defs = f'''<linearGradient id="rband" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="{K["band_lo"]}"/><stop offset="0.35" stop-color="{K["band_hi"]}"/><stop offset="0.7" stop-color="{K["band"]}"/><stop offset="1" stop-color="{K["band_lo"]}"/></linearGradient>
<radialGradient id="rvol" cx="0.5" cy="0.18" r="0.9"><stop offset="0" stop-color="#fff8ec" stop-opacity="0.32"/><stop offset="0.4" stop-color="#fff" stop-opacity="0"/><stop offset="0.85" stop-color="#1e140c" stop-opacity="0.35"/><stop offset="1" stop-color="#1e140c" stop-opacity="0.55"/></radialGradient>
<linearGradient id="rskin" x1="0" y1="0" x2="0.3" y2="1"><stop offset="0" stop-color="{K["skin_hi"]}"/><stop offset="0.6" stop-color="{K["skin"]}"/><stop offset="1" stop-color="{K["skin_lo"]}"/></linearGradient>
<linearGradient id="rlimb" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="{K["skin_lo"]}"/><stop offset="0.5" stop-color="{K["skin_hi"]}"/><stop offset="1" stop-color="{K["skin"]}"/></linearGradient>
<linearGradient id="rclaw" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#6b625a"/><stop offset="1" stop-color="#1b1612"/></linearGradient>
<radialGradient id="reye" cx="0.38" cy="0.35" r="0.7"><stop offset="0" stop-color="#4a3a2e"/><stop offset="1" stop-color="#0a0705"/></radialGradient>
<linearGradient id="rtail" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{K["band_hi"]}"/><stop offset="1" stop-color="{K["band_lo"]}"/></linearGradient>'''

def lattice(origin, a, b, inside, fills, sw=0.7, rng=40):
    a = np.array(a); b = np.array(b); o = np.array(origin); out = []
    for i in range(-rng, rng):
        for j in range(-rng, rng):
            p = o + i*a + j*b
            c = p + (a+b)/2
            if inside(c):
                out.append(f'<path d="{poly_d([p, p+a, p+a+b, p+b])}" fill="{fills[(i*3+j) % len(fills)]}" stroke="{INK}" stroke-width="{sw}"/>')
    return "".join(out)

def claws(base, dirv, n=4, length=16, spread=4.2, curl=0.55):
    bx, by = base; d0 = math.atan2(dirv[1], dirv[0]); out = []
    for i in range(n):
        ang = d0 + math.radians((i - (n-1)/2) * 13)
        dv = np.array([math.cos(ang), math.sin(ang)]); pv = np.array([-dv[1], dv[0]])
        o = np.array([bx, by]) + pv * (i - (n-1)/2) * spread * 0.55
        ln = length * (1 - abs(i - (n-1)/2) * 0.12)
        tip = o + dv * ln + np.array([0, ln * 0.35])
        c_up = o + dv * ln * 0.55 + pv * -3.2 + np.array([0, -2])
        c_dn = o + dv * ln * 0.45 + pv * 1.2 + np.array([0, 2.2])
        w = 2.3
        out.append(f'<path d="M{f(o[0]-pv[0]*w)} {f(o[1]-pv[1]*w)} Q{f(c_up[0])} {f(c_up[1])} {f(tip[0])} {f(tip[1])} Q{f(c_dn[0])} {f(c_dn[1])} {f(o[0]+pv[0]*w)} {f(o[1]+pv[1]*w)} Z" fill="url(#rclaw)" stroke="{INK}" stroke-width="0.7"/>')
    return "".join(out)

def foot(base, dirv, n=4, length=15, far=False):
    bx, by = base
    fill = K["skin_lo"] if far else "url(#rlimb)"
    paw = (f'<path d="M{f(bx-14)} {f(by-6)} C{f(bx-10)} {f(by-12)} {f(bx+4)} {f(by-11)} {f(bx+8)} {f(by-4)} C{f(bx+10)} {f(by+2)} {f(bx+4)} {f(by+5)} {f(bx-4)} {f(by+5)} C{f(bx-12)} {f(by+5)} {f(bx-16)} {f(by)} {f(bx-14)} {f(by-6)} Z" fill="{fill}" stroke="{INK}" stroke-width="1.3"/>'
           + "".join(f'<path d="M{f(bx-6+i*4)} {f(by+4)} l0.6 -4" stroke="{INK}" stroke-width="0.6" opacity="0.5"/>' for i in range(3)))
    out = []
    for i in range(n):
        ox = bx + 2 + i * 3.2; oy = by - 6 + i * 3.4
        ln = length * (1.0 - i * 0.08)
        tx, ty = ox + ln * 0.9, oy + ln * 0.62
        out.append(f'<path d="M{f(ox)} {f(oy-2.4)} Q{f(ox+ln*0.7)} {f(oy-3.4)} {f(tx)} {f(ty)} Q{f(ox+ln*0.42)} {f(oy+2.6)} {f(ox)} {f(oy+2.4)} Z" fill="url(#rclaw)" stroke="{INK}" stroke-width="0.7"/>')
    return paw + "".join(out)

def limb(pts_out, pts_in, fill="url(#rlimb)", wr=()):
    d = poly_d(pts_out + pts_in[::-1])
    return f'<path d="{d}" fill="{fill}" stroke="{INK}" stroke-width="1.5" stroke-linejoin="round"/>' + "".join(
        f'<path d="M{f(a[0])} {f(a[1])} Q{f((a[0]+b[0])/2)} {f((a[1]+b[1])/2+2.5)} {f(b[0])} {f(b[1])}" fill="none" stroke="{INK}" stroke-width="0.7" opacity="0.45"/>' for a, b in wr)

def smooth(pts, n=12):
    pts = np.array(pts, float); out = []
    for i in range(len(pts)-1):
        p0 = pts[max(i-1, 0)]; p1 = pts[i]; p2 = pts[i+1]; p3 = pts[min(i+2, len(pts)-1)]
        for t in np.linspace(0, 1, n, endpoint=False):
            t2, t3 = t*t, t*t*t
            out.append(0.5*((2*p1) + (-p0+p2)*t + (2*p0-5*p1+4*p2-p3)*t2 + (-p0+3*p1-3*p2+p3)*t3))
    out.append(pts[-1]); return [tuple(p) for p in out]

G = []

# ---------------- tail (long, thick base, curls forward under body)
tc = bez((70, 150), (-6, 160), (-14, 262), (160, 288), 70)
seg = np.diff(tc, axis=0); L, R = [], []
for k in range(len(tc)):
    j = min(k, len(tc)-2); tan = seg[j]/np.linalg.norm(seg[j]); n = np.array([-tan[1], tan[0]])
    w = 21 * (1 - k/(len(tc)-1))**0.9 + 1.2
    L.append(tc[k] + n*w); R.append(tc[k] - n*w)
TP = L + R[::-1]
T = poly_d(TP)
tparts = [f'<path d="{T}" fill="url(#rtail)"/>']
for k in range(3, int(len(tc)*0.62), 3):
    tan = seg[k]/np.linalg.norm(seg[k]); n = np.array([-tan[1], tan[0]])
    a = tc[k] + n*26; b = tc[k] - n*26; m = tc[k] + tan*4
    tparts.append(f'<path d="M{f(a[0])} {f(a[1])} Q{f(m[0])} {f(m[1])} {f(b[0])} {f(b[1])}" fill="none" stroke="{INK}" stroke-width="1.3"/>')
    a2 = tc[k+1] + n*26; b2 = tc[k+1] - n*26
    tparts.append(f'<path d="M{f(a2[0])} {f(a2[1])} Q{f(m[0]+tan[0]*1.5)} {f(m[1]+tan[1]*1.5)} {f(b2[0])} {f(b2[1])}" fill="none" stroke="#e8d6bd" stroke-width="0.9" opacity="0.6"/>')
# scaly tip
k0 = int(len(tc)*0.62)
tan0 = seg[k0]/np.linalg.norm(seg[k0])
tparts.append(lattice(tc[k0], tan0*6.5 + np.array([-tan0[1], tan0[0]])*3.2, tan0*6.5 - np.array([-tan0[1], tan0[0]])*3.2,
                      lambda c: pip(tuple(c), TP) and np.linalg.norm(c - tc[0]) > np.linalg.norm(tc[k0]-tc[0]) - 4, [K["scute"], K["scute_d"]], 0.6, 30))
tparts.append(f'<path d="{T}" fill="url(#rvol)" opacity="0.5"/>')
G.append(f'<g class="wt"><clipPath id="rtl"><path d="{T}"/></clipPath><g clip-path="url(#rtl)">{"".join(tparts)}</g><path d="{T}" fill="none" stroke="{INK}" stroke-width="1.8" stroke-linejoin="round"/></g>')

# ---------------- far legs (darker)
far_fill = K["skin_lo"]
G.append(limb(smooth([(318, 190), (324, 214), (334, 234)]), smooth([(340, 188), (344, 212), (352, 230)]), far_fill) + foot((346, 232), (1, 0.4), 4, 12, far=True))
G.append(limb(smooth([(176, 186), (182, 208), (190, 226)]), smooth([(200, 186), (204, 206), (214, 224)]), far_fill) + foot((210, 226), (1, 0.4), 4, 11, far=True))

# ---------------- near legs (under shell)
# hind: thigh -> ankle -> long foot forward
G.append("<g class=\"wk\">" + limb(smooth([(96, 166), (104, 208), (124, 236), (178, 246)]), smooth([(152, 168), (156, 200), (162, 222), (186, 230)]), "url(#rlimb)",
              [((116, 206), (146, 202)), ((126, 222), (152, 216))]) + foot((182, 240), (1, 0.4), 4, 15) + "</g>")
FRONT_LEG = (limb(smooth([(276, 176), (284, 216), (296, 244), (332, 254)]), smooth([(320, 176), (322, 210), (326, 232), (342, 240)]), "url(#rlimb)",
              [((292, 214), (316, 210)), ((298, 230), (320, 226))]) + foot((336, 248), (1, 0.4), 4, 17))
G.append(f'<g class="wl">{FRONT_LEG}</g>')

# ---------------- shell
SHELL_PTS = smooth([(60, 172), (52, 120), (82, 60), (150, 22), (225, 12), (292, 34), (338, 76), (356, 124), (350, 172), (330, 204), (292, 214), (240, 206), (170, 198), (100, 192), (68, 184), (60, 172)], 10)
SHELL = poly_d(SHELL_PTS)
def inside_shell(c): return pip(tuple(c), SHELL_PTS)
REAR_X, FRONT_X, NB = 100, 286, 9
bands_x = np.linspace(REAR_X, FRONT_X, NB + 1)
def top_y(x):
    ys = [p[1] for p in SHELL_PTS if abs(p[0]-x) < 4 and p[1] < 120]
    return min(ys) if ys else 20
S = [f'<path d="{SHELL}" fill="{K["shell"]}"/>']
# rear shield: brick-like rounded scutes in rows following curvature
rows = []
for r_ in range(30):
    y = 30 + r_ * 7.2
    off = (r_ % 2) * 4.6
    x = 40 + off
    while x < REAR_X + 6:
        rows.append(f'<rect x="{f(x)}" y="{f(y)}" width="8.4" height="6.2" rx="2.6" fill="{K["scute"] if random.random() > 0.3 else K["scute_d"]}" stroke="{INK}" stroke-width="0.7"/>')
        x += 9.2
S.append(f'<clipPath id="rrear"><rect x="0" y="0" width="{REAR_X}" height="300"/></clipPath><g clip-path="url(#rrear)">{"".join(rows)}</g>')
# front shield: diamond lattice
S.append(f'<clipPath id="rfront"><rect x="{FRONT_X}" y="0" width="200" height="300"/></clipPath><g clip-path="url(#rfront)">' +
         lattice((FRONT_X, 120), (8.2, -5.6), (8.2, 5.6), lambda c: c[0] > FRONT_X - 10 and inside_shell((c[0]-6, c[1])) or (c[0] > FRONT_X - 10 and inside_shell((c[0]+6, c[1]))), [K["scute"], K["scute_d"], K["scute"]], 0.75) + '</g>')
# bands: puffy rounded ridges
for i in range(NB):
    x0, x1 = bands_x[i], bands_x[i+1]
    yt0, yt1 = top_y(x0) - 6, top_y(x1) - 6
    yb = 222
    bow = 14
    d = (f"M{f(x0)} {f(yt0)} C{f(x0+bow)} {f(yt0+60)} {f(x0+bow)} {f(yb-60)} {f(x0+3)} {f(yb)} L{f(x1+3)} {f(yb)} "
         f"C{f(x1+bow)} {f(yb-60)} {f(x1+bow)} {f(yt1+60)} {f(x1)} {f(yt1)} Z")
    inner = [f'<path d="{d}" fill="url(#rband)"/>']
    ys = 128
    rr = 0; yy = ys
    while yy < yb:
        xx = x0 - 4 + (rr % 2) * 2.6 + bow * 0.7
        while xx < x1 + bow:
            inner.append(f'<path d="M{f(xx)} {f(yy)} a2.6 3.2 0 0 0 5.2 0" fill="{K["scute"]}" stroke="{INK}" stroke-width="0.55"/>')
            xx += 5.2
        yy += 4.4; rr += 1
    inner.append(f'<path d="M{f(x0+4)} {f(ys-4)} C{f(x0+bow*0.7)} {f(ys+2)} {f(x1+bow*0.5)} {f(ys+2)} {f(x1+bow*0.8)} {f(ys-4)}" fill="none" stroke="{INK}" stroke-width="0.8" opacity="0.55"/>')
    S.append(f'<clipPath id="rb{i}"><path d="{d}"/></clipPath><g clip-path="url(#rb{i})">{"".join(inner)}</g>')
    S.append(f'<path d="{d}" fill="none" stroke="{INK}" stroke-width="1.5"/>')
    S.append(f'<path d="M{f(x1-2.2)} {f(yt1+6)} C{f(x1+bow-2.2)} {f(yt1+62)} {f(x1+bow-2.2)} {f(yb-62)} {f(x1+0.8)} {f(yb-4)}" fill="none" stroke="#f1e1c8" stroke-width="1.3" opacity="0.5"/>')
    S.append(f'<path d="M{f(x0+2.4)} {f(yt0+6)} C{f(x0+bow+2.4)} {f(yt0+62)} {f(x0+bow+2.4)} {f(yb-62)} {f(x0+5.4)} {f(yb-4)}" fill="none" stroke="#2b2119" stroke-width="2.2" opacity="0.18"/>')
S.append(f'<path d="{SHELL}" fill="url(#rvol)"/>')
G.append(f'<g class="wb"><clipPath id="rsh"><path d="{SHELL}"/></clipPath><g clip-path="url(#rsh)">{"".join(S)}</g><path d="{SHELL}" fill="none" stroke="{INK}" stroke-width="2.2" stroke-linejoin="round"/>'
         f'<path d="M84 92 C110 46 160 26 222 20" fill="none" stroke="#fff6e6" stroke-width="3" stroke-linecap="round" opacity="0.35"/></g>')

# ---------------- head
H = []
def ear(base, tip, width, far=False):
    bx, by = base; tx, ty = tip
    d = (f"M{f(bx-width/2)} {f(by)} C{f(bx-width*0.9)} {f((by+ty)/2)} {f(tx-width*0.55)} {f(ty+4)} {f(tx)} {f(ty)} "
         f"C{f(tx+width*0.55)} {f(ty+6)} {f(bx+width*0.8)} {f((by+ty)/2)} {f(bx+width/2)} {f(by)} Z")
    inn = (f"M{f(bx-width*0.18)} {f(by-4)} C{f(bx-width*0.5)} {f((by+ty)/2)} {f(tx-width*0.25)} {f(ty+10)} {f(tx)} {f(ty+7)} "
           f"C{f(tx+width*0.25)} {f(ty+12)} {f(bx+width*0.4)} {f((by+ty)/2)} {f(bx+width*0.18)} {f(by-4)} Z")
    fill = K["skin_lo"] if far else "url(#rskin)"
    return (f'<path d="{d}" fill="{fill}" stroke="{INK}" stroke-width="1.6"/>'
            f'<path d="{inn}" fill="#b98a80" opacity="{0.5 if far else 0.75}" stroke="{INK}" stroke-width="0.8"/>')
H.append(ear((404, 98), (424, 40), 26, far=True))
HEAD_PTS = smooth([(338, 92), (360, 76), (392, 74), (412, 88), (424, 112), (440, 150), (456, 182), (462, 198), (452, 206), (432, 204), (404, 194), (378, 182), (352, 172), (336, 150), (332, 118), (338, 92)], 10)
HEAD = poly_d(HEAD_PTS)
H.append(f'<path d="{HEAD}" fill="url(#rskin)" stroke="{INK}" stroke-width="2"/>')
CAP_PTS = smooth([(342, 98), (362, 80), (394, 78), (414, 94), (428, 124), (442, 156), (432, 150), (412, 132), (390, 122), (366, 120), (346, 126), (340, 112), (342, 98)], 10)
CAP = poly_d(CAP_PTS)
H.append(f'<clipPath id="rcap"><path d="{CAP}"/></clipPath><g clip-path="url(#rcap)"><path d="{CAP}" fill="{K["shell"]}"/>' +
         lattice((340, 110), (6.4, -4.2), (6.4, 4.2), lambda c: any(pip((c[0]+dx, c[1]+dy), CAP_PTS) for dx, dy in ((0,0),(5,0),(-5,0),(0,4),(0,-4))), [K["scute"], K["scute_d"], K["scute"]], 0.65, 30) +
         f'<path d="{CAP}" fill="url(#rvol)" opacity="0.7"/></g><path d="{CAP}" fill="none" stroke="{INK}" stroke-width="1.5"/>')
# facial fold from eye to snout
H.append(f'<path d="M378 150 C400 160 420 168 440 182" fill="none" stroke="{INK}" stroke-width="1.1" opacity="0.6"/>')
H.append(f'<path d="M360 160 C380 172 404 184 430 198" fill="none" stroke="{K["skin_lo"]}" stroke-width="4" opacity="0.35" stroke-linecap="round"/>')
# eye (realistic almond, friendly)
H.append(f'<path d="M366 138 Q378 128 392 136 Q380 146 366 138 Z" fill="#7a5f52" opacity="0.5"/>')
H.append(f'<g class="we"><ellipse cx="379" cy="137.5" rx="7.4" ry="6" fill="url(#reye)" stroke="{INK}" stroke-width="1.1"/><circle cx="381.6" cy="135" r="2.3" fill="#fff"/><circle cx="376.4" cy="140" r="0.9" fill="#fff" opacity="0.7"/></g>')
H.append(f'<path d="M365 136 Q378 125.5 393 134" fill="none" stroke="{INK}" stroke-width="1.8" stroke-linecap="round"/>')
H.append(f'<path d="M368 143 Q379 148 390 142" fill="none" stroke="{INK}" stroke-width="0.8" opacity="0.5"/>')
# nose & mouth
H.append(f'<path d="M448 186 C458 182 468 188 468 196 C468 204 456 208 448 204 C442 200 442 190 448 186 Z" fill="#8f7066" stroke="{INK}" stroke-width="1.6"/>'
         f'<ellipse cx="459" cy="197" rx="2.4" ry="1.7" fill="{INK}"/><path d="M451 189 q5 -2 9 1" fill="none" stroke="#fff" stroke-width="1" opacity="0.35"/>')
H.append(f'<path d="M446 206 C430 208 410 204 392 196" fill="none" stroke="{INK}" stroke-width="1.4" stroke-linecap="round"/>')
H.append('<g class="ge"><path class="wq" d="M452 205 Q468 214 486 210" fill="none" stroke="#e0789a" stroke-width="2.8" stroke-linecap="round"/></g>')
# near ear (in front of cap)
H.append(ear((362, 102), (368, 36), 30))
# neck shadow under shield
G.append(f'<path d="M330 120 C338 150 340 172 336 184 L356 180 C352 160 350 136 344 118 Z" fill="{K["skin_lo"]}"/>')
G.append(f'<g class="wh">{"".join(H)}</g>')

svg = (f'<svg viewBox="-24 0 524 300" width="780" height="447" role="img" aria-label="Manolo, armadillo de nueve bandas realista">'
       f'<defs>{defs}</defs>' + "\n".join(G) + '</svg>')
open("real3_frag.svg", "w").write(svg)
std = svg.replace('<svg ', '<svg xmlns="http://www.w3.org/2000/svg" ', 1)
open("real3.svg", "w").write(std)
print(len(svg))
