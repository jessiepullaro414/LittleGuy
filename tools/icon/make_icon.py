"""Build crates/desktop/assets/little-guy.ico from the walrus's first idle frame.

Nearest-neighbour scaling keeps the pixel art crisp. Run from the repo root:
    python tools/icon/make_icon.py
"""
from pathlib import Path
from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
frame = Image.open(ROOT / "packs/walrus/idle.png").convert("RGBA").crop((0, 0, 32, 32))
# Trim transparent margins so the walrus fills the icon, then centre it on a square.
box = frame.getbbox()
art = frame.crop(box)
side = max(art.size)
square = Image.new("RGBA", (side, side))
square.paste(art, ((side - art.width) // 2, (side - art.height) // 2))
sizes = [16, 20, 24, 32, 40, 48, 64, 256]
images = [square.resize((s, s), Image.NEAREST) for s in sizes]
out = ROOT / "crates/desktop/assets/little-guy.ico"
images[-1].save(out, format="ICO", sizes=[(s, s) for s in sizes], append_images=images[:-1])
print(out)
