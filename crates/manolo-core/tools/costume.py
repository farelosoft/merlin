"""Disfraz de mago de Manolo: cara tierna y sabia, cejas, bigotes, barba y sombrero.

Todo se dibuja en coordenadas del dibujo de pie (el mismo sistema que `real3.svg`).
La piedra del sombrero NO va en la hoja: la dibuja el motor encima (ver `gem_anchor`).
"""
import math
import random

INK = "#2b2119"
WHITE, GREY, SHADE = "#f4efe6", "#c9c2b6", "#9d968b"

# Transformación del sombrero respecto a la cabeza (coordenadas del dibujo).
HAT_TX, HAT_TY, HAT_ROT, HAT_PIVOT = -2, 16, 10, (400, 84)
GEM_CENTER = (402, 78)      # centro de la piedra dentro del sombrero
GEM_SCALE = 1.5             # tamaño relativo de la piedra (radio base 7.5)

DEFS = (
    '<linearGradient id="ghat" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#1c1f40"/>'
    '<stop offset="0.45" stop-color="#3b4180"/><stop offset="1" stop-color="#191b38"/></linearGradient>'
    '<linearGradient id="gbrim" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#3a4079"/>'
    '<stop offset="1" stop-color="#14162e"/></linearGradient>'
    '<linearGradient id="gbeard" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#f6f1e8"/>'
    '<stop offset="1" stop-color="#bdb5a8"/></linearGradient>'
)

# Línea dura de la ceja en el dibujo base: se cambia por una suave.
HARD_BROW = f'<path d="M365 136 Q378 125.5 393 134" fill="none" stroke="{INK}" stroke-width="1.8" stroke-linecap="round"/>'
SOFT_BROW = '<path d="M366 134 Q378 127 392 132" fill="none" stroke="#8a6a5e" stroke-width="0.9" stroke-linecap="round" opacity="0.7"/>'

CROW = ('<path d="M394.5 132 q5 1 7 -2 M395 137 q5 1.5 8 0 M394.5 142 q5 1 7.5 3" fill="none" '
        'stroke="#8a6a5e" stroke-width="0.9" stroke-linecap="round"/>')

# Ojo por defecto (opción 2 aprobada): cerrado en media luna, contento.
EYE_SMILE = (f'<g class="we"><path d="M366 140.5 Q379 130.5 393 139.5" fill="none" stroke="{INK}" stroke-width="2.4" stroke-linecap="round"/>'
             f'<path d="M368 145 Q379 149 390 144.5" fill="none" stroke="{INK}" stroke-width="0.9" stroke-linecap="round" opacity="0.55"/>'
             + CROW + '</g>')
# Ojo abierto y cálido: solo cuando te mira esperando aprobación.
EYE_OPEN = (f'<g class="we"><ellipse cx="379" cy="138" rx="8.4" ry="7.2" fill="url(#reye)" stroke="{INK}" stroke-width="1.1"/>'
            '<circle cx="382.4" cy="135" r="2.8" fill="#fff"/><circle cx="375.8" cy="140.6" r="1.2" fill="#fff" opacity="0.75"/>'
            f'<path d="M369 133 Q379 129.5 390 132" fill="none" stroke="{INK}" stroke-width="1.1" stroke-linecap="round" opacity="0.6"/>'
            f'<path d="M369 143.5 Q379 140.5 389.5 143.2 Q380 150 369 143.5 Z" fill="#d6b6a8" stroke="{INK}" stroke-width="0.9" stroke-opacity="0.6"/>'
            + CROW + '</g>')


