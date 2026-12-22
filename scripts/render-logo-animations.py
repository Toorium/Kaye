"""Draws the logo's animations and packs them into assets/, where src/app/loading.rs plays them.

    py -3 scripts/render-logo-animations.py

intro.bin    at start: the K's arm swings up into place, leaving its last two poses behind
loader.bin   during a long load: the arm swings, with two poses trailing it
connect.bin  in the Roblox key popup: Roblox's mark, then the K

Needs numpy and Pillow. The file layout is described in examples/pack_loader.rs.
"""
import io
import math
import struct
from multiprocessing import Pool
from pathlib import Path

import numpy as np
from PIL import Image

ASSETS = Path(__file__).resolve().parent.parent / "assets"
CORAL = (0xF3, 0x6B, 0x70)
WHITE = (255, 255, 255)
GREY = (0xD6, 0xD6, 0xD6)

# The logo, in the 512 by 512 space of its SVG. The arm and leg turn about the joint.
JOINT = (190.0, 256.0)
LIMB = (206.0, 78.0, 14.0)
STEM = (112.0, 92.0, 88.0, 328.0, 14.0)
ARM, LEG = -52.0, 52.0
GHOSTS = ((-21.0, 0.6), (10.0, 0.32))


def ease(t):
    t = min(max(t, 0.0), 1.0)
    return t * t * (3.0 - 2.0 * t)


def rounded(x, y, w, h, r):
    """Distance outside a rounded box from (0, 0) to (w, h)."""
    r = min(r, w / 2, h / 2)
    dx, dy = np.abs(x - w / 2) - (w / 2 - r), np.abs(y - h / 2) - (h / 2 - r)
    return np.hypot(np.maximum(dx, 0), np.maximum(dy, 0)) + np.minimum(np.maximum(dx, dy), 0) - r


class Canvas:
    def __init__(self, width, height):
        self.y, self.x = np.mgrid[0:height, 0:width] + 0.5
        self.color = np.zeros((height, width, 3))
        self.alpha = np.zeros((height, width))

    def space(self, center, scale):
        """The logo's own coordinates, with its middle at `center` and `scale` pixels to a unit."""
        return (self.x - center[0]) / scale + 256.0, (self.y - center[1]) / scale + 256.0

    def paint(self, cover, color):
        cover = np.clip(cover, 0.0, 1.0)
        out = cover + self.alpha * (1 - cover)
        mix = np.where(out > 0, cover / np.maximum(out, 1e-9), 0)[..., None]
        self.color = np.array(color, float) * mix + self.color * (1 - mix)
        self.alpha = out

    def image(self, grey):
        channels = [np.rint(self.color[..., i]) for i in range(3)]
        alpha = np.rint(self.alpha * 255)
        channels = [np.where(alpha > 0, c, 0) for c in channels]
        kept = [channels[0], alpha] if grey else [*channels, alpha]
        out = io.BytesIO()
        Image.fromarray(np.stack(kept, -1).astype(np.uint8), "LA" if grey else "RGBA").save(out, "PNG", optimize=True)
        return out.getvalue()


def limb(x, y, angle, scale, length=1.0):
    """How much of each pixel an arm at `angle` covers."""
    a = math.radians(angle)
    dx, dy = x - JOINT[0], y - JOINT[1]
    along, across = dx * math.cos(a) + dy * math.sin(a), -dx * math.sin(a) + dy * math.cos(a)
    w, h, r = LIMB
    if w * length < 1.0:
        return np.zeros_like(x)
    return np.clip(0.5 - rounded(along, across + h / 2, w * length, h, r) * scale, 0, 1)


def draw_k(canvas, center, scale, color, arm, ghosts, opacity=1.0, leg=1.0):
    """`ghosts` are the arm's earlier poses, nearest first, as angle and strength."""
    x, y = canvas.space(center, scale)
    solid = np.clip(0.5 - rounded(x - STEM[0], y - STEM[1], *STEM[2:]) * scale, 0, 1)
    for angle, length in ((LEG, leg), (arm, leg)):
        solid = np.maximum(solid, limb(x, y, angle, scale, length))
    cover, free = solid, 1 - solid
    for angle, strength in ghosts:
        ghost = limb(x, y, angle, scale, leg)
        cover = cover + free * ghost * strength
        free = free * (1 - ghost)
    canvas.paint(cover * opacity, color)


def swing_up(t):
    """The arm on its way from the leg to its place, for `t` from 0 to 1, a little past and back."""
    past = 7.0 * math.sin(math.pi * min(max((t - 0.62) / 0.38, 0.0), 1.0))
    return LEG + (ARM - LEG) * ease(t / 0.72) - past


def left_behind(arm):
    """Each ghost comes up once the arm has gone past it."""
    return [(angle, strength * ease((angle - arm) / 14.0)) for angle, strength in GHOSTS]


def intro(frame):
    canvas = Canvas(384, 384)
    seen = ease(frame / 12)
    scale = 252 / 512 * (0.94 + 0.06 * seen)
    x, y = canvas.space((192, 192), scale)
    canvas.paint(np.clip(0.5 - rounded(x, y, 512, 512, 116) * scale, 0, 1) * seen, CORAL)
    arm = swing_up((frame - 14) / 40)
    draw_k(canvas, (192, 192), scale, WHITE, arm, left_behind(arm), seen, ease((frame - 2) / 14))
    return canvas.image(False)


LOOP = 84


def loop(frame):
    canvas = Canvas(384, 384)
    angle = lambda f: -11.0 - 41.0 * math.cos(2 * math.pi * f / LOOP)
    draw_k(canvas, (192, 192), 300 / 512, GREY, angle(frame), [(angle(frame - 6), 0.5), (angle(frame - 12), 0.25)])
    return canvas.image(True)


def connect(frame):
    canvas = Canvas(768, 384)
    seen = ease(frame / 14)
    # Roblox's mark: a square leaning 15 degrees, with a square hole.
    a, side = math.radians(15), 176 * (0.94 + 0.06 * seen)
    dx, dy = canvas.x - 206, canvas.y - 192
    u, v = np.abs(dx * math.cos(a) + dy * math.sin(a)), np.abs(-dx * math.sin(a) + dy * math.cos(a))
    square = lambda s: np.clip(0.5 - (np.maximum(u, v) - s / 2), 0, 1)
    canvas.paint(square(side) * (1 - square(side * 0.28)) * seen, WHITE)
    then = frame - 16
    arm = swing_up((then - 10) / 40)
    draw_k(canvas, (562, 192), 330 / 512, WHITE, arm, left_behind(arm), ease(then / 12), ease((then - 2) / 14))
    return canvas.image(True)


def pack(name, draw, frames):
    with Pool(6) as pool:
        pngs = pool.map(draw, range(frames), chunksize=4)
    ends = np.cumsum([len(p) for p in pngs])
    (ASSETS / name).write_bytes(struct.pack(f"<{frames + 1}I", frames, *ends) + b"".join(pngs))
    print(f"{name}: {frames} frames, {ends[-1] / 1024:.0f} KB")


if __name__ == "__main__":
    pack("intro.bin", intro, 78)
    pack("loader.bin", loop, LOOP)
    pack("connect.bin", connect, 84)
