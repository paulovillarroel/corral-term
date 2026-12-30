# /// script
# dependencies = ["fonttools", "brotli", "shapely"]
# ///
"""The site's woodcut art, drawn in code: the wordmark, the flock, the sun and the fence.

    uv run tools/site-art/make.py

It writes site/assets/art.svg (symbols, used with <use href="assets/art.svg#sheep">) and the display
font cut down to what the site uses. The wordmark goes inline in index.html and og.html, so it is there from
the first frame, and the rough edges of stamps, tabs and boxes go in style.css as masks. The inks are the page's: --bone, --night, --violet, --fg
and --accent.
Everything is the presentation video's (tools/wild-video, print.js and scenes.js): the sheep
whose head is a terminal and whose face is a prompt, the moon it asks under and the last shot.
"""
import hashlib, io, math, pathlib, random, re
from fontTools import subset
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer
from shapely import affinity as A
from shapely.geometry import LineString, Point, Polygon, box
from shapely.geometry.polygon import orient
from shapely.ops import unary_union

HERE = pathlib.Path(__file__).parent
SITE = HERE.parent.parent / "site" / "assets"
FONT = HERE.parent / "wild-video" / "fonts" / "LondrinaSolid-Black.ttf"   # the one of the video
MONO = instancer.instantiateVariableFont(TTFont(SITE / "fonts" / "jetbrains-mono-latin.woff2"), {"wght": 700})
TAU = math.tau


# ---- the cut: edges that a knife left, the same ones on every run

def h(x, y, s):
    n = math.sin(x * 127.1 + y * 311.7 + s * 74.7) * 43758.5453
    return n - math.floor(n)

def noise(x, y, s):
    i, j = math.floor(x), math.floor(y)
    f, g = x - i, y - j
    f, g = f * f * (3 - 2 * f), g * g * (3 - 2 * g)
    return (h(i, j, s) * (1 - f) + h(i + 1, j, s) * f) * (1 - g) + (h(i, j + 1, s) * (1 - f) + h(i + 1, j + 1, s) * f) * g - 0.5

def rough(shape, amp=3.0, step=5.0, scale=0.11, seed=1):
    def ring(coords):
        line = LineString(coords)
        n = max(6, int(line.length / step))
        pts = [line.interpolate(k / n, normalized=True) for k in range(n)]
        return [(p.x + noise(p.x * scale, p.y * scale, seed) * 2 * amp, p.y + noise(p.x * scale + 40, p.y * scale, seed + 9) * 2 * amp) for p in pts]
    out = []
    for p in getattr(shape, "geoms", [shape]):
        if p.is_empty or p.area < 2: continue
        out.append(Polygon(ring(p.exterior.coords), [ring(i.coords) for i in p.interiors if Polygon(i).area > 3]))
    return out

def d(polys, simplify=0.45, digits=1):
    s = ""
    for p in polys:
        p = p.simplify(simplify)
        for r in [p.exterior, *p.interiors]:
            c = list(r.coords)[:-1]
            s += "M" + "L".join(f"{x:.{digits}f} {y:.{digits}f}".replace(".0 ", " ").removesuffix(".0") for x, y in c) + "Z"
    return s

def path(shape, ink, digits=1, **k):   # digits=0 for what is drawn big: whole units are enough
    return f'<path fill="var(--{ink})" fill-rule="evenodd" d="{d(rough(shape, **k), .45 if digits else .9, digits)}"/>'

def stroke(pts, w):
    return LineString(pts).buffer(w / 2)


# ---- letters as shapes

def text(word, size, gap=0, f=None):
    f = f or TTFont(FONT)
    gs, cmap, k = f.getGlyphSet(), f.getBestCmap(), size / f["head"].unitsPerEm
    x, shapes = 0, []
    for ch in word:
        g = gs[cmap[ord(ch)]]
        pen = DecomposingRecordingPen(gs); g.draw(pen)
        rings, cur = [], []
        for op, a in pen.value:
            if op == "moveTo": cur = [a[0]]
            elif op == "lineTo": cur.append(a[0])
            elif op == "curveTo":
                p0 = cur[-1]
                cur += [tuple((1 - t) ** 3 * p + 3 * t * (1 - t) ** 2 * q + 3 * t * t * (1 - t) * r + t ** 3 * s for p, q, r, s in zip(p0, *a)) for t in (.2, .4, .6, .8, 1)]
            elif op == "qCurveTo":
                p0, off = cur[-1], list(a)
                for i in range(len(off) - 1):
                    c, e = off[i], off[i + 1] if i == len(off) - 2 else tuple((m + n) / 2 for m, n in zip(off[i], off[i + 1]))
                    cur += [tuple((1 - t) ** 2 * p + 2 * t * (1 - t) * q + t * t * r for p, q, r in zip(p0, c, e)) for t in (.25, .5, .75, 1)]
                    p0 = e
            elif op in ("closePath", "endPath") and len(cur) > 2: rings.append(Polygon(cur).buffer(0))
        glyph = Polygon()
        for r in sorted(rings, key=lambda r: -r.area): glyph = glyph.symmetric_difference(r)
        shapes.append(A.translate(A.scale(glyph, k, -k, origin=(0, 0)), x, 0)); x += g.width * k + gap
    return unary_union(shapes)