def _hairs(rng, n, x0, y0, x1, y1, dx, dy, spread, col, w=(0.7, 1.6), op=(0.55, 0.95), curl=8):
    out = []
    for i in range(n):
        t = i / max(1, n - 1)
        sx = x0 + (x1 - x0) * t + rng.uniform(-1.5, 1.5)
        sy = y0 + (y1 - y0) * t + rng.uniform(-1, 1)
        ex = sx + dx + rng.uniform(-spread, spread)
        ey = sy + dy + rng.uniform(-spread * 0.6, spread * 0.6)
        cx = (sx + ex) / 2 + rng.uniform(-curl, curl)
        cy = (sy + ey) / 2 + rng.uniform(-curl / 2, curl / 2)
        out.append(f'<path d="M{sx:.1f} {sy:.1f} Q{cx:.1f} {cy:.1f} {ex:.1f} {ey:.1f}" fill="none" stroke="{col}" '
                   f'stroke-width="{rng.uniform(*w):.2f}" stroke-linecap="round" opacity="{rng.uniform(*op):.2f}"/>')
    return "".join(out)


def face_hair():
    """Mejilla, sonrisa, cejas, bigotes y barba. Semilla fija: igual en todos los cuadros."""
    rng = random.Random(7)
    cheek = '<ellipse cx="392" cy="162" rx="14" ry="8" fill="#d98c7e" opacity="0.22"/>'
    smile = (f'<path d="M398 194.5 Q391 195 386 188.5" fill="none" stroke="{INK}" stroke-width="1.7" stroke-linecap="round"/>'
             '<path d="M385 186 q-1.5 3 1 5" fill="none" stroke="#8a6a5e" stroke-width="1" stroke-linecap="round"/>')
    brows = (_hairs(rng, 14, 364, 126, 392, 122, 26, -2, 4, WHITE, w=(1.0, 2.0), op=(0.85, 1), curl=4)
             + _hairs(rng, 8, 368, 124, 390, 121, 32, 4, 5, GREY, w=(0.8, 1.4), op=(0.7, 0.9), curl=5))
    whisk = (_hairs(rng, 9, 436, 186, 450, 190, -58, 46, 10, WHITE, w=(0.9, 1.7), op=(0.8, 1), curl=14)
             + _hairs(rng, 6, 444, 188, 456, 192, 26, 52, 8, WHITE, w=(0.8, 1.4), op=(0.7, 0.95), curl=12)
             + _hairs(rng, 5, 438, 184, 448, 188, -40, 30, 8, SHADE, w=(0.6, 1.0), op=(0.6, 0.8)))
    beard = ('<path d="M394 197 Q412 205 430 205 Q442 204 448 200 Q452 216 444 234 Q436 252 424 268 Q418 254 412 250 '
             'Q404 258 398 262 Q400 244 394 230 Q388 214 394 197 Z" fill="url(#gbeard)" opacity="0.92"/>'
             + _hairs(rng, 34, 394, 201, 448, 201, -6, 50, 12, GREY, w=(0.8, 1.5))
             + _hairs(rng, 26, 396, 206, 444, 205, -4, 46, 9, WHITE, w=(0.7, 1.3)))
    return cheek + brows + whisk + smile + beard


