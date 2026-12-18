#!/usr/bin/env python3
"""
EnvToys logo generator — reproducible build for the approved Concept A (console tile).

The wordmark letterforms are baked in as outlined SVG paths (no external font,
no font file needed at build or render time).

Outputs (next to this script):
  envtoys-symbol-color.svg      Ink tile, slots cut out (primary on light bg)
  envtoys-symbol-accent.svg    Iris tile, slots cut out (brand accent)
  envtoys-symbol-small.svg      Small-size cut, same long-short-long slots
  envtoys-wordmark.svg         Outlined wordmark only
  envtoys-horizontal.svg        Symbol + wordmark, Ink on light bg
  envtoys-horizontal-reversed.svg  White symbol + white wordmark for dark bg
  envtoys-stacked.svg           Symbol above wordmark, centered
  envtoys-app-icon.svg          Dark tile with Iris console mark

Run:  python build_logo.py
"""
import os

HERE = os.path.dirname(os.path.abspath(__file__))
WORD = "EnvToys"

INK = "#1C1B29"
ACCENT = "#7C6CFF"
DARK = "#15141F"
WHITE = "#FFFFFF"

# ---- Symbol geometry (256 master, locked from approved Concept A) ----
TILE = dict(x=36, y=36, w=184, h=184, rx=40)
SLOTS = [
    dict(x=68, y=64,  w=120, h=26, rx=13),  # top
    dict(x=84, y=115, w=88,  h=26, rx=13),  # middle (inset)
    dict(x=68, y=166, w=120, h=26, rx=13),  # bottom
]
# 小尺寸版沿用同一套 长-短-长 槽位节奏；16px 版进一步加大圆角和槽位间距，避免缩小时糊成一团
SLOTS_SMALL = SLOTS
SLOTS_16 = [
    dict(x=70, y=62,  w=116, h=30, rx=15),
    dict(x=88, y=113, w=80,  h=30, rx=15),
    dict(x=70, y=164, w=116, h=30, rx=15),
]


def rounded_rect(x, y, w, h, rx):
    """Return a rounded-rect subpath in path data."""
    return (
        f"M{x+rx} {y} H{x+w-rx} A{rx} {rx} 0 0 1 {x+w} {y+rx} "
        f"V{y+h-rx} A{rx} {rx} 0 0 1 {x+w-rx} {y+h} H{x+rx} "
        f"A{rx} {rx} 0 0 1 {x} {y+h-rx} V{y+rx} A{rx} {rx} 0 0 1 {x+rx} {y} Z"
    )


def symbol_path(slots):
    d = rounded_rect(TILE["x"], TILE["y"], TILE["w"], TILE["h"], TILE["rx"])
    for s in slots:
        d += " " + rounded_rect(s["x"], s["y"], s["w"], s["h"], s["rx"])
    return d


# ---- Wordmark outlines (frozen as SVG paths; no font dependency) ----
# Each entry: (glyph path data, inner x-offset in outline units).
LETTERS = [
    ('M86 0V700H509V642H150V380H481V322H150V58H513V0Z', 0.00),
    ('M88 0V486H146V396H158Q176 435 217.0 465.5Q258 496 336 496Q389 496 433.0 474.0Q477 452 503.5 407.5Q530 363 530 296V0H470V292Q470 372 430.0 407.0Q390 442 323 442Q248 442 198.0 392.5Q148 343 148 243V0Z', 585.00),
    ('M220 0 38 486H102L262 46H274L434 486H498L316 0Z', 1215.00),
    ('M262 0V642H28V700H560V642H326V0Z', 1769.00),
    ('M310 -14Q236 -14 180.5 17.5Q125 49 94.5 105.5Q64 162 64 237V249Q64 324 94.5 380.5Q125 437 180.5 468.5Q236 500 310 500Q384 500 439.5 468.5Q495 437 525.5 380.5Q556 324 556 249V237Q556 162 525.5 105.5Q495 49 439.5 17.5Q384 -14 310 -14ZM310 40Q396 40 446.0 94.5Q496 149 496 239V247Q496 337 446.0 391.5Q396 446 310 446Q225 446 174.5 391.5Q124 337 124 247V239Q124 149 174.5 94.5Q225 40 310 40Z', 2375.00),
    ('M149 -200V-146H433Q463 -146 463 -116V84H451Q439 60 417.5 38.5Q396 17 361.5 3.5Q327 -10 275 -10Q223 -10 178.5 12.0Q134 34 107.5 78.0Q81 122 81 189V486H141V193Q141 114 181.0 79.0Q221 44 288 44Q363 44 413.0 93.0Q463 142 463 242V486H523V-124Q523 -160 503.5 -180.0Q484 -200 445 -200Z', 3013.00),
    ('M281 -14Q193 -14 130.5 28.0Q68 70 54 167L113 178Q121 125 145.5 94.5Q170 64 205.5 51.0Q241 38 281 38Q341 38 377.5 62.5Q414 87 414 130Q414 174 379.5 191.0Q345 208 288 218L242 226Q196 234 159.0 250.5Q122 267 100.5 295.0Q79 323 79 365Q79 428 128.5 464.0Q178 500 260 500Q343 500 393.5 462.5Q444 425 457 354L401 342Q391 400 353.5 424.0Q316 448 260 448Q205 448 172.0 427.0Q139 406 139 365Q139 325 169.0 306.5Q199 288 251 279L297 271Q347 263 387.0 247.5Q427 232 450.5 204.0Q474 176 474 130Q474 61 422.0 23.5Q370 -14 281 -14Z', 3642.00),
]