def mono(word, size, x, y):
    """In JetBrains Mono, its middle at x and its baseline at y."""
    g = text(word, size, f=MONO); return A.translate(g, x - len(word) * size * .3, y)


# ---- the flock

def fleece(rx, ry, n, puffy):
    pts = []
    at = lambda a, k: (math.cos(a) * rx * k, math.sin(a) * ry * k)
    for i in range(n):
        p0, p1, p2 = at(i / n * TAU, 1), at((i + .5) / n * TAU, 1 + puffy), at((i + 1) / n * TAU, 1)
        for t in [k / 10 for k in range(10)]:
            pts.append(tuple((1 - t) ** 2 * a + 2 * t * (1 - t) * b + t * t * c for a, b, c in zip(p0, p1, p2)))
    return Polygon(pts).buffer(0)

def arc(x, y, r, a, b, w=6):
    return stroke([(x + math.cos(a + (b - a) * k / 12) * r, y + math.sin(a + (b - a) * k / 12) * r) for k in range(13)], w)

def sheep(coat="bone", black=False, face=">_", seed=1, flip=False, wool=1, cursor=False):
    fill, line, screen, glyph = ("night", "bone", "violet", "night") if black else (coat, "night", "night", "bone")
    o = []
    side = (lambda g: A.scale(g, -1, 1, origin=(0, 0))) if flip else (lambda g: g)
    put = lambda g, ink, **k: o.append(path(side(g), ink, seed=seed, **k))
    def part(shape, edge=11):
        put(shape.buffer(edge + (6 if black else 0)), "night")
        if black: put(shape.buffer(8), "bone")
        put(shape, fill)
    legs = [(x, stroke([(x, -74), (x, -8)], 15 if not black else 10)) for x in (-34, -6, 58, 86)]
    if black:
        both = unary_union([g for _, g in legs]); put(both.buffer(16), "night"); put(both.buffer(7.5), "bone"); put(both, "night", amp=1.4)
    else: part(unary_union([g for _, g in legs]), 9)
    rx, ry, puffy = (118, 86, .36) if wool else (84, 46, .05)
    cy = -56 - ry * .92
    if wool: part(A.translate(fleece(23, 21, 6, .4), 26 + rx + 6, cy - 12))
    else: part(A.translate(fleece(9, 9, 6, .4), 26 + rx + 6, cy - 12))
    part(A.translate(A.rotate(fleece(rx, ry, 11, puffy), 7, origin=(0, 0)), 26, cy))
    if wool: curls = [arc(26 + u * rx, cy + v * ry, r, .5, 3.9) for u, v, r in ((.02, -.5, 17), (.48, -.36, 15), (.62, .22, 16), (.2, .12, 18), (.36, .66, 13), (-.16, .6, 14))]
    else: curls = [stroke([(26 + u * rx, cy - 16), (26 + u * rx + 9, cy + 6)], 5) for u in (-.1, .25, .6)]
    put(unary_union(curls), line, amp=1.6)
    hx, hy = -84, cy - 26
    ears = [A.translate(A.rotate(A.scale(Point(q * 14, 0).buffer(1), 30, 13), math.degrees(q * .42), origin=(0, 0)), hx + q * 82, hy - 20) for q in (-1, 1)]
    head = unary_union([box(hx - 44, hy - 26, hx + 44, hy + 28).buffer(34), *ears])
    for grow, ink in ((24, "night"), (10, "bone"), (0, screen)): put(head.buffer(grow), ink)
    # the prompt isn't mirrored: it is read
    for i, ch in enumerate(face):
        g = mono(ch, 86, (-hx if flip else hx) + (i - (len(face) - 1) / 2) * 51.6, hy + 27)
        p = path(g, glyph, seed=seed, amp=1.5)
        o.append(p.replace("<path", '<path style="opacity:var(--cursor,1)"') if cursor and ch == "_" else p)
    if wool:
        part(A.translate(fleece(50, 22, 7, .42), hx + 4, hy - 66))
        if black: put(unary_union([arc(hx + 4 + q, hy - 66, 9, .5, 3.6, 5) for q in (-22, 4, 28)]), "bone", amp=1.2)
    return "".join(o)

