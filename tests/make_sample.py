"""Generate tests/sample-set.pdf: a small 4-sheet drawing set (G, A, S, M)
with bookmarks, a title block, grids, walls and hatching, plus
tests/sample-set-rev1.pdf, an earlier revision with a few differences for
the compare screens. Used by the CI smoke test.
Run: python3 tests/make_sample.py"""
import math
import zlib

W, H = 2592, 1728  # 36" x 24" sheets, in points

SHEETS = [
    ("G-001", "COVER SHEET"),
    ("A-101", "FIRST FLOOR PLAN"),
    ("S-201", "FOUNDATION PLAN"),
    ("M-301", "MECHANICAL PLAN"),
]


def esc(t):
    return t.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")


def text(x, y, size, t, bold=False):
    font = "/F2" if bold else "/F1"
    return f"BT {font} {size} Tf {x:.1f} {y:.1f} Td ({esc(t)}) Tj ET\n"


def rect(x, y, w, h, lw=1.0):
    return f"{lw} w {x:.1f} {y:.1f} {w:.1f} {h:.1f} re S\n"


def line(x1, y1, x2, y2, lw=0.5):
    return f"{lw} w {x1:.1f} {y1:.1f} m {x2:.1f} {y2:.1f} l S\n"


def circle(cx, cy, r, lw=0.8):
    k = 0.5523 * r
    return (f"{lw} w {cx + r:.1f} {cy:.1f} m "
            f"{cx + r:.1f} {cy + k:.1f} {cx + k:.1f} {cy + r:.1f} {cx:.1f} {cy + r:.1f} c "
            f"{cx - k:.1f} {cy + r:.1f} {cx - r:.1f} {cy + k:.1f} {cx - r:.1f} {cy:.1f} c "
            f"{cx - r:.1f} {cy - k:.1f} {cx - k:.1f} {cy - r:.1f} {cx:.1f} {cy - r:.1f} c "
            f"{cx + k:.1f} {cy - r:.1f} {cx + r:.1f} {cy - k:.1f} {cx + r:.1f} {cy:.1f} c S\n")


