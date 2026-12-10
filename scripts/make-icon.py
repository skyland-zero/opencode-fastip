#!/usr/bin/env python3
"""画应用图标 `assets/icon.png`（1024×1024，扁平风）。

主题：网关名 `laputa`（天空之城）的飞行石 → 一颗切面宝石 + 一圈轨道环，
对应托盘里的「水晶 → 节点」记号。纯色块、无渐变、无文字；只依赖 Pillow。

    python scripts/make-icon.py
"""

from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "assets" / "icon.png"

SIZE = 1024
S = 4  # 超采样：形状先画大再缩小，边缘就是抗锯齿的
W = SIZE * S

BG = (23, 27, 54)
RING = (226, 170, 74)
SPARKLE = (250, 246, 235)


def px(v: float) -> int:
    """1024 设计坐标 → 超采样画布坐标。"""
    return int(round(v * S))


def poly(d, pts, fill):
    d.polygon([(px(x), px(y)) for x, y in pts], fill=fill)


def gem(d):
    T1, T2 = (420, 420), (604, 420)   # 台面两角
    G1, G2 = (716, 552), (308, 552)   # 腰线两端
    P = (512, 836)                   # 亭尖
    TB1, TB2 = (458, 458), (566, 458) # 台面下沿

    poly(d, [T1, T2, G1, P, G2], (95, 211, 245))
    poly(d, [T1, T2, TB2, TB1], (176, 242, 255))        # 台面
    poly(d, [T1, TB1, G2], (95, 200, 240))              # 冠左
    poly(d, [T2, TB2, G1], (56, 166, 218))              # 冠右
    poly(d, [TB1, TB2, G1, G2], (124, 224, 250))        # 冠前
    poly(d, [G2, (512, 552), P], (44, 126, 188))        # 亭左
    poly(d, [G1, (512, 552), P], (26, 90, 146))         # 亭右
    poly(d, [G2, (404, 552), P], (72, 168, 216))        # 亭左高光


def sparkles(d):
    poly(d, [(726, 330), (736, 356), (762, 366), (736, 376), (726, 402),
             (716, 376), (690, 366), (716, 356)], SPARKLE)
    poly(d, [(300, 660), (305, 673), (318, 678), (305, 683), (300, 696),
             (295, 683), (282, 678), (295, 673)], SPARKLE)


def main():
    canvas = Image.new("RGBA", (W, W), BG)
    d = ImageDraw.Draw(canvas)

    # 轨道环（在宝石后面）
    d.ellipse([px(232), px(468), px(792), px(652)], outline=RING, width=px(9))
    gem(d)
    sparkles(d)

    mask = Image.new("L", (W, W), 0)
    ImageDraw.Draw(mask).rounded_rectangle(
        [px(40), px(40), px(984), px(984)], radius=px(208), fill=255
    )
    out = Image.new("RGBA", (W, W), (0, 0, 0, 0))
    out.paste(canvas, (0, 0), mask)
    out = out.resize((SIZE, SIZE), Image.LANCZOS)

    OUT.parent.mkdir(parents=True, exist_ok=True)
    out.save(OUT, "PNG")
    # 开发运行时窗口/任务栏用的 .ico（打包后的 exe 自带图标，会忽略它）
    ico = OUT.with_suffix(".ico")
    out.save(ico, sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    print(f"wrote {OUT} ({SIZE}x{SIZE})")
    print(f"wrote {ico}")


if __name__ == "__main__":
    main()