def meal():
    """The black sheep, turned to the dog's side, with half a backup.csv left."""
    s, eaten, w, h, tx, ty = .74, .52, 360, 330, 84, -122
    teeth = Polygon([(-w, 0), *[(i * 34, 9 if i % 2 else -5) for i in range(-6, 7)], (w, 0), (w, h * 2), (-w, h * 2)])
    at = lambda g: A.translate(A.scale(A.translate(g, 0, -h * eaten - 6).intersection(teeth), s, s, origin=(0, 0)), tx, ty)
    rnd = random.Random(5)
    ink = [box(-w / 2 + 24 + j * 82, 26 + i * 33, -w / 2 + 86 + j * 82, 39 + i * 33) for i in range(6) for j in range(4) if rnd.random() > .12]
    ink += [box(-w / 2, h - 96, w / 2, h - 90), mono("backup.csv", 45, 0, h - 32)]
    return sheep(black=True, seed=8, flip=True) + path(at(box(-w / 2 - 12, -12, w / 2 + 12, h + 12)), "night", seed=3) + path(at(box(-w / 2, 0, w / 2, h)), "bone", seed=3) + path(at(unary_union(ink)), "night", seed=3, amp=.9, step=3)

def tree(seed):
    rnd = random.Random(seed)
    top = A.translate(fleece(92, 104, 9, .28), 0, -190)
    curls = []
    for _ in range(13):
        a, q = rnd.random() * TAU, .75 * math.sqrt(rnd.random()); curls.append(arc(math.cos(a) * 82 * q, -190 + math.sin(a) * 92 * q, 13, .3, 2.9, 4))
    trunk = stroke([(0, 6), (0, -120)], 16)
    return path(trunk.buffer(7), "fg", seed=seed) + path(trunk, "bg", seed=seed) + path(top.buffer(4), "fg", seed=seed) + path(top.buffer(-3.5), "bg", seed=seed) + path(unary_union(curls), "fg", seed=seed, amp=1.4)


# ---- the moon, the sun and the fence

def moon(R=165):
    disc, cuts = Point(0, 0).buffer(R, 64), []
    for x, y, r in ((-65, -60, 23), (30, -95, 13), (78, -22, 31), (-22, 18, 15), (-105, 30, 17), (22, 78, 22)):
        hole = Point(x, y).buffer(r)
        cuts += [box(x - r, y - r + k * 5.4, x + r, y - r + k * 5.4 + 2.6).intersection(hole) for k in range(int(r / 2.7) + 1)] + [arc(x, y, r, .3, 3.6, 3)]
    return path(disc.difference(unary_union(cuts)), "violet", amp=1.5, step=3.5, scale=.2, seed=6)

def stars(w=1000, h=300, n=34):
    rnd, o = random.Random(12), []
    for _ in range(n):
        x, y, q = rnd.uniform(0, w), rnd.uniform(0, h), 3 + 9 * rnd.random() ** 2.4
        o.append(A.translate(A.rotate(Polygon([(math.cos(k * TAU / 8) * (q if k % 2 == 0 else q * .22), math.sin(k * TAU / 8) * (q if k % 2 == 0 else q * .22)) for k in range(8)]), rnd.uniform(-20, 20), origin=(0, 0)), x, y))
    return f'<path fill="var(--fg)" d="{d(o, .05)}"/>'