def sheet(num, title, idx, rev):
    c = "0 0 0 RG 0 0 0 rg 1 J 1 j\n"
    c += rect(36, 36, W - 72, H - 72, 2.5)
    # Title block on the right.
    tb = W - 36 - 360
    c += rect(tb, 36, 360, H - 72, 1.5)
    c += line(tb, 300, W - 36, 300, 1.0)
    c += line(tb, 520, W - 36, 520, 1.0)
    c += text(tb + 20, 1500, 22, "RED-BEAM SAMPLE PROJECT", True)
    c += text(tb + 20, 1460, 14, "123 EXAMPLE STREET")
    c += text(tb + 20, 470, 16, title, True)
    c += text(tb + 20, 440, 12, "SCALE: 1/8\" = 1'-0\"")
    c += text(tb + 20, 120, 64, num, True)
    c += text(tb + 20, 250, 11, "REV 2   ISSUED FOR PERMIT" if rev == 2 else "REV 1   DESIGN DEVELOPMENT")
    if idx == 0:
        c += text(300, 1100, 72, "SAMPLE PROJECT", True)
        c += text(300, 1000, 28, "DRAWING INDEX")
        for i, (n, t) in enumerate(SHEETS):
            c += text(300, 940 - i * 40, 20, f"{n}    {t}")
        return c
    # Grids: 6 numbered columns, 4 lettered rows; bubbles at the ends.
    x0, x1, y0, y1 = 200, tb - 160, 180, H - 200
    xs = [x0 + i * (x1 - x0) / 5 for i in range(6)]
    ys = [y0 + i * (y1 - y0) / 3 for i in range(4)]
    c += "[12 4 2 4] 0 d\n"
    for i, x in enumerate(xs):
        c += line(x, y0 - 40, x, y1 + 40, 0.4)
    for y in ys:
        c += line(x0 - 40, y, x1 + 40, y, 0.4)
    c += "[] 0 d\n"
    for i, x in enumerate(xs):
        c += circle(x, y1 + 70, 26)
        c += text(x - 7, y1 + 62, 22, str(i + 1))
    for i, y in enumerate(ys):
        c += circle(x0 - 70, y, 26)
        c += text(x0 - 78, y - 8, 22, "ABCD"[i])
    if num.startswith("A"):
        # Exterior walls (double lines) and some rooms.
        c += rect(xs[0], ys[0], xs[5] - xs[0], ys[3] - ys[0], 3.0)
        c += rect(xs[0] + 10, ys[0] + 10, xs[5] - xs[0] - 20, ys[3] - ys[0] - 20, 1.5)
        for i, x in enumerate(xs[1:5]):
            # Rev 1 had the third partition one bay-quarter further east.
            if rev == 1 and i == 2:
                x += (xs[1] - xs[0]) / 4
            c += line(x, ys[0], x, ys[2], 2.0)
        c += line(xs[0], ys[2], xs[5], ys[2], 2.0)
        for i in range(4):
            cx = (xs[i] + xs[i + 1]) / 2
            c += text(cx - 50, (ys[0] + ys[2]) / 2, 16, f"UNIT {i + 101}", True)
            c += text(cx - 30, (ys[0] + ys[2]) / 2 - 22, 12, "850 SF")
        c += text(xs[2], ys[2] + 120, 16, "CORRIDOR" if rev == 2 else "HALL", True)
        c += circle(xs[4] + 120, ys[3] - 120, 34)
        c += line(xs[4] + 86, ys[3] - 120, xs[4] + 154, ys[3] - 120, 0.8)
        c += text(xs[4] + 112, ys[3] - 110, 14, "5")
        c += text(xs[4] + 96, ys[3] - 142, 12, "A-501")
    elif num.startswith("S"):
        for x in xs:
            for y in ys:
                c += f"0.6 g {x - 14:.1f} {y - 14:.1f} 28 28 re f 0 g\n"
        c += rect(xs[0], ys[0], xs[5] - xs[0], ys[3] - ys[0], 4.0)
        # Hatched slab edge.
        for i in range(0, 600 if rev == 2 else 300, 12):
            c += line(xs[0] + i, ys[0], xs[0] + i + 40, ys[0] + 40, 0.3)
        c += text(xs[1], ys[1] + 30, 14, "F1  4'-0\" x 4'-0\" x 1'-6\" FOOTING", True)
    else:
        for i in range(5):
            y = ys[1] + 30 + i * 6
            c += line(xs[0] + 40, y, xs[5] - 40, y, 0.6 if i % 2 else 1.2)
        for x in xs[1:5] if rev == 2 else xs[1:4]:
            c += rect(x - 30, ys[1] + 20, 60, 50, 1.0)
            c += text(x - 22, ys[1] + 80, 11, "SD-1")
        c += text(xs[0] + 40, ys[1] + 110, 14, "24x12 SUPPLY DUCT", True)
    return c



def cloud(x0, y0, x1, y1, arc=18.0):
    """A revision cloud as Revit draws it: arcs bulging outward around a box."""
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]
    out = f"1.2 w {x0:.1f} {y0:.1f} m\n"
    for (ax, ay), (bx, by) in zip(corners, corners[1:]):
        n = max(1, round(math.hypot(bx - ax, by - ay) / arc))
        for k in range(n):
            px, py = ax + (bx - ax) * k / n, ay + (by - ay) * k / n
            qx, qy = ax + (bx - ax) * (k + 1) / n, ay + (by - ay) * (k + 1) / n
            dx, dy = qx - px, qy - py
            ln = math.hypot(dx, dy)
            nx, ny = dy / ln, -dx / ln
            mx, my = (px + qx) / 2, (py + qy) / 2
            if (mx + nx - cx) ** 2 + (my + ny - cy) ** 2 < (mx - cx) ** 2 + (my - cy) ** 2:
                nx, ny = -nx, -ny
            h = ln * 0.55
            out += f"{px + nx * h:.1f} {py + ny * h:.1f} {qx + nx * h:.1f} {qy + ny * h:.1f} {qx:.1f} {qy:.1f} c\n"
    return out + "S\n"