def write_svg(name, body, vb, title):
    doc = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" width="{vb.split()[2]}" '
        f'height="{vb.split()[3]}" role="img" aria-labelledby="title">\n'
        f'  <title id="title">{title}</title>\n{body}\n</svg>\n'
    )
    with open(os.path.join(HERE, name), "w", encoding="utf-8") as fh:
        fh.write(doc)
    print("wrote", name)


def symbol_group(fill, slots=SLOTS, transform=""):
    tr = f' transform="{transform}"' if transform else ""
    return (
        f'  <g id="symbol" fill="{fill}" fill-rule="evenodd"{tr}>\n'
        f'    <path d="{symbol_path(slots)}"/>\n'
        f'  </g>'
    )


def wordmark_group(fill, scale, baseline, x0):
    paths = []
    for d, t in LETTERS:
        paths.append(f'      <path transform="translate({t:.2f},0)" d="{d}"/>')
    return (
        f'  <g id="wordmark" fill="{fill}">\n'
        f'    <g transform="translate({x0},{baseline}) scale({scale},{-scale})">\n'
        + "\n".join(paths) + "\n"
        f'    </g>\n'
        f'  </g>'
    )


def main():
    # 1. Color symbol (Ink tile)
    write_svg(
        "envtoys-symbol-color.svg",
        symbol_group(INK),
        "0 0 256 256",
        "EnvToys symbol — Ink console tile",
    )

    # 2. Iris accent symbol
    write_svg(
        "envtoys-symbol-accent.svg",
        symbol_group(ACCENT),
        "0 0 256 256",
        "EnvToys symbol — Iris console tile",
    )

    # 3. Small-size cut
    write_svg(
        "envtoys-symbol-small.svg",
        symbol_group(INK, slots=SLOTS_SMALL),
        "0 0 256 256",
        "EnvToys symbol — small-size cut",
    )

    # 3b. 16 px standalone simplified cut
    write_svg(
        "envtoys-symbol-16px.svg",
        symbol_group(INK, slots=SLOTS_16),
        "0 0 256 256",
        "EnvToys symbol — 16px simplified cut",
    )

    # 4. Wordmark only — standalone
    write_svg(
        "envtoys-wordmark.svg",
        wordmark_group(INK, 0.13, 92, 0),
        "0 0 550 128",
        "EnvToys wordmark",
    )

    # 5. Horizontal lockup (light bg, Ink)
    sym_tr = "translate(36,32) scale(0.75)"
    body_h = symbol_group(INK, transform=sym_tr) + "\n"
    body_h += wordmark_group(INK, 0.104, 164, 240)
    write_svg("envtoys-horizontal.svg", body_h, "0 0 720 256", "EnvToys horizontal lockup")

    # 6. Horizontal reversed (dark bg context)
    body_r = symbol_group(WHITE, transform=sym_tr) + "\n"
    body_r += wordmark_group(WHITE, 0.104, 164, 240)
    write_svg("envtoys-horizontal-reversed.svg", body_r, "0 0 720 256",
              "EnvToys horizontal lockup — reversed on dark")

    # 7. Stacked lockup
    sym_tr_s = "translate(170,28) scale(0.72)"
    body_s = symbol_group(INK, transform=sym_tr_s) + "\n"
    body_s += wordmark_group(INK, 0.12, 306, 5.8)
    write_svg("envtoys-stacked.svg", body_s, "0 0 512 384", "EnvToys stacked lockup")

    # 8. App icon — Dark full-bleed tile, Iris console mark, slots reveal Dark
    app_bg = f'  <rect width="256" height="256" rx="56" fill="{DARK}"/>'
    app_mark = (
        f'  <g id="symbol" fill="{ACCENT}" fill-rule="evenodd" transform="translate(25.6 25.6) scale(0.8)">\n'
        f'    <path d="{symbol_path(SLOTS)}"/>\n'
        f'  </g>'
    )
    write_svg("envtoys-app-icon.svg", app_bg + "\n" + app_mark, "0 0 256 256",
              "EnvToys app icon")


if __name__ == "__main__":
    main()
