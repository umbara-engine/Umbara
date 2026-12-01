"""The Windows installer's pictures: the icon's purple gradient with its crescent (the lit edge
of an eclipse), as the welcome page's tall picture and the inner pages' small one, at the sizes
Inno Setup asks for at 100%, 150% and 200% display scaling.

    python packaging/windows/make-images.py

Writes wizard-<width>x<height>.bmp and small-<width>x<height>.bmp beside this script.
"""

from pathlib import Path

from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parent
TOP = (0x82, 0x74, 0xB4)
BOTTOM = (0x44, 0x3B, 0x66)
# Drawn this many times bigger, then made smaller: smooth edges.
SUPER = 4


def gradient(w: int, h: int) -> Image.Image:
    img = Image.new("RGB", (w, h))
    px = img.load()
    for y in range(h):
        t = y / max(h - 1, 1)
        c = tuple(round(a + (b - a) * t) for a, b in zip(TOP, BOTTOM))
        for x in range(w):
            px[x, y] = c
    return img


def crescent(img: Image.Image, cx: float, cy: float, width: float) -> None:
    """The icon's crescent, `width` wide, the middle of the box round it at (cx, cy).

    In the icon (512 units): a circle of radius 150 centred at (256, 240), less one as big
    44 units higher; the crescent is 296.76 wide, the middle of its box at (256, 304).
    """
    u = width / 296.76
    r = 150 * u
    lit = (cx, cy + (240 - 304) * u)
    shadow = (cx, cy + (196 - 304) * u)
    w, h = img.size
    mask = Image.new("L", (w * SUPER, h * SUPER), 0)
    d = ImageDraw.Draw(mask)
    s = SUPER
    d.ellipse([(lit[0] - r) * s, (lit[1] - r) * s, (lit[0] + r) * s, (lit[1] + r) * s], fill=255)
    d.ellipse(
        [(shadow[0] - r) * s, (shadow[1] - r) * s, (shadow[0] + r) * s, (shadow[1] + r) * s],
        fill=0,
    )
    mask = mask.resize((w, h), Image.LANCZOS)
    img.paste((255, 255, 255), (0, 0), mask)


def main() -> None:
    # The welcome and finish pages' picture, tall: the crescent in its lower middle.
    for w, h in [(164, 314), (246, 459), (328, 604)]:
        img = gradient(w, h)
        crescent(img, w / 2, h * 0.62, w * 0.62)
        img.save(HERE / f"wizard-{w}x{h}.bmp")
    # The inner pages' corner picture: the crescent alone on the gradient.
    for w, h in [(55, 58), (83, 80), (110, 106)]:
        img = gradient(w, h)
        crescent(img, w / 2, h * 0.52, min(w, h) * 0.78)
        img.save(HERE / f"small-{w}x{h}.bmp")


if __name__ == "__main__":
    main()