def sun(R=205, reach=660):
    rnd = random.Random(7)
    o, rays, n = [], [], 27
    for i in range(n):   # each ray opens as it leaves, as wide as a chisel
        a = math.pi - .3 + (math.pi + .6) * (i + .5) / n; w = (.013 if i % 2 else .023) * rnd.uniform(.8, 1.3)
        r0, r1 = R * rnd.uniform(1.16, 1.24), min(reach, R * (1.62 + abs(math.cos(a)) ** 1.6 * rnd.uniform(1.0, 2.6)))   # short over the dog, where the words go
        at = lambda r, q: (math.cos(a + q) * r, math.sin(a + q) * r)
        rays.append(Polygon([at(r0, -w), at(r1 * .94, -w), at(r1, w * .3), at(r1 * .9, w), at(r0, w)]))
    o.append(path(unary_union(rays), "fg", amp=3, step=7, seed=3))
    o.append(path(Point(0, 0).buffer(R, 64), "violet", amp=1.6, step=4, scale=.2, seed=4))
    return "".join(o)

def fence(width=1920, high=300):
    """Two rails over their posts, with knots and nails; its first rail's edge is at 40."""
    rnd = random.Random(3)
    o = []
    def plank(shape, seed, along):
        x0, y0, x1, y1 = shape.bounds
        wide, long = (y1 - y0, x1 - x0) if along else (x1 - x0, y1 - y0)
        kn, kc, cuts, rows = rnd.uniform(.15, .85) * long, wide * rnd.uniform(.3, .7), [], max(2, round(wide / 15))
        for i in range(rows):
            off, a = (i + .5) / rows * wide, -rnd.uniform(0, .2) * long
            while a < long:
                b = min(long, a + rnd.uniform(.12, .5) * min(long, 700)); pts = []
                for k in range(int((b - max(a, 0)) / 26) + 2):
                    q = min(b, max(a, 0) + k * 26); near = math.exp(-((q - kn) / 46) ** 2)
                    v = off + (1 if off > kc else -1) * near * 13 + math.sin(q * .012 + i + seed) * 2.5
                    pts.append((x0 + q, y0 + v) if along else (x0 + v, y0 + q))
                if b - max(a, 0) > 20: cuts.append(stroke(pts, rnd.uniform(1.8, 3.6)))
                a = b + rnd.uniform(14, 60)
        knot = A.translate(A.scale(Point(0, 0).buffer(1), *((15, 7) if along else (7, 15))), x0 + (kn if along else kc), y0 + (kc if along else kn))
        o.append(path(shape.buffer(9, join_style=2), "night", digits=0, amp=2.6, seed=seed, step=9))
        o.append(path(shape.difference(unary_union([*cuts, knot])), "bone", digits=0, amp=2.4, seed=seed, step=9))
    posts = [150 + i * 330 for i in range(6)]
    for i, x in enumerate(posts):
        y = rnd.uniform(-4, 6)
        plank(Polygon([(x - 31, high + 20), (x - 31, y + 34), (x - 15, y + 2), (x + 17, y + 9), (x + 31, y + 34), (x + 31, high + 20)]), 7 + i, False)
    for y in (40, 208):
        for i, (a, b) in enumerate(((-60, 940), (940, 1980))):
            plank(A.rotate(box(a, y, b, y + 54), rnd.uniform(-.25, .25)), 20 + i + y, True)
    o.append(path(unary_union([Point(x + q * 14, y + 27 + q * 9).buffer(5) for x in posts for y in (40, 208) for q in (-1, 1)]), "night", amp=.6, step=4))
    return "".join(o)

def hill(width=1920):
    """What is behind the fence: the ridge, and strokes that follow its slope."""
    rnd = random.Random(9)
    ridge = lambda x: 130 - 60 * math.sin(x * .0034 + 2.6) - 14 * math.sin(x * .017 + 1)
    line = "M" + "L".join(f"{x} {ridge(x):.0f}" for x in range(-20, width + 30, 24))
    strokes = "".join(f"M{x:.0f} {ridge(x) + 9:.0f}q{l * .1:.0f} {l * .5:.0f} {l * .45:.0f} {l:.0f}" for x, l in ((-20 + i * 15 + rnd.uniform(0, 9), rnd.uniform(20, 96)) for i in range(130)))
    return f'<path fill="var(--bg)" d="{line}V460H-20Z"/><path fill="none" stroke="var(--fg)" stroke-width="5" stroke-linejoin="round" d="{line}"/><path fill="none" stroke="var(--fg)" stroke-width="3.4" stroke-linecap="round" d="{strokes}"/>'

def mark():
    """The logo's fence, cut in wood."""
    posts = [box(x, 4, x + 13, 104) for x in (6, 36, 66, 96)]
    rails = [box(0, 27, 116, 39), box(0, 63, 116, 75)]
    return unary_union(posts + rails)


# ---- the wordmark