def hat(with_shadow=True):
    """Sombrero de mago errante (parche cosido, banda con engaste vacío para la piedra)."""
    px, py = HAT_PIVOT
    g = f'<g transform="translate({HAT_TX} {HAT_TY}) rotate({HAT_ROT} {px} {py})">'
    g += ('<path d="M374 77 C378 44 386 14 391 -10 C395 -32 380 -50 356 -46 C374 -38 390 -26 400 -4 '
          'C410 20 418 48 426 77 Z" fill="url(#ghat)" stroke="#0e0f22" stroke-width="1.6" stroke-linejoin="round"/>')
    g += '<path d="M394 0 Q402 34 400 74" fill="none" stroke="#0e0f22" stroke-width="1" opacity="0.5"/>'
    g += '<path d="M388 18 Q392 22 390 30" fill="none" stroke="#5a62a8" stroke-width="1.2" opacity="0.7"/>'
    g += '<path d="M384 36 l12 -2 l2 11 l-12 2 Z" fill="#5c4a6e" stroke="#0e0f22" stroke-width="0.9"/>'
    g += '<path d="M385 37 l1 3 M389 36.4 l1 3 M393 35.8 l1 3" stroke="#d8cbb0" stroke-width="0.7"/>'
    g += '<path d="M378 70 Q402 76 426 70 L425 79 Q402 85 379 79 Z" fill="#5b3d26" stroke="#0e0f22" stroke-width="1"/>'
    g += '<path d="M379 74.5 Q402 80.5 425.5 74.5" fill="none" stroke="#a88a5a" stroke-width="1" opacity="0.8"/>'
    g += ('<path d="M336 84 Q352 70 402 72 Q452 74 468 88 Q456 98 402 96 Q348 96 336 84 Z" fill="url(#gbrim)" '
          'stroke="#0e0f22" stroke-width="1.6"/>')
    g += '<path d="M344 85 Q402 90 460 88" fill="none" stroke="#5a62a8" stroke-width="0.9" opacity="0.6"/>'
    # engaste (la piedra la pone el motor encima)
    gx, gy = GEM_CENTER
    s = GEM_SCALE
    hexp = " ".join(f"{gx + 7.5 * s * math.cos(math.radians(a)):.1f},{gy + 7.5 * s * math.sin(math.radians(a)):.1f}"
                    for a in range(-90, 270, 60))
    g += f'<polygon points="{hexp}" fill="#2a2633" stroke="#c9a45a" stroke-width="2.2"/>'
    g += '</g>'
    shadow = '<path d="M354 112 Q392 128 440 120 Q420 134 380 132 Q362 128 354 112 Z" fill="#1e140c" opacity="0.16"/>' if with_shadow else ''
    return shadow + g


def gem_svg(color, fill, glow=1.0):
    """Piedra en coordenadas del sombrero (solo para vistas previas; en vivo la dibuja el motor)."""
    gx, gy = GEM_CENTER
    s = GEM_SCALE
    r = 7.5 * s
    pts = [(gx + r * math.cos(math.radians(a)), gy + r * math.sin(math.radians(a))) for a in range(-90, 270, 60)]
    poly = " ".join(f"{x:.1f},{y:.1f}" for x, y in pts)
    h = 2 * r * fill
    px, py = HAT_PIVOT
    return (f'<g transform="translate({HAT_TX} {HAT_TY}) rotate({HAT_ROT} {px} {py})">'
            f'<circle cx="{gx}" cy="{gy}" r="{r * 1.8:.1f}" fill="{color}" opacity="{0.35 * glow:.2f}"/>'
            f'<clipPath id="gclip"><polygon points="{poly}"/></clipPath>'
            f'<rect x="{gx - r}" y="{gy + r - h:.1f}" width="{2 * r}" height="{h:.1f}" fill="{color}" clip-path="url(#gclip)"/>'
            f'<polygon points="{poly}" fill="none" stroke="#c9a45a" stroke-width="2.2"/>'
            f'<path d="M{gx - 4 * s:.1f} {gy - 4.5 * s:.1f} L{gx - 1 * s:.1f} {gy - 6 * s:.1f}" stroke="#fff" stroke-width="1.6" stroke-linecap="round" opacity="0.85"/>'
            '</g>')


def _rot(p, deg, c):
    a = math.radians(deg)
    x, y = p[0] - c[0], p[1] - c[1]
    return (c[0] + x * math.cos(a) - y * math.sin(a), c[1] + x * math.sin(a) + y * math.cos(a))


def gem_anchor_standing(head, squash, lift, ground):
    """Centro y ángulo de la piedra en coordenadas del dibujo para un cuadro de pie."""
    p = _rot(GEM_CENTER, HAT_ROT, HAT_PIVOT)
    p = (p[0] + HAT_TX, p[1] + HAT_TY)
    p = _rot(p, head, (340, 150))
    p = (p[0], (p[1] - ground - lift) * squash + ground)
    return p, HAT_ROT + head
