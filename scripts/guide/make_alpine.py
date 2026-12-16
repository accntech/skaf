#!/usr/bin/env python3
"""Build assets/Alpine Field Notes.pdf with Python 3 and ReportLab.

Run from any directory with python3 scripts/guide/make_alpine.py.
The art is drawn with PDF paths and the type uses PDF standard fonts.
"""

from math import cos, pi, sin
from pathlib import Path
from random import Random

from reportlab import rl_config
from reportlab.lib.colors import HexColor
from reportlab.lib.pagesizes import letter
from reportlab.lib.utils import simpleSplit
from reportlab.pdfgen.canvas import Canvas

W, H = letter
INK = "#151e38"
PAPER = "#f7f2e6"
BLUE = "#2e469b"
MUTED = "#495670"
LINE = "#b5b5c1"
SNOW = "#ffefd4"
SERIF, ITALIC, SANS = "Times-Roman", "Times-Italic", "Helvetica"
OUT = Path(__file__).resolve().parents[2] / "assets" / "Alpine Field Notes.pdf"

CHAPTERS = (
    ("cover", "Alpine Field Notes"),
    ("contents", "Contents"),
    ("air", "The shape of the wind"),
    ("trees", "At the tree line"),
    ("snow", "Where snow stays"),
    ("notes", "A place to begin"),
)


def fill(c, color):
    c.setFillColor(HexColor(color))


def stroke(c, color, width=0.6):
    c.setStrokeColor(HexColor(color))
    c.setLineWidth(width)


def rect(c, x, y, w, h, color):
    fill(c, color)
    c.rect(x, y, w, h, stroke=0, fill=1)


def label(c, s, x, y, size=8, color=BLUE, tracking=1.55):
    c.saveState()
    fill(c, color)
    t = c.beginText(x, y)
    t.setFont("Helvetica-Bold", size)
    t.setCharSpace(tracking)
    t.textOut(s)
    c.drawText(t)
    c.restoreState()


def write(c, s, x, y, size=12, color=INK, font=SERIF):
    fill(c, color)
    c.setFont(font, size)
    c.drawString(x, y, s)


def para(c, s, x, y, width, size=14, leading=19, color=INK, font=SERIF):
    for ln in simpleSplit(s, font, size, width):
        write(c, ln, x, y, size, color, font)
        y -= leading
    return y


def path(c, pts, close=False):
    p = c.beginPath()
    p.moveTo(*pts[0])
    for pt in pts[1:]:
        p.lineTo(*pt)
    if close:
        p.close()
    return p


def polygon(c, pts, color):
    fill(c, color)
    c.drawPath(path(c, pts, True), fill=1, stroke=0)


def hairline(c, x1, y1, x2, y2, color=LINE, width=0.55):
    stroke(c, color, width)
    c.line(x1, y1, x2, y2)


def jagged(pts, rng, step, amplitude):
    ridge = []
    for (x0, y0), (x1, y1) in zip(pts, pts[1:]):
        count = max(1, round((x1 - x0) / step))
        for j in range(count):
            s = j / count
            roughness = rng.uniform(-amplitude, amplitude) * sin(pi * s) ** 0.3
            ridge.append((x0 + s * (x1 - x0), y0 + s * (y1 - y0) + roughness))
    return [*ridge, pts[-1]]


def grain(c, rng, bounds, count, color, alpha, length=0.8):
    x0, y0, w, h = bounds
    c.saveState()
    stroke(c, color, 0.42)
    c.setLineCap(1)
    c.setStrokeAlpha(alpha)
    p = c.beginPath()
    for _ in range(count):
        x, y = x0 + w * rng.random(), y0 + h * rng.random()
        p.moveTo(round(x, 1), round(y, 1))
        p.lineTo(round(x + rng.uniform(0.08, length), 1),
                 round(y + rng.uniform(-0.25, 0.25), 1))
    c.drawPath(p)
    c.restoreState()