def worn(shape, n, seed):
    """Specks where the ink didn't take."""
    rnd = random.Random(seed); x0, y0, x1, y1 = shape.bounds
    return shape.difference(unary_union([A.rotate(A.scale(Point(rnd.uniform(x0, x1), rnd.uniform(y0, y1)).buffer(1, 3), rnd.uniform(.5, 2.4), rnd.uniform(.4, 1.1)), rnd.uniform(0, 180)) for _ in range(n)]))

def wordmark():
    word = text("CORRAL", 150, 2)
    x0, y0, x1, y1 = word.bounds
    word = worn(A.translate(word, -x0 + 134, -y0 + 3), 190, 2)
    fence_ = worn(A.translate(A.scale(mark(), 1, (y1 - y0) / 108, origin=(0, 0)), 3, 0), 40, 5)
    cut = lambda g, seed: d(rough(g, amp=2.7, step=3.6, scale=.2, seed=seed), .3)
    b = word.bounds
    return f'<svg class="wordmark" viewBox="0 0 {b[2] + 4:.0f} {b[3] + 4:.0f}" aria-hidden="true"><path class="w-fence" fill="currentColor" fill-rule="evenodd" d="{cut(fence_, 4)}"/><path fill="currentColor" fill-rule="evenodd" d="{cut(word, 2)}"/></svg>'


def symbol(name, box_, body): return f'<symbol id="{name}" viewBox="{box_}">{body}</symbol>\n'

def crook():
    hook = [(60, 300), (60, 90)] + [(60 + 44 - math.cos(a) * 44, 90 - math.sin(a) * 44) for a in [k / 12 * math.pi * 1.25 for k in range(13)]]
    return path(stroke(hook, 34), "night", amp=2.2) + path(stroke(hook, 19), "bone", amp=2.2)

BOX = "-222 -300 440 312"
art = "".join([
    symbol("sheep", BOX, sheep()),
    symbol("sheep-right", "-218 -300 440 312", sheep(flip=True, seed=3)),
    symbol("sheep-violet", "-218 -300 440 312", sheep("violet", seed=5, flip=True, face="-_-")),
    symbol("sheep-dollar", BOX, sheep(seed=11, face="$_")),
    symbol("sheep-shorn", BOX, sheep(seed=13, wool=0, face="-_-")),
    symbol("sheep-black", BOX, sheep(black=True, seed=8, cursor=True)),
    symbol("sheep-eating", "-218 -300 440 330", meal()),
    symbol("moon", "-170 -170 340 340", moon()),
    symbol("stars", "0 0 1000 300", stars()),
    symbol("sun", "-660 -660 1320 900", sun()),
    symbol("tree", "-130 -320 260 330", tree(2)),
    symbol("hill", "0 0 1920 460", hill()),
    symbol("fence", "0 0 1920 300", fence()),
    symbol("corral", "-4 0 124 112", path(mark(), "accent", amp=2.1, step=4, scale=.16, seed=2)),
    symbol("crook", "10 18 160 300", crook()),
])
(SITE / "art.svg").write_text(f'<svg xmlns="http://www.w3.org/2000/svg">\n<!-- Drawn by tools/site-art/make.py -->\n{art}</svg>\n')

