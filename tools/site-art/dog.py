# /// script
# dependencies = ["pillow", "numpy"]
# ///
"""Crops what dog.mjs drew into the site's pictures: uv run tools/site-art/dog.py <folder>

The hero's: dog-head, dog-blink (only the eyes, shut) and dog-paws share one box, whose edge (where
the paws rest) falls at 86.5% of its height. The last scene's: dog-end and dog-end-paws share another.
"""
import json, pathlib, sys
import numpy as np
from PIL import Image

SRC, SITE = pathlib.Path(sys.argv[1]), pathlib.Path(__file__).parent.parent.parent / "site" / "assets"
geo = json.loads((SRC / "geometry.json").read_text())
load = lambda n: Image.open(SRC / f"{n}.png").convert("RGBA")
k = load("paws").width / geo["w"]
edge = geo["edge"][1] * k
X0, X1, TOP = 225, 1505, 468

def save(im, name, box, w):
    im = im.crop(box); im = im.resize((w, round(w * im.height / im.width)), Image.LANCZOS)
    im.save(SITE / f"{name}.webp", quality=76, alpha_quality=90, method=6); print(name, im.size, (SITE / f"{name}.webp").stat().st_size)

hero = (X0, TOP, X1, round(TOP + (edge - TOP) / .865))
save(load("hero"), "dog-head", hero, 480); save(load("paws"), "dog-paws", hero, 480)
a, b = np.array(load("hero")).astype(int), np.array(load("hero-blink"))
moved = Image.fromarray((np.abs(a - b).sum(2) > 24).astype("uint8") * 255).filter(__import__("PIL.ImageFilter", fromlist=["x"]).MaxFilter(9))
eyes = b.copy(); eyes[..., 3] = np.minimum(b[..., 3], np.array(moved)); save(Image.fromarray(eyes), "dog-blink", hero, 480)
end = (X0, TOP, X1, 2100)
save(load("end"), "dog-end", end, 560); save(load("paws"), "dog-end-paws", end, 560)
