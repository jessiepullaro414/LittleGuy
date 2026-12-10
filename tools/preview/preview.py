"""Render every frame of the given packs at SCALE x: one column per pack, one row per animation.
usage: python preview.py OUT.png SCALE PACK_DIR [PACK_DIR...]"""
import sys, tomllib
from pathlib import Path
from PIL import Image, ImageDraw

ORDER = ["idle","blink","shuffle","sleep","wake","think","work","celebrate","dance","notify","error","drag"]
out, scale, packs = sys.argv[1], int(sys.argv[2]), [Path(p) for p in sys.argv[3:]]
BG, GAP, LABEL = (47, 50, 58), 6, 100

def checker(w, h, cell):
    im = Image.new("RGBA", (w, h), (236, 238, 233, 255))
    d = ImageDraw.Draw(im)
    for y in range(0, h, cell):
        for x in range(0, w, cell):
            if (x // cell + y // cell) % 2:
                d.rectangle([x, y, x + cell - 1, y + cell - 1], fill=(222, 225, 219, 255))
    return im

cols = []
for p in packs:
    m = tomllib.loads((p / "character.toml").read_text())
    fw, fh = m["frame_width"], m["frame_height"]
    rows = []
    for name in ORDER:
        a = m["animations"].get(name)
        if not a:
            continue
        sheet = Image.open(p / a["sheet"]).convert("RGBA")
        frames = [sheet.crop((i * fw, 0, (i + 1) * fw, fh)) for i in range(a["frames"])]
        ms = a["frame_ms"]
        ms = f"{ms} ms" if isinstance(ms, int) else "per-frame ms"
        rows.append((f"{m['id']}\n{name}\n{a['frames']}f {'loop' if a.get('loop', True) else 'once'}\n{ms}", frames))
    cols.append((fw * scale, fh * scale, rows))

maxf = max(len(f) for _, _, rows in cols for _, f in rows)
colw = [LABEL + maxf * (w + GAP) for w, _, _ in cols]
H = max(len(rows) * (h + GAP) for _, h, rows in cols) + GAP
img = Image.new("RGBA", (sum(colw) + GAP, H), BG + (255,))
d = ImageDraw.Draw(img)
x0 = 0
for (w, h, rows), cw in zip(cols, colw):
    for r, (label, frames) in enumerate(rows):
        y = GAP + r * (h + GAP)
        d.multiline_text((x0 + 8, y + 4), label, fill=(230, 232, 236))
        for i, f in enumerate(frames):
            tile = checker(w, h, scale * 2)
            tile.alpha_composite(f.resize((w, h), Image.NEAREST))
            img.paste(tile, (x0 + LABEL + i * (w + GAP), y))
    x0 += cw
img.save(out)
print(out, img.size)