# The display font: only the characters of titles and figures, each cut with the same knife as
# the drawings, so its edges are as rough as the video's and stay text.
def rough_font():
    opt = subset.Options(); opt.flavor = "woff2"; opt.layout_features = ["kern"]; opt.hinting = False
    opt.recalc_bounds = True   # the rough letters have more points than the originals: Windows leaves out any over the font's declared maximum
    chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 .,:;!?'’“”()-–+/&%~#mseion"
    f = subset.load_font(str(FONT), opt)
    s = subset.Subsetter(opt); s.populate(text=chars); s.subset(f)
    glyf, cmap = f["glyf"], f.getBestCmap()
    for i, (code, name) in enumerate(sorted(cmap.items())):
        g = A.scale(text(chr(code), f["head"].unitsPerEm), 1, -1, origin=(0, 0))
        if g.is_empty: continue
        rnd = random.Random(code); x0, y0, x1, y1 = g.bounds; n = int(g.area / 22000)
        cx, cy = rnd.uniform(x0, x1), rnd.uniform(y0, y1)   # where this one is worn
        g = g.difference(unary_union([A.scale(Point(rnd.gauss(cx, 110), rnd.gauss(cy, 110)).buffer(1, 2), rnd.uniform(4, 9), rnd.uniform(3, 6)) for _ in range(n)]))
        pen = TTGlyphPen(None)
        for p in rough(g, amp=14, step=16, scale=.032, seed=i % 7):
            p = orient(p.simplify(2.4), -1)
            for ring in (p.exterior, *p.interiors):
                pts = [(round(x), round(y)) for x, y in ring.coords[:-1]]
                pen.moveTo(pts[0]); [pen.lineTo(q) for q in pts[1:]]; pen.closePath()
        glyf[name] = pen.glyph(); glyf[name].recalcBounds(glyf); f["hmtx"][name] = (f["hmtx"][name][0], glyf[name].xMin)
    # A changed copy can't carry the reserved name (SIL OFL), so it goes by the site's own.
    for n in f["name"].names:
        if n.nameID in (1, 3, 4, 6, 16): n.string = "Woodcut" if n.nameID != 6 else "Woodcut-Black"
    f.recalcTimestamp = False; out = io.BytesIO(); subset.save_font(f, out, opt)
    f = TTFont(io.BytesIO(out.getvalue())); most = max(len(getattr(f["glyf"][n], "coordinates", ())) for n in f.getGlyphOrder())
    assert f["maxp"].maxPoints >= most, "letters over the font's declared maximum: Windows won't draw them"
    # Its name carries its content: browsers keep a font for a year (vercel.json), so a changed one needs a new name.
    file = SITE / "fonts" / f"woodcut-{hashlib.sha256(out.getvalue()).hexdigest()[:8]}.woff2"
    for old in (SITE / "fonts").glob("woodcut*.woff2"):
        if old != file: old.unlink()
    file.write_bytes(out.getvalue())
    for page in (*SITE.parent.glob("**/*.html"), SITE / "style.css", HERE / "readme.html"):
        was = page.read_text(); now = re.sub(r"woodcut(-[0-9a-f]{8})?\.woff2", file.name, was)
        if now != was: page.write_text(now)
    return file
WOFF = rough_font()


# ---- the edges of what is stamped: masks that stretch to the box they fill

def mask(w, h, seed, inset=3, amp=1.6, taper=False):
    shape = box(inset, inset, w - inset, h - inset)
    if taper: shape = Polygon([(2, h * .5), (w * .3, inset), (w * .9, inset + 1), (w - 2, h * .45), (w * .82, h - inset - 1), (w * .1, h - inset)])
    p = d(rough(shape, amp=amp, step=5, scale=.13, seed=seed), .3)
    svg = f"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 {w} {h}' preserveAspectRatio='none'><path d='{p}'/></svg>"
    return 'url("data:image/svg+xml,' + svg.replace("<", "%3C").replace(">", "%3E") + '")'

def edge(w=720, h=10):
    """The torn edge of a band: a strip that repeats, so it ends as it starts."""
    y = lambda x: 5 + 7 * noise(x * .11, 0, 5) + 5 * noise(x * .03, 3, 6)
    pts = [(x, y(x) + (y(0) - y(w)) * max(0, (x - w + 60) / 60)) for x in range(0, w + 1, 4)]
    p = "M" + "L".join(f"{x} {v:.1f}" for x, v in pts) + f"V{h}H0Z"
    return "url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='" + f"{w}' height='{h}'%3E%3Cpath d='{p}'/%3E%3C/svg%3E\")"

def put(file, pattern, new):
    s = file.read_text()
    out, n = re.subn(pattern, lambda m: m[1] + new + m[2], s, flags=re.S)
    assert n == 1, (file, pattern, n)
    file.write_text(out)

edges = {"--stamp-1": mask(150, 34, 1), "--stamp-2": mask(150, 34, 2), "--stamp-3": mask(150, 34, 6), "--slab": mask(620, 56, 4, amp=1.4), "--brush": mask(160, 8, 3, inset=1.6, amp=1.1, taper=True), "--edge": edge()}
put(SITE / "style.css", r"(/\* edges: tools/site-art/make.py \*/\n).*?(  /\* end of edges \*/)", "".join(f"  {k}: {v};\n" for k, v in edges.items()))
for page in (SITE.parent / "index.html", SITE / "og.html", HERE / "readme.html"):
    put(page, r'(<!-- The wordmark: tools/site-art/make.py -->\n\s*)<svg class="wordmark".*?</svg>(\n)', wordmark())
for p in (SITE / "art.svg", WOFF): print(p.relative_to(HERE.parent.parent), p.stat().st_size)