def delta(x, y, n, size=30):
    """A delta tag: a triangle with the revision number in it."""
    return (f"1.2 w {x:.1f} {y:.1f} m {x + size:.1f} {y:.1f} l {x + size / 2:.1f} {y + size * 0.87:.1f} l h S\n"
            + text(x + size / 2 - 4, y + 6, 14, str(n), True))


def build(rev, sheets=None, name=None, shift=(0, 0), extra=None, bookmarks=True):
    sheets = sheets or SHEETS
    objs = []

    def add(body):
        objs.append(body)
        return len(objs)


    font1 = add(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    font2 = add(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>")
    pages_id = len(objs) + 1 + 2 * len(sheets)  # placeholder index, fixed below
    page_ids = []
    content_ids = []
    for i, (num, title) in enumerate(sheets):
        # Same drawing as that number in the full set (the cover is index 0).
        idx = next((k for k, (n, _) in enumerate(SHEETS) if n == num), max(i, 1))
        body = sheet(num, title, idx, rev)
        if extra and num in extra:
            body += extra[num]
        if shift != (0, 0):
            # Re-plotted: the whole drawing sits elsewhere on the paper.
            body = f"q 1 0 0 1 {shift[0]} {shift[1]} cm\n" + body + "Q\n"
        data = zlib.compress(body.encode("latin-1"))
        content_ids.append(add(b"<< /Length %d /Filter /FlateDecode >>\nstream\n" % len(data) + data + b"\nendstream"))
        page_ids.append(add(b""))  # filled later
    pages_id = add(b"")
    outline_root = add(b"")
    item_ids = [add(b"") for _ in sheets]
    catalog = add(b"")

    for i, pid in enumerate(page_ids):
        objs[pid - 1] = (f"<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 {W} {H}] "
                         f"/Resources << /Font << /F1 {font1} 0 R /F2 {font2} 0 R >> >> "
                         f"/Contents {content_ids[i]} 0 R >>").encode()
    kids = " ".join(f"{p} 0 R" for p in page_ids)
    objs[pages_id - 1] = f"<< /Type /Pages /Kids [{kids}] /Count {len(page_ids)} >>".encode()
    objs[outline_root - 1] = f"<< /Type /Outlines /First {item_ids[0]} 0 R /Last {item_ids[-1]} 0 R /Count {len(item_ids)} >>".encode()
    for i, iid in enumerate(item_ids):
        num, title = sheets[i]
        links = ""
        if i > 0:
            links += f" /Prev {item_ids[i - 1]} 0 R"
        if i + 1 < len(item_ids):
            links += f" /Next {item_ids[i + 1]} 0 R"
        objs[iid - 1] = (f"<< /Title ({num} - {title}) /Parent {outline_root} 0 R{links} "
                         f"/Dest [{page_ids[i]} 0 R /Fit] >>").encode()
    if bookmarks:
        objs[catalog - 1] = f"<< /Type /Catalog /Pages {pages_id} 0 R /Outlines {outline_root} 0 R /PageMode /UseOutlines >>".encode()
    else:
        # Sheets sent one per file usually carry no bookmarks.
        objs[catalog - 1] = f"<< /Type /Catalog /Pages {pages_id} 0 R >>".encode()

    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for i, body in enumerate(objs):
        offsets.append(len(out))
        out += f"{i + 1} 0 obj\n".encode() + body + b"\nendobj\n"
    xref = len(out)
    out += f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode()
    for o in offsets:
        out += f"{o:010d} 00000 n \n".encode()
    out += f"trailer\n<< /Size {len(objs) + 1} /Root {catalog} 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    name = name or ("sample-set.pdf" if rev == 2 else "sample-set-rev1.pdf")
    path = __file__.rsplit("/", 1)[0] + "/" + name
    import os
    os.makedirs(os.path.dirname(path), exist_ok=True)
    open(path, "wb").write(out)
    print(f"wrote {name}: {len(sheets)} sheets, {len(out)} bytes")


for r in (2, 1):
    build(r)
# A partial issue for the project register: one sheet renamed, one new.
# The CD set as issued: S-201's change is clouded (delta 2) and an empty
# cloud sits elsewhere on it; M-301's change is left unclouded.
build(2, None, "sample-cd.pdf", extra={
    "S-201": cloud(470, 150, 860, 255) + delta(866, 256, 2) + cloud(1200, 1300, 1400, 1420) + delta(1406, 1421, 2),
})
# A delta sent as separate one-sheet PDFs (no bookmarks): the sheet number
# comes from the file name; the transmittal page has none.
build(2, [("A-101", "FIRST FLOOR PLAN")], "sample-delta/A-101 First Floor Plan.pdf", bookmarks=False)
build(2, [("A-102", "SECOND FLOOR PLAN")], "sample-delta/A-102.pdf", bookmarks=False)
build(2, [("", "TRANSMITTAL")], "sample-delta/transmittal.pdf", bookmarks=False)
# Plotted 30 pt right and 20 pt lower, to test automatic alignment.
build(2, [("A-101", "FIRST FLOOR PLAN - REVISED"), ("A-102", "SECOND FLOOR PLAN")], "sample-bulletin.pdf", (30, -20))


def build_marked_up():
    """tests/sample-bluebeam.pdf: sheet A-101 with annotations written the
    way Bluebeam Revu writes them (measurements with /IT and /Measure,
    clouds with a border effect, appearance streams), for the importer."""
    objs = []

    def add(body):
        objs.append(body if isinstance(body, bytes) else body.encode("latin-1"))
        return len(objs)

    def ap(stream):
        data = stream.encode("latin-1")
        return add(b"<< /Type /XObject /Subtype /Form /BBox [0 0 2592 1728] /Length %d >>\nstream\n" % len(data) + data + b"\nendstream")

    font1 = add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    font2 = add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>")
    data = zlib.compress(sheet("A-101", "FIRST FLOOR PLAN", 1, 2).encode("latin-1"))
    content = add(b"<< /Length %d /Filter /FlateDecode >>\nstream\n" % len(data) + data + b"\nendstream")
    # 1/8" = 1'-0": 1 pt of paper = 1/72 in = 96/72 in real.
    k = 96.0 / 72.0  # real inches per point
    annots = []

    def poly(pts):
        return " ".join(f"{x:.1f} {y:.1f}" for x, y in pts)

    def bbox(pts, pad=4):
        xs = [p[0] for p in pts]
        ys = [p[1] for p in pts]
        return f"[{min(xs) - pad:.1f} {min(ys) - pad:.1f} {max(xs) + pad:.1f} {max(ys) + pad:.1f}]"

    measure = "<< /Type /Measure /Subtype /RL /R (1 in = 8 ft) /X [<< /U (ft) /C 0.1111 >>] /A [<< /U (sf) /C 1 >>] >>"
    # Area measurement: a 360 x 216 pt rectangle -> 40' x 24' = 960 sf.
    area = [(400, 400), (760, 400), (760, 616), (400, 616)]
    a = ap(f"1 0 0 RG 1 0 0 rg /GS0 gs {poly(area[:1])} m " + " ".join(f"{x} {y} l" for x, y in area[1:]) + " h B")
    annots.append(add(f"<< /Type /Annot /Subtype /Polygon /IT /PolygonDimension /Subj (Drywall Ceiling) /T (estimator) "
                      f"/NM (bb-area-1) /Contents (960.00 sf) /Rect {bbox(area)} /Vertices [{poly(area)}] "
                      f"/C [1 0 0] /IC [1 0 0] /CA 0.5 /BS << /W 2 >> /Measure {measure} /AP << /N {a} 0 R >> >>"))
    # Length measurement: 270 pt -> 30'-0".
    ln = [(400, 300), (670, 300)]
    a = ap("0 0 1 RG 400 300 m 670 300 l S")
    annots.append(add(f"<< /Type /Annot /Subtype /Line /IT /LineDimension /Subj (Length Measurement) /T (estimator) "
                      f"/NM (bb-len-1) /Contents (30'-0\") /Rect {bbox(ln, 10)} /L [{poly(ln)}] /C [0 0 1] "
                      f"/BS << /W 1.5 >> /Measure {measure} /AP << /N {a} 0 R >> >>"))
    # Polylength: 180 + 90 pt -> 20' + 10' = 30'-0".
    pl = [(900, 300), (1080, 300), (1080, 390)]
    a = ap("0 0.5 0 RG 900 300 m 1080 300 l 1080 390 l S")
    annots.append(add(f"<< /Type /Annot /Subtype /PolyLine /IT /PolyLineDimension /Subj (Base Trim) /T (estimator) "
                      f"/NM (bb-poly-1) /Contents (30'-0\") /Rect {bbox(pl)} /Vertices [{poly(pl)}] /C [0 0.5 0] "
                      f"/Measure {measure} /AP << /N {a} 0 R >> >>"))
    # Three count markers.
    for i, (x, y) in enumerate([(900, 700), (960, 700), (1020, 700)]):
        a = ap(f"1 0.5 0 rg {x - 8} {y - 8} 16 16 re f")
        annots.append(add(f"<< /Type /Annot /Subtype /Circle /Subj (Count Measurement) /T (estimator) /NM (bb-count-{i}) "
                          f"/Contents (1) /Rect [{x - 8} {y - 8} {x + 8} {y + 8}] /C [1 0.5 0] /IC [1 0.5 0] /AP << /N {a} 0 R >> >>"))
    # Revision cloud (polygon with a cloudy border effect).
    cl = [(1300, 900), (1600, 900), (1600, 1100), (1300, 1100)]
    a = ap("1 0 0 RG 1300 900 300 200 re S")
    annots.append(add(f"<< /Type /Annot /Subtype /Polygon /IT /PolygonCloud /Subj (Cloud) /T (architect) /NM (bb-cloud-1) "
                      f"/Contents (Revised layout) /Rect {bbox(cl, 20)} /Vertices [{poly(cl)}] /C [1 0 0] /BE << /S /C /I 1 >> "
                      f"/BS << /W 2 >> /AP << /N {a} 0 R >> >>"))
    # Rectangle and ellipse markups.
    a = ap("0.85 0.1 0.38 RG 1300 400 200 120 re S")
    annots.append(add(f"<< /Type /Annot /Subtype /Square /Subj (Rectangle) /T (architect) /NM (bb-rect-1) "
                      f"/Rect [1300 400 1500 520] /C [0.85 0.1 0.38] /BS << /W 3 >> /AP << /N {a} 0 R >> >>"))
    a = ap("0 0 1 RG 1550 400 m 1700 400 l S")
    annots.append(add(f"<< /Type /Annot /Subtype /Circle /Subj (Ellipse) /T (architect) /NM (bb-ell-1) "
                      f"/Rect [1550 400 1700 520] /C [0 0 1] /AP << /N {a} 0 R >> >>"))
    # Text box.
    a = ap("0 0 1 RG 1300 600 260 60 re S")
    annots.append(add(f"<< /Type /Annot /Subtype /FreeText /Subj (Text Box) /T (architect) /NM (bb-text-1) "
                      f"/Contents (VERIFY ALL DIMENSIONS IN FIELD) /DA (0 0 1 rg /Helv 14 Tf) "
                      f"/Rect [1300 600 1560 660] /C [1 1 1] /AP << /N {a} 0 R >> >>"))
    # Callout.
    a = ap("1 0 0 RG 1650 700 200 50 re S 1600 620 m 1650 725 l S")
    annots.append(add(f"<< /Type /Annot /Subtype /FreeText /IT /FreeTextCallout /Subj (Callout) /T (architect) /NM (bb-callout-1) "
                      f"/Contents (PROVIDE BLOCKING) /DA (1 0 0 rg /Helv 12 Tf) /CL [1600 620 1650 725] "
                      f"/RD [0 0 0 0] /Rect [1590 610 1850 750] /AP << /N {a} 0 R >> >>"))
    # Pen (ink).
    ink = [(400, 900), (450, 940), (500, 910), (560, 960)]
    a = ap("0 0 0 RG 400 900 m 450 940 l 500 910 l 560 960 l S")
    annots.append(add(f"<< /Type /Annot /Subtype /Ink /Subj (Pen) /T (architect) /NM (bb-ink-1) "
                      f"/Rect {bbox(ink)} /InkList [[{poly(ink)}]] /C [0 0 0] /AP << /N {a} 0 R >> >>"))
    # Stamp.
    a = ap("0 0.5 0 RG 1700 1200 240 70 re S")
    annots.append(add(f"<< /Type /Annot /Subtype /Stamp /Name /Approved /Subj (Approved) /T (architect) /NM (bb-stamp-1) "
                      f"/Contents (APPROVED) /Rect [1700 1200 1940 1270] /C [0 0.5 0] /AP << /N {a} 0 R >> >>"))
    # Text highlight over "CORRIDOR"-ish area.
    a = ap("1 1 0 rg 1000 1180 200 30 re f")
    annots.append(add(f"<< /Type /Annot /Subtype /Highlight /Subj (Highlight) /T (architect) /NM (bb-hl-1) "
                      f"/Rect [1000 1180 1200 1210] /QuadPoints [1000 1210 1200 1210 1000 1180 1200 1180] /C [1 1 0] "
                      f"/CA 0.4 /AP << /N {a} 0 R >> >>"))

    page = add(f"<< /Type /Page /Parent {len(objs) + 2} 0 R /MediaBox [0 0 {W} {H}] "
               f"/Resources << /Font << /F1 {font1} 0 R /F2 {font2} 0 R >> >> /Contents {content} 0 R "
               f"/Annots [{' '.join(f'{x} 0 R' for x in annots)}] >>")
    pages = add(f"<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>")
    catalog = add(f"<< /Type /Catalog /Pages {pages} 0 R >>")
    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for i, body in enumerate(objs):
        offsets.append(len(out))
        out += f"{i + 1} 0 obj\n".encode() + body + b"\nendobj\n"
    xref = len(out)
    out += f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode()
    for o in offsets:
        out += f"{o:010d} 00000 n \n".encode()
    out += f"trailer\n<< /Size {len(objs) + 1} /Root {catalog} 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    open(__file__.rsplit("/", 1)[0] + "/sample-bluebeam.pdf", "wb").write(out)
    print(f"wrote sample-bluebeam.pdf: {len(annots)} annotations, {len(out)} bytes")


build_marked_up()


def write_pdf(name, objs, catalog):
    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for i, body in enumerate(objs):
        offsets.append(len(out))
        out += f"{i + 1} 0 obj\n".encode() + body + b"\nendobj\n"
    xref = len(out)
    out += f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode()
    for o in offsets:
        out += f"{o:010d} 00000 n \n".encode()
    out += f"trailer\n<< /Size {len(objs) + 1} /Root {catalog} 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    open(__file__.rsplit("/", 1)[0] + "/" + name, "wb").write(out)
    print(f"wrote {name}: {len(out)} bytes")


def build_layers():
    """tests/sample-layers.pdf: a CAD-style sheet whose line work sits on
    PDF layers (optional content): A-WALL, M-DUCT, E-LIGHTING."""
    objs = []

    def add(b):
        objs.append(b if isinstance(b, bytes) else b.encode("latin-1"))
        return len(objs)

    layers = ["A-WALL", "M-DUCT", "E-LIGHTING"]
    ocgs = [add(f"<< /Type /OCG /Name ({n}) >>") for n in layers]
    font = add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>")
    c = "1 J 1 j\n"
    c += "/OC /L0 BDC 0 0 0 RG 6 w 200 200 1800 1200 re S 3 w 1000 200 m 1000 1400 l S EMC\n"
    c += "/OC /L1 BDC 0 0.5 1 RG 10 w 260 900 m 1700 900 l S 4 w 600 900 m 600 1300 l S 1400 900 m 1400 500 l S EMC\n"
    c += "/OC /L2 BDC 1 0.6 0 RG 3 w " + " ".join(f"{x} {y} 30 30 re S" for x in range(300, 1800, 200) for y in (400, 1100)) + " EMC\n"
    c += "0 g BT /F1 40 Tf 2100 200 Td (M-201 LAYERED PLAN) Tj ET\n"
    data = c.encode("latin-1")
    content = add(b"<< /Length %d >>\nstream\n" % len(data) + data + b"\nendstream")
    props = " ".join(f"/L{i} {o} 0 R" for i, o in enumerate(ocgs))
    page = add(f"<< /Type /Page /Parent {len(objs) + 2} 0 R /MediaBox [0 0 {W} {H}] /Contents {content} 0 R "
               f"/Resources << /Font << /F1 {font} 0 R >> /Properties << {props} >> >> >>")
    pages = add(f"<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>")
    refs = " ".join(f"{o} 0 R" for o in ocgs)
    catalog = add(f"<< /Type /Catalog /Pages {pages} 0 R /OCProperties << /OCGs [{refs}] /D << /Order [{refs}] /OFF [] >> >> >>")
    write_pdf("sample-layers.pdf", objs, catalog)


def build_scanned():
    """tests/sample-scanned.pdf: a 17x11 sheet that is only a picture (like
    a scan), with no text layer, for OCR. Needs Pillow."""
    try:
        from PIL import Image, ImageDraw, ImageFont
    except ImportError:
        print("Pillow not installed: skipping sample-scanned.pdf")
        return
    dpi = 150
    w, h = 17 * dpi, 11 * dpi
    img = Image.new("L", (w, h), 255)
    d = ImageDraw.Draw(img)
    font = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"
    big, mid = ImageFont.truetype(font, 90), ImageFont.truetype(font, 34)
    d.rectangle([30, 30, w - 30, h - 30], outline=0, width=6)
    d.rectangle([w - 520, 30, w - 30, h - 30], outline=0, width=4)
    d.text((w - 480, h - 200), "A-201", font=big, fill=0)
    d.text((w - 480, h - 330), "SECOND FLOOR PLAN", font=mid, fill=0)
    for i, room in enumerate(["CORRIDOR", "LOBBY", "STAIR 2", "ELECTRICAL ROOM"]):
        x, y = 200 + (i % 2) * 800, 300 + (i // 2) * 500
        d.rectangle([x - 60, y - 60, x + 600, y + 300], outline=0, width=5)
        d.text((x, y), room, font=mid, fill=0)
    d.text((200, h - 160), "VERIFY ALL DIMENSIONS IN FIELD", font=mid, fill=0)
    raw = zlib.compress(img.tobytes(), 9)
    objs = []

    def add(b):
        objs.append(b if isinstance(b, bytes) else b.encode("latin-1"))
        return len(objs)

    image = add(b"<< /Type /XObject /Subtype /Image /Width %d /Height %d /ColorSpace /DeviceGray /BitsPerComponent 8 "
                b"/Filter /FlateDecode /Length %d >>\nstream\n" % (w, h, len(raw)) + raw + b"\nendstream")
    pw, ph = 17 * 72, 11 * 72
    data = f"q {pw} 0 0 {ph} 0 0 cm /Im0 Do Q".encode()
    content = add(b"<< /Length %d >>\nstream\n" % len(data) + data + b"\nendstream")
    page = add(f"<< /Type /Page /Parent {len(objs) + 2} 0 R /MediaBox [0 0 {pw} {ph}] /Contents {content} 0 R "
               f"/Resources << /XObject << /Im0 {image} 0 R >> >> >>")
    pages = add(f"<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>")
    catalog = add(f"<< /Type /Catalog /Pages {pages} 0 R >>")
    write_pdf("sample-scanned.pdf", objs, catalog)


def build_locked():
    """tests/sample-locked.pdf: the sample set protected with the password
    "redbeam". Needs pypdf."""
    try:
        from pypdf import PdfReader, PdfWriter
    except ImportError:
        print("pypdf not installed: skipping sample-locked.pdf")
        return
    w = PdfWriter()
    w.append(PdfReader(__file__.rsplit("/", 1)[0] + "/sample-set.pdf"))
    w.encrypt(user_password="redbeam", owner_password="redbeam-owner", algorithm="RC4-128")
    with open(__file__.rsplit("/", 1)[0] + "/sample-locked.pdf", "wb") as f:
        w.write(f)
    print("wrote sample-locked.pdf (password: redbeam)")


build_layers()
build_scanned()
build_locked()