def peaks(c, rng, anchors, base, lit, shaded, gleam, flecks):
    ridge = jagged(anchors, rng, 3.7, 3.5)
    bounds = [*ridge, (anchors[-1][0], base), (anchors[0][0], base)]
    polygon(c, bounds, lit)
    c.saveState()
    c.clipPath(path(c, bounds, True), stroke=0)
    for idx, ((x0, y0), (x1, y1)) in enumerate(zip(anchors, anchors[1:])):
        if y1 >= y0:
            continue
        s = (y0 - y1) / 3.2
        right_edge = [pt for pt in ridge if x0 <= pt[0] <= x1]
        dark = [
            *right_edge,
            (x1 + rng.uniform(5, 50), base),
            (x0 + s * 1.9, base + 6),
            (x0 + s * 1.1, (y0 + base) / 2),
            (x0 + s * 0.52, y0 - s * 1.5),
        ]
        polygon(c, dark, shaded[idx % len(shaded)])

    for x, y in ridge[2:-2:2]:
        if y - base < 60:
            continue
        n = rng.uniform(16, 86)
        dx = rng.uniform(-0.56, 0.49)
        off = rng.uniform(4, 24)
        if rng.random() < 0.36:
            polygon(c, [(x, y - off), (x + dx * n, y - off - n),
                        (x + dx * n * 0.6 + 3, y - off - n * 0.72),
                        (x + 3.6, y - off - n * 0.31)], gleam)

    stroke(c, gleam, 0.48)
    c.setStrokeAlpha(0.52)
    hatches = c.beginPath()
    for _ in range(flecks):
        x = rng.uniform(anchors[0][0], anchors[-1][0])
        y = rng.uniform(base, max(y for _, y in anchors))
        dx = rng.uniform(-9, 18)
        dy = rng.uniform(-23, -2)
        hatches.moveTo(x, y)
        hatches.lineTo(x + dx * 0.4 + 1.8, y + dy * 0.43)
        hatches.lineTo(x + dx, y + dy)
    c.drawPath(hatches)
    c.setStrokeAlpha(1)
    grain(c, rng, (0, base, W, max(y for _, y in anchors) - base),
          6600, "#fff2df", 0.24)
    grain(c, rng, (0, base, W, max(y for _, y in anchors) - base),
          2400, INK, 0.26)
    c.restoreState()


def mist(c, y, tint, depth):
    """A transparent veil feathers along the middle of a valley."""
    for i in range(36):
        c.saveState()
        fill(c, tint)
        c.setFillAlpha(sin(pi * (i + 1) / 37) ** 1.2 * 0.124)
        yy = y + i * depth / 36
        p = c.beginPath()
        p.moveTo(-9, yy - 12)
        p.curveTo(152, yy - 24, 192, yy + 45, 328, yy + 30)
        p.curveTo(453, yy + 14, 498, yy + 7, 621, yy + 29)
        p.lineTo(620, yy + depth / 7 + 29)
        p.curveTo(498, yy + 7 + depth / 7, 453, yy + 14 + depth / 7,
                  328, yy + 30 + depth / 7)
        p.curveTo(192, yy + 45 + depth / 7, 152, yy - 24 + depth / 7,
                  -9, yy - 12 + depth / 7)
        p.close()
        c.drawPath(p, fill=1, stroke=0)
        c.restoreState()


def fir(c, rng, x, y, h, color):
    skew = rng.uniform(-0.056, 0.056) * h
    stroke(c, color, max(0.28, h * 0.018))
    c.line(x, y, x + skew, y + h)
    shape = [(x + skew, y + h)]
    for side, steps in [(-1, range(1, 13)), (1, reversed(range(1, 13)))]:
        for i in steps:
            level = 1 - i * 0.066
            stem = x + skew * level
            spread = h * (0.025 + i * 0.012) * rng.uniform(0.67, 1.18)
            elbow = stem + side * spread
            height = y + h * level
            branch = [(stem + side * spread * 0.25, height + h * 0.029),
                      (elbow, height - h * rng.uniform(0.02, 0.066)),
                      (stem + side * spread * 0.38, height - h * 0.036)]
            shape.extend(branch if side < 0 else reversed(branch))
    polygon(c, shape, color)


