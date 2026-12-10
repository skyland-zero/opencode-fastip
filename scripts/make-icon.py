#!/usr/bin/env python3
"""画应用图标 `assets/icon.png`（1024×1024，扁平风）。

主题：网关名 `laputa`（天空之城）→ 一座浮空岛：绿地、树、悬垂的岩体。
纯色块、无渐变、无光晕、无文字；三种配色：

    python scripts/make-icon.py            # day → assets/icon.png
    python scripts/make-icon.py night      # → assets/icon-night.png
    python scripts/make-icon.py sunset     # → assets/icon-sunset.png

只依赖 Pillow。改形状/配色都在本文件里改，重跑即可。
"""

import sys
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"

SIZE = 1024
S = 4  # 超采样：形状先画大再缩小，边缘就是抗锯齿的
W = SIZE * S


def px(v: float) -> int:
    """1024 设计坐标 → 超采样画布坐标。"""
    return int(round(v * S))


# ---------------------------------------------------------------- 调色板
PALETTES = {
    "day": dict(
        bg=(242, 236, 223), rock=(37, 52, 84), rock_band=(27, 38, 62),
        grass=(52, 175, 116), grass_hi=(96, 205, 148),
        trunk=(122, 84, 58), trunk_shade=(94, 62, 42),
        leaf=(47, 150, 100), leaf_dark=(33, 112, 74),
    ),
    "night": dict(
        bg=(31, 36, 72), rock=(17, 22, 46), rock_band=(12, 15, 32),
        grass=(79, 209, 139), grass_hi=(126, 231, 176),
        trunk=(64, 44, 40), trunk_shade=(44, 30, 28),
        leaf=(47, 163, 107), leaf_dark=(31, 122, 78),
    ),
    "sunset": dict(
        bg=(64, 42, 66), rock=(36, 22, 40), rock_band=(26, 16, 30),
        grass=(230, 150, 80), grass_hi=(248, 190, 120),
        trunk=(70, 40, 36), trunk_shade=(48, 26, 24),
        leaf=(200, 110, 80), leaf_dark=(160, 80, 64),
    ),
}

# 草帽（上沿是一道弧，下沿随岛起伏）
GRASS_TOP = [(246, 604), (296, 588), (356, 576), (426, 570), (498, 568), (568, 570),
             (638, 576), (700, 586), (772, 602)]
GRASS_BOT = [(762, 630), (702, 638), (622, 644), (542, 648), (462, 646), (380, 640),
             (300, 632), (254, 622)]
GRASS = GRASS_TOP + GRASS_BOT

# 岩体（不规则，底部两个不等深的垂尖）
ROCK = [(254, 622), (264, 652), (246, 674), (278, 696), (284, 728), (314, 740),
        (320, 770), (350, 780), (356, 808), (384, 816), (390, 844), (418, 850),
        (426, 876), (454, 872), (462, 898), (470, 900), (486, 930), (508, 902),
        (526, 920), (534, 904), (548, 880), (566, 870), (574, 842), (602, 834),
        (608, 804), (636, 792), (642, 762), (670, 748), (676, 716), (702, 700),
        (706, 672), (734, 654), (762, 630)]


def poly(d, pts, fill):
    d.polygon([(px(x), px(y)) for x, y in pts], fill=fill)


def rect(d, box, fill):
    d.rectangle([px(v) for v in box], fill=fill)


def masked(canvas, mask_img, pts, fill):
    """在 `mask_img` 指定的区域里画一块多边形。"""
    layer = Image.new("RGBA", (W, W), (0, 0, 0, 0))
    ImageDraw.Draw(layer).polygon([(px(x), px(y)) for x, y in pts], fill=fill)
    layer.putalpha(ImageChops.multiply(layer.getchannel("A"), mask_img))
    canvas.alpha_composite(layer)


def render(pal) -> Image.Image:
    canvas = Image.new("RGBA", (W, W), pal["bg"])

    # ---- 岛画在独立层上，最后整体放大一点，构图更满
    isl = Image.new("RGBA", (W, W), (0, 0, 0, 0))
    d = ImageDraw.Draw(isl)

    # 树：树干 + 两色树冠
    rect(d, (500, 496, 524, 616), pal["trunk"])
    poly(d, [(512, 616), (524, 616), (524, 590)], pal["trunk_shade"])
    for cx, cy, r in ((472, 470, 46), (552, 476, 40), (512, 432, 54)):
        d.ellipse([px(cx - r), px(cy - r), px(cx + r), px(cy + r)], fill=pal["leaf_dark"])
    for cx, cy, r in ((484, 452, 30), (532, 448, 22), (500, 430, 26)):
        d.ellipse([px(cx - r), px(cy - r), px(cx + r), px(cy + r)], fill=pal["leaf"])

    # 岩体：单色 + 几道短岩层
    rock_mask = Image.new("L", (W, W), 0)
    ImageDraw.Draw(rock_mask).polygon([(px(x), px(y)) for x, y in ROCK], fill=255)
    poly(d, ROCK, pal["rock"])
    masked(isl, rock_mask, [(240, 700), (430, 690), (470, 704), (300, 716)], pal["rock_band"])
    masked(isl, rock_mask, [(240, 780), (380, 772), (410, 784), (300, 796)], pal["rock_band"])
    masked(isl, rock_mask, [(560, 800), (700, 790), (688, 804), (540, 814)], pal["rock_band"])

    # 垂根
    for x0, drop, bend in ((346, 52, -8), (444, 38, 6), (566, 46, 8), (648, 32, -6)):
        poly(d, [(x0 - 4, 640), (x0 + 4, 640), (x0 + bend, 640 + drop)], pal["rock"])

    # 草帽
    poly(d, GRASS, pal["grass"])
    d.line([(px(x), px(y)) for x, y in GRASS_TOP],
           fill=pal["grass_hi"], width=px(5), joint="curve")

    k, cx, cy, dy = 1.10, 512, 730, -80  # 放大并略微上移，构图居中
    isl = isl.transform((W, W), Image.AFFINE,
                        (k, 0, cx * (1 - k), 0, k, cy * (1 - k) + dy), resample=Image.BICUBIC)
    canvas.alpha_composite(isl)

    # 圆角裁切
    mask = Image.new("L", (W, W), 0)
    ImageDraw.Draw(mask).rounded_rectangle(
        [px(40), px(40), px(984), px(984)], radius=px(208), fill=255
    )
    out = Image.new("RGBA", (W, W), (0, 0, 0, 0))
    out.paste(canvas, (0, 0), mask)
    return out.resize((SIZE, SIZE), Image.LANCZOS)


def main():
    name = sys.argv[1] if len(sys.argv) > 1 else "day"
    pal = PALETTES.get(name)
    if pal is None:
        raise SystemExit(f"unknown palette {name!r}; pick one of {', '.join(PALETTES)}")
    out = ASSETS / ("icon.png" if name == "day" else f"icon-{name}.png")
    ASSETS.mkdir(parents=True, exist_ok=True)
    render(pal).save(out, "PNG")
    print(f"wrote {out} ({SIZE}x{SIZE})")


if __name__ == "__main__":
    main()
