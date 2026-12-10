"""Render every wardrobe item on every pack, on a few frames that move the anchors.

usage: python wardrobe.py OUT.png SCALE ITEMS_DIR PACK_DIR [PACK_DIR...]

One row per item (plus a final "outfit" row wearing one item per slot), one
column per pack and frame. Compositing mirrors littleguy_character::Outfit:
top-left = frame anchor + per-pack offset - pivot, clipped to the frame,
drawn in slot order body, waist, face, head, feet.
"""
import sys, tomllib
from pathlib import Path
from PIL import Image, ImageDraw

out, scale = sys.argv[1], int(sys.argv[2])
items_dir, packs = Path(sys.argv[3]), [Path(p) for p in sys.argv[4:]]
# (animation, frame) samples: rest, breathing, sleep, celebrate jump, dance, drag.
SAMPLES = [("idle", 0), ("idle", 1), ("sleep", 0), ("celebrate", 2), ("dance", 0), ("work", 0), ("drag", 0)]
Z = {"body": 0, "waist": 1, "face": 2, "head": 3, "feet": 4}
BG, GAP, LABEL = (47, 50, 58), 4, 120


def checker(w, h, cell):
    im = Image.new("RGBA", (w, h), (236, 238, 233, 255))
    d = ImageDraw.Draw(im)
    for y in range(0, h, cell):
        for x in range(0, w, cell):
            if (x // cell + y // cell) % 2:
                d.rectangle([x, y, x + cell - 1, y + cell - 1], fill=(222, 225, 219, 255))
    return im


def load_item(d):
    m = tomllib.loads((d / "item.toml").read_text())
    item = {"id": m["id"], "name": m["name"], "slot": m["slot"], "anchor": m["anchor"],
            "art": (Image.open(d / m["image"]).convert("RGBA"), tuple(m["pivot"])), "packs": {}}
    for pid, fit in m.get("packs", {}).items():
        art = (Image.open(d / fit["image"]).convert("RGBA"), tuple(fit["pivot"])) if "image" in fit else None
        keep = {tuple(int(c[i:i + 2], 16) for i in (1, 3, 5)) for c in fit.get("in_front", [])}
        item["packs"][pid] = (tuple(fit.get("offset", [0, 0])), art, keep)
    return item


def load_pack(p):
    m = tomllib.loads((p / "character.toml").read_text())
    fw, fh = m["frame_width"], m["frame_height"]
    frames = {}
    for name, idx in SAMPLES:
        a = m["animations"].get(name) or m["animations"]["idle"]
        idx = min(idx, a["frames"] - 1)
        sheet = Image.open(p / a["sheet"]).convert("RGBA")
        anchors = {k: v[idx] for k, v in a.get("anchors", {}).items()}
        frames[(name, idx)] = (sheet.crop((idx * fw, 0, (idx + 1) * fw, fh)), anchors)
    return m["id"], fw, fh, frames


def compose(frame, anchors, pack_id, items):
    img = frame.copy()
    for it in sorted(items, key=lambda i: Z[i["slot"]]):
        if it["anchor"] not in anchors:
            continue
        (ox, oy), art, keep = it["packs"].get(pack_id, ((0, 0), None, set()))
        art = art or it["art"]
        pic, (px, py) = art
        ax, ay = anchors[it["anchor"]]
        layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
        layer.paste(pic, (ax + ox - px, ay + oy - py))  # paste clips to the canvas
        for y in range(img.size[1]):  # the frame's in_front colours stay on top
            for x in range(img.size[0]):
                p = frame.getpixel((x, y))
                if p[3] and p[:3] in keep:
                    layer.putpixel((x, y), (0, 0, 0, 0))
        img = Image.alpha_composite(img, layer)
    return img


items = [load_item(d) for d in sorted(items_dir.iterdir()) if (d / "item.toml").is_file()]
pk = [load_pack(p) for p in packs]
outfit = []
for slot in ["head", "face", "waist", "body", "feet"]:
    first = next((i for i in items if i["slot"] == slot), None)
    if first:
        outfit.append(first)
rows = [(f"{i['name']}\n{i['id']}\nslot {i['slot']}\nanchor {i['anchor']}", [i]) for i in items]
rows.append(("outfit\n" + "\n".join(i["id"] for i in outfit), outfit))

fw, fh = max(p[1] for p in pk), max(p[2] for p in pk)
tw, th = fw * scale, fh * scale
ncols = len(pk) * len(SAMPLES)
W = LABEL + ncols * (tw + GAP) + (len(pk) - 1) * GAP * 3 + GAP
H = 18 + len(rows) * (th + GAP) + GAP
img = Image.new("RGBA", (W, H), BG + (255,))
d = ImageDraw.Draw(img)
for pi, (pid, _, _, _) in enumerate(pk):
    x = LABEL + pi * (len(SAMPLES) * (tw + GAP) + GAP * 3)
    d.text((x, 4), pid + ":  " + ", ".join(f"{n} {i}" for n, i in SAMPLES), fill=(230, 232, 236))
for r, (label, its) in enumerate(rows):
    y = 18 + GAP + r * (th + GAP)
    d.multiline_text((8, y + 4), label, fill=(230, 232, 236))
    for pi, (pid, _, _, frames) in enumerate(pk):
        x0 = LABEL + pi * (len(SAMPLES) * (tw + GAP) + GAP * 3)
        for si, key in enumerate(frames):
            fr, anchors = frames[key]
            tile = checker(tw, th, scale * 2)
            tile.alpha_composite(compose(fr, anchors, pid, its).resize((tw, th), Image.NEAREST))
            img.paste(tile, (x0 + si * (tw + GAP), y))
img.save(out)
print(out, img.size)