def forest(c, rng, crest, base, color, trees, low, high):
    polygon(c, [*crest, (crest[-1][0], base), (crest[0][0], base)], color)
    positions = sorted(rng.uniform(crest[0][0], crest[-1][0]) for _ in range(trees))
    for (x0, y0), (x1, y1) in zip(crest, crest[1:]):
        for x in positions:
            if x0 <= x < x1:
                y = y0 + (y1 - y0) * (x - x0) / (x1 - x0)
                fir(c, rng, x, y - rng.uniform(0, 6), rng.uniform(low, high), color)


def panorama(c, seed=73):
    rng = Random(seed)
    c.linearGradient(0, 325, 0, 535,
                     [HexColor("#d0cee2"), HexColor("#eee4e1"), HexColor(PAPER)],
                     positions=[0, 0.5, 1], extend=True)
    grain(c, rng, (0, 340, W, H - 340), 9500, "#775b65", 0.17)
    fill(c, "#f9e1b6")
    c.circle(514, 548, 39, fill=1, stroke=0)
    grain(c, rng, (475, 509, 78, 78), 1050, "#b28276", 0.14)
    peaks(c, rng, [(-15, 274), (37, 343), (96, 376), (133, 351), (154, 362),
                   (208, 327), (240, 343), (274, 302), (326, 306), (369, 371),
                   (420, 385), (467, 355), (500, 387), (523, 369), (573, 429),
                   (626, 347)], 140, "#a8a9d4", ("#999bc7", "#8f92c7"),
          "#b9b7d5", 1100)
    peaks(c, rng, [(-18, 232), (44, 272), (92, 291), (123, 280), (155, 324),
                   (178, 340), (221, 381), (246, 389), (271, 423), (300, 443),
                   (327, 479), (341, 482), (359, 510), (375, 503), (384, 483),
                   (402, 475), (423, 438), (440, 427), (465, 389), (507, 379),
                   (534, 354), (558, 376), (585, 354), (627, 319)],
          129, "#596ace", ("#35489b", "#4354ae", "#4e59b2"), "#9da9ea", 3100)
    for cap in [
        [(315, 464), (327, 479), (341, 482), (359, 510), (375, 503),
         (384, 483), (402, 475), (423, 438), (375, 466), (365, 486),
         (346, 473), (353, 489), (335, 473), (323, 471)],
        [(290, 434), (300, 443), (315, 464), (301, 438), (287, 427)],
        [(411, 455), (440, 427), (465, 389), (441, 409), (432, 402)],
    ]:
        polygon(c, cap, "#c3c3ea")
    mist(c, 203, "#f4e7e4", 65)
    peaks(c, rng, [(-15, 297), (20, 315), (49, 313), (74, 286), (122, 257),
                   (140, 262), (188, 219), (232, 193), (281, 176), (346, 174),
                   (419, 194), (494, 219), (552, 247), (588, 253), (625, 274)],
          67, "#3b55ae", ("#394fa3", "#31469b"), "#7889d1", 1100)
    mist(c, 148, "#cbc5ef", 37)
    forest(c, rng, [(-10, 132), (85, 103), (165, 82), (248, 66), (331, 77),
                    (418, 105), (486, 142), (559, 155), (622, 179)],
           0, "#273b8a", 210, 9, 30)
    forest(c, rng, [(-12, 109), (50, 98), (145, 55), (240, 31), (360, 39),
                    (440, 61), (520, 100), (620, 116)],
           0, "#192b6c", 164, 15, 39)
    forest(c, rng, [(-9, 58), (64, 54), (141, 28), (209, 6), (365, 0),
                    (469, 27), (556, 47), (623, 68)],
           0, "#132052", 125, 20, 52)
    for x, y, height in [(34, 21, 110), (70, 17, 81), (102, 7, 69),
                         (553, 22, 63), (579, 17, 110), (602, 21, 144)]:
        fir(c, rng, x, y, height, "#132052")
    grain(c, rng, (0, 0, W, 172), 6500, "#acbaff", 0.19)


