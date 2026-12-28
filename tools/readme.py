"""Draws the green cards for the README: python tools/readme.py. The broccoli comes from the sign-in page of the panel."""
import html
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "docs/img"
W = 1000
COLORS = dict(c1="#237a3b", c2="#3fae55", c3="#5fcb70", c4="#a9f0a4", c5="#c5e8a5", c7="#d9ffd0")
BG, CARD, LINE, INK, STEM, SOFT, GREEN = "#0b120d", "#121c15", "#26382b", "#7ee08a", "#c5e8a5", "#8fb296", "#5fcb70"
FONT = "'JetBrains Mono',ui-monospace,SFMono-Regular,Menlo,Consolas,'DejaVu Sans Mono',monospace"


def text(x, y, s, size, fill=INK, weight=400, anchor="start"):
    # The width is fixed in advance: each computer may have another font.
    w = round(len(s) * size * 0.6, 1)
    return (f'<text x="{x}" y="{y}" font-size="{size}" fill="{fill}" font-weight="{weight}" text-anchor="{anchor}" '
            f'textLength="{w}" lengthAdjust="spacingAndGlyphs">{html.escape(s)}</text>')


def save(name, title, w, h, *body):
    (OUT / f"{name}.svg").write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" role="img" font-family="{FONT}">'
        f'<title>{html.escape(title)}</title>' + "".join(body) + "</svg>\n", encoding="utf-8", newline="\n")


def box(w, h, fill=BG, r=12, x=0, y=0):
    return f'<rect x="{x + .5}" y="{y + .5}" width="{w - 1}" height="{h - 1}" rx="{r}" fill="{fill}" stroke="{LINE}"/>'


def broccoli(x0, y0, size):
    page = (ROOT / "src/server/panel/index.html").read_text(encoding="utf-8")
    art = re.search(r'<pre class="big-face"[^>]*>(.*?)</pre>', page, re.S).group(1)
    out, step = [], size * 0.6
    for row, line in enumerate(art.splitlines()):
        col = 0
        for cls, inner, space in re.findall(r'(?:<i class="(c\d)">(.*?)</i>)|( +)', line):
            s = html.unescape(inner) if cls else space
            chars = [(col + i, c) for i, c in enumerate(s) if c != " "]
            if cls and chars:
                xs = " ".join(f"{x0 + i * step:.1f}" for i, _ in chars)
                out.append(f'<text y="{y0 + row * size * 1.15:.1f}" x="{xs}" fill="{COLORS[cls]}">{html.escape("".join(c for _, c in chars))}</text>')
            col += len(s)
    return f'<g font-size="{size}" font-weight="700">{"".join(out)}</g>'


def hero():
    x, h = 530, 436
    save("hero", "Broccolino: your files on your server", W, h, box(W, h, r=16), broccoli(54, 56, 14),
         text(x, 158, "broccolino", 50, STEM, 700),
         f'<rect x="{x + 306}" y="120" width="26" height="44" fill="{INK}"><animate attributeName="opacity" values="1;0" calcMode="discrete" dur="1.1s" repeatCount="indefinite"/></rect>',
         text(x, 208, "Your files on your server.", 21, INK, 600),
         text(x, 252, "$ fast synchronization", 17, SOFT), text(x, 280, "$ Windows, macOS and Linux", 17, SOFT),
         text(x, 308, "$ a panel in the browser", 17, SOFT), text(x, 336, "$ one docker compose up -d", 17, SOFT))


FEATURES = [
    ("speed", "A change in a big file sends", "only the changed piece."),
    ("on every system", "Windows, macOS and Linux:", "the same look everywhere."),
    ("web panel", "Editor, PDF and Office files,", "trash, versions and search."),
    ("sharing", "With people or by a link: with", "a password, expiry and rights."),
    ("webdav", "A network drive with nothing", "to install, also read-only."),
    ("security", "Encrypted connections, separate", "accounts and device keys."),
]


def features():
    cw, ch, gap = 323, 132, 15
    body = []
    for i, (name, a, b) in enumerate(FEATURES):
        x, y = i % 3 * (cw + gap + .5), i // 3 * (ch + gap)
        body += [box(cw, ch, CARD, 10, x, y), text(x + 20, y + 38, "▸", 17, GREEN, 700), text(x + 42, y + 38, name, 19, STEM, 700),
                 text(x + 20, y + 76, a, 14.5), text(x + 20, y + 100, b, 14.5)]
    save("features", "Features: " + "; ".join(f"{n} – {a} {b}" for n, a, b in FEATURES), W, 2 * ch + gap, *body)


def head(name, title):
    save(name, title, W, 62, box(W, 62, CARD, 10), f'<rect width="6" height="62" rx="3" fill="{GREEN}"/>', text(28, 40, "$", 23, GREEN, 700), text(56, 40, title, 23, STEM, 700))


def button(name, title):
    w = round(len(title) * 17 * .6 + 44)
    save(name, title, w, 44, box(w, 44, "#16231a", 8), text(w / 2, 28, title, 17, INK, 700, "middle"))


OUT.mkdir(parents=True, exist_ok=True)
hero()
features()
for n, t in [("server", "installing the server"), ("programs", "programs for the computer"), ("manual", "manual"), ("to-do", "to do")]:
    head(n, t)
for n, t in [("server", "server"), ("programs", "programs"), ("manual", "manual"), ("to-do", "to do")]:
    button("b-" + n, t)