def start(c, page, color=PAPER):
    rect(c, 0, 0, W, H, color)
    key, title = CHAPTERS[page - 1]
    c.bookmarkPage(key)
    c.addOutlineEntry(title, key)
    if page > 1:
        label(c, "ALPINE FIELD NOTES", 56, 744, 7.4, MUTED)
        label(c, f"{page:02d}", 538, 744, 7.4, MUTED)
        hairline(c, 56, 730, 556, 730)


def cover(c):
    start(c, 1)
    panorama(c)
    label(c, "A WALKER’S FIELD GUIDE", 58, 731, 8.2, INK, 2.25)
    write(c, "Alpine", 50, 642, 89)
    write(c, "Field Notes", 49, 560, 89)
    label(c, "AIR, TREES & SNOW", 58, 522, 8, BLUE, 1.82)
    c.showPage()


def relief(c):
    """Draw a contour study with a saddle between two summits."""
    rect(c, 365, 285, 191, 336, "#dce1f0")
    rng = Random(56)
    for center_x, center_y, height in [(443, 489, 32), (513, 390, 18)]:
        for level in range(height, 0, -1):
            radius = level * 5.5
            points = []
            for i in range(108):
                theta = i * 2 * pi / 108
                lobes = 1 + 0.21 * sin(2 * theta + 0.8) + 0.12 * sin(3 * theta - 1.1)
                lobes += 0.065 * cos(5 * theta + 0.037 * radius)
                dx = radius * lobes * cos(theta)
                dy = radius * lobes * sin(theta) * 0.86
                points.append((center_x + dx + 0.25 * dy,
                               center_y + dy - radius * 0.24))
            if (center_x == 443 and level >= 14) or level % 3 == 0:
                polygon(c, points, "#dce1f0")
            stroke(c, "#425a9b" if level % 5 == 0 else "#7889b9",
                   0.76 if level % 5 == 0 else 0.36)
            c.drawPath(path(c, points, True))
    grain(c, rng, (365, 285, 191, 336), 4500, "#3c4f8c", 0.24)
    stroke(c, "#2d427c", 0.9)
    c.line(522, 575, 522, 592)
    c.line(522, 592, 518, 584)
    c.line(522, 592, 526, 584)
    label(c, "N", 520, 598, 6.5, INK, 0.6)


def contents(c):
    start(c, 2)
    write(c, "The way up", 54, 650, 57)
    para(c, "A short guide to noticing what changes as you climb.",
         58, 602, 262, 18, 22, MUTED, ITALIC)
    c.saveState()
    frame = c.beginPath()
    frame.rect(365, 285, 191, 336)
    c.clipPath(frame, stroke=0)
    relief(c)
    c.restoreState()
    label(c, "CONTENTS", 58, 522)
    for idx, key, name, caption in [
        (3, "air", "The shape of the wind", "Read the clouds around a ridge."),
        (4, "trees", "At the tree line", "Look for shelter close to the ground."),
        (5, "snow", "Where snow stays", "Read the last patches of winter."),
        (6, "notes", "A place to begin", "Make a record of your own."),
    ]:
        y = 480 - (idx - 3) * 74
        hairline(c, 58, y + 22, 335, y + 22)
        write(c, name, 58, y, 20)
        label(c, f"{idx:02d}", 314, y + 2, 8, BLUE, 1.15)
        write(c, caption, 58, y - 19, 10.1, MUTED, SANS)
        c.linkRect("", key, (56, y - 26, 337, y + 21), relative=0, thickness=0)
    hairline(c, 58, 205, 556, 205)
    para(c, "Begin with one small difference. Compare what you notice on either "
         "side of a bend, or return to the same spot later in the day. The walk "
         "will give you plenty to write down.",
         58, 172, 350, 15, 21)
    c.showPage()


def header(c, page, topic, title, deck):
    start(c, page)
    label(c, topic, 57, 688)
    write(c, title, 53, 626, 52)
    para(c, deck, 57, 584, 436, 17.5, 22, MUTED, ITALIC)


def air(c):
    header(c, 3, "AIR", "The shape of the wind",
           "Sometimes a cloud stays in one place while the air moves through it.")
    rng = Random(134)
    rect(c, 56, 290, 500, 237, "#e0e1f4")
    c.saveState()
    p = c.beginPath()
    p.rect(56, 290, 500, 237)
    c.clipPath(p, stroke=0)
    peaks(c, rng, [(42, 317), (105, 352), (152, 346), (224, 389), (246, 395),
                   (299, 451), (328, 431), (378, 372), (426, 367), (493, 328),
                   (572, 308)], 285, "#7d8cce", ("#5c6bbd", "#697ac7"),
          "#a8b5e8", 950)
    stroke(c, "#fbf2e3", 0.9)
    for i in range(23):
        x = 216 + i * 1.15
        y = 432 + i * 1.85
        p = c.beginPath()
        p.moveTo(x, y)
        p.curveTo(262, y + 6 + i * 0.3, 286, y + 35, 319, y + 11)
        p.curveTo(355, y - 11, 380, y - 18, 414 - i * 1.2, y - 22)
        c.drawPath(p)
    grain(c, rng, (56, 290, 500, 237), 2600, INK, 0.10)
    c.restoreState()
    label(c, "AIR RISES", 78, 466, 7, INK, 1.12)
    label(c, "CLOUD CAN THIN", 420, 425, 7, INK, 1.12)
    hairline(c, 128, 457, 194, 424, "#394a82")
    hairline(c, 421, 416, 389, 410, "#394a82")
    label(c, "FIELD SKETCH  /  RIDGE CLOUD", 56, 266, 7, MUTED)
    para(c, "Air that crosses a ridge can cool as it climbs. If the air is "
         "moist enough, water condenses and a cap of cloud forms near the crest. "
         "As air descends on the far side, the cloud can thin.",
         56, 221, 232, 13.8, 19.5)
    para(c, "Pick a notch in the skyline and watch it for a minute. Does the "
         "edge of the cloud grow there, drift past it, or disappear and form "
         "again? Sketch the edge twice using the notch as a reference.",
         323, 221, 232, 13.8, 19.5)
    c.textAnnotation("Sketch the same cloud edge twice. Keep the notch in the same place on both sketches.",
                     Rect=(539, 251, 554, 266))
    c.showPage()


def trees(c):
    header(c, 4, "TREES", "At the tree line",
           "On an exposed slope, a tree can tell you where it found shelter.")
    rng = Random(67)
    rect(c, 56, 285, 500, 242, "#e5e7f5")
    c.saveState()
    p = c.beginPath()
    p.rect(56, 285, 500, 242)
    c.clipPath(p, stroke=0)
    back = [(49, 315), (122, 309), (190, 329), (271, 352),
            (322, 376), (405, 396), (481, 421), (556, 427), (565, 431)]
    polygon(c, [*jagged(back, rng, 3, 3.2), (570, 283), (49, 283)], "#a7b3dd")
    front = [(45, 343), (97, 334), (166, 330), (221, 338), (270, 346),
             (338, 345), (412, 362), (456, 371), (505, 365), (572, 390)]
    crest = jagged(front, rng, 3.0, 2.1)
    forest(c, rng, crest, 283, "#5a6cb2", 70, 9, 24)
    for x, y, height in [(72, 327, 143), (93, 326, 179), (128, 328, 150),
                         (161, 326, 107), (202, 334, 117), (237, 334, 76),
                         (272, 340, 68), (310, 341, 46), (359, 344, 38),
                         (392, 350, 26), (426, 358, 24)]:
        fir(c, rng, x, y, height, "#253973")
    grain(c, rng, (56, 285, 500, 242), 6300, "#343e7e", 0.17)
    grain(c, rng, (56, 285, 500, 95), 4200, "#fff2dd", 0.22)
    c.restoreState()
    label(c, "FIELD SKETCH  /  FROM FOREST TO SCRUB", 56, 260, 7, MUTED)
    para(c, "The last trees rarely end in a straight line. Tall stems may "
         "follow a sheltered hollow while low, bent growth hugs the ground "
         "on an exposed shoulder. The transition can stretch across an entire slope.",
         56, 215, 232, 13.8, 19.5)
    para(c, "Find two trees of different shapes. Note where each is growing "
         "and which way its branches reach. Compare their surroundings for "
         "signs of shelter, such as a boulder, a dip or a taller stand uphill.",
         323, 215, 232, 13.8, 19.5)
    c.showPage()


def snow(c):
    header(c, 5, "SNOW", "Where snow stays",
           "The last white patches make small differences in shade and shelter visible.")
    rng = Random(238)
    rect(c, 56, 285, 500, 240, "#e5e3ef")
    c.saveState()
    p = c.beginPath()
    p.rect(56, 285, 500, 240)
    c.clipPath(p, stroke=0)
    peaks(c, rng, [(46, 330), (90, 350), (145, 412), (191, 399),
                   (235, 435), (273, 427), (320, 476), (351, 457),
                   (397, 417), (464, 374), (509, 369), (571, 321)],
          265, "#7585c4", ("#4e65b1", "#566dbd", "#5c70bc"), "#aeb6e1", 1700)
    for patch in [
        [(116, 355), (136, 381), (150, 383), (163, 395), (184, 392),
         (178, 380), (165, 360), (149, 352), (142, 355), (131, 349)],
        [(198, 323), (219, 353), (236, 356), (257, 377), (267, 377),
         (263, 362), (246, 344), (232, 343), (213, 325)],
        [(283, 364), (305, 400), (313, 414), (320, 436), (339, 444),
         (355, 432), (352, 420), (364, 413), (353, 408), (336, 405),
         (323, 383), (310, 387), (297, 370)],
        [(391, 335), (407, 355), (434, 359), (451, 346), (431, 337),
         (418, 336), (409, 329)],
    ]:
        polygon(c, patch, "#f6e9dd")
    grain(c, rng, (56, 285, 500, 240), 4100, "#fff2df", 0.22)
    c.restoreState()
    label(c, "FIELD SKETCH  /  EARLY SUMMER SNOW PATCHES", 56, 260, 7, MUTED)
    para(c, "After open ground has thawed, snow can linger under a shaded "
         "wall or in a hollow where wind piled it deeper during winter. "
         "Two patches at the same elevation can melt weeks apart.",
         56, 215, 232, 13.8, 19.5)
    para(c, "From a dry spot, sketch the outline of one patch. Mark the "
         "nearest rock and the direction of the shadow. If you pass the same "
         "place again, keep those two details fixed in your sketch.",
         323, 215, 232, 13.8, 19.5)
    c.textAnnotation("Choose one feature that will still be there when the snow melts.",
                     Rect=(539, 246, 554, 261))
    c.showPage()


def notes(c):
    header(c, 6, "FIELD RECORD", "A place to begin",
           "Write down one thing you could find again on another visit.")
    label(c, "NOTICE", 57, 504)
    para(c, "Start with the place and time. Describe what caught your eye, "
         "where it was and what else was nearby.",
         57, 477, 417, 15, 21)
    label(c, "YOUR OBSERVATION", 57, 404, 7.7, BLUE)
    c.acroForm.textfield(name="field_observation", tooltip="Your field observation",
                         x=57, y=178, width=498, height=207, value="",
                         fontName="Helvetica", fontSize=12, maxlen=1500,
                         fieldFlags="multiline", borderStyle="solid", borderWidth=0.65,
                         borderColor=HexColor("#858db4"), fillColor=HexColor("#eeedf6"),
                         textColor=HexColor(INK), forceBorder=True)
    hairline(c, 57, 131, 555, 131)
    write(c, "What would you look for on a second visit?", 57, 97, 14, MUTED, ITALIC)
    c.showPage()


def main():
    rl_config.useA85 = False
    OUT.parent.mkdir(parents=True, exist_ok=True)
    c = Canvas(str(OUT), pagesize=letter, pageCompression=1, invariant=1)
    c.setTitle("Alpine Field Notes")
    c.setCreator("Baya PDF")
    c.setAuthor("")
    c.setSubject("An illustrated walker’s guide to air, trees and snow")
    c.setViewerPreference("DisplayDocTitle", "true")
    c._doc.Catalog.Lang = "(en)"
    for page in (cover, contents, air, trees, snow, notes):
        page(c)
    c.save()


if __name__ == "__main__":
    main()
