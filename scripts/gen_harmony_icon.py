#!/usr/bin/env python3
"""从 macOS 母版图标生成鸿蒙应用图标。

背景：macOS 的图标规范要求图形四周留约 10% 的透明边距（Apple icon grid，
1024 画布里实际图形约 824~832），而鸿蒙/Android 的图标要求图形铺满
1024 画布，由系统蒙版负责裁圆角。把 macOS 母版直接当鸿蒙图标用，
装到手机上就会比别的图标小一圈（透明边距被一起渲染进去了）。

另外母版里亮色图形只占 54%（450/832），放到鸿蒙桌面上偏空，系统图标
一般落在 55%~62%，所以这里顺手把图形放大到 --glyph 指定的占比。

流程：
  1. 裁掉透明边距，取实际图形（832x832）；
  2. 把旧的亮色图形用周围深色像素补掉（归一化卷积），得到干净底板；
  3. 逐行用边界像素颜色向外延展，补满圆角外的透明区（不能直接转 RGB，
     否则透明角落会变成纯黑），底板铺满 1024；
  4. 亮色图形按 --glyph 放大、居中贴回；
  5. 写回鸿蒙工程的两个图标位置。

用法：
  python3 scripts/gen_harmony_icon.py            # 默认 0.61
  python3 scripts/gen_harmony_icon.py --glyph 0.65
"""

import argparse
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "crates/qrrelay-desktop/icons/icon.png"
TARGETS = [
    ROOT / "harmony/AppScope/resources/base/media/app_icon.png",
    ROOT / "harmony/entry/src/main/resources/base/media/icon.png",
]
CANVAS = 1024
OPAQUE = 250  # alpha 阈值，低于它算边缘抗锯齿像素


def load_art() -> tuple[Image.Image, np.ndarray]:
    """返回裁掉透明边距的图形，以及亮色图形（前景）的布尔蒙版。"""
    src = Image.open(SRC).convert("RGBA")
    bbox = src.getchannel("A").getbbox()
    if bbox is None:
        raise SystemExit(f"{SRC} 全是透明像素")
    art = src.crop(bbox)
    arr = np.asarray(art)
    glyph = (arr[..., 0] > 180) & (arr[..., 1] > 180) & (arr[..., 2] > 180)
    ys, xs = np.nonzero(glyph)
    print(f"母版图形 {bbox} = {art.size[0]}x{art.size[1]}，亮色图形 "
          f"{xs.max() - xs.min() + 1}px（占 {(xs.max() - xs.min() + 1) / art.size[0]:.0%}）")
    return art, glyph


def _blur(x: np.ndarray, sigma: float) -> np.ndarray:
    """PIL 的高斯模糊只吃 8bit 图，量化后再还原到 [0,1]。"""
    planes = []
    for i in range(x.shape[-1]):
        p = Image.fromarray((np.clip(x[..., i], 0, 1) * 255).round().astype(np.uint8))
        planes.append(np.asarray(p.filter(ImageFilter.GaussianBlur(sigma)), np.float32) / 255.0)
    return np.stack(planes, axis=-1)


def erase_glyph(art: Image.Image, glyph: np.ndarray, sigma: float = 60.0) -> Image.Image:
    """用周围深色像素补掉亮色图形（归一化卷积，不会把白色糊进去）。

    保留 alpha：圆角外的透明区还要靠 extend_edges 判断左右边界，
    直接转 RGB 会把透明角落变成纯黑。
    """
    rgb = np.asarray(art.convert("RGB"), np.float32) / 255.0
    weight = (~glyph).astype(np.float32)[..., None]
    filled = _blur(rgb * weight, sigma) / np.maximum(_blur(weight, sigma), 1e-4)
    out = np.where(glyph[..., None], filled, rgb)
    alpha = np.asarray(art.getchannel("A"), np.uint8)[..., None]
    rgba = np.concatenate([(np.clip(out, 0, 1) * 255).round().astype(np.uint8), alpha], axis=-1)
    return Image.fromarray(rgba, "RGBA")


def extend_edges(img: Image.Image) -> Image.Image:
    """逐行用左右边界像素的颜色向两侧延展，补满圆角外的透明区。"""
    arr = np.asarray(img.convert("RGBA")).copy()
    solid = arr[..., 3] >= OPAQUE
    for y in range(arr.shape[0]):
        xs = np.nonzero(solid[y])[0]
        if xs.size == 0:
            continue
        left, right = int(xs[0]), int(xs[-1])
        arr[y, :left, :3] = arr[y, left, :3]
        arr[y, right + 1:, :3] = arr[y, right, :3]
    arr[..., 3] = 255
    return Image.fromarray(arr, "RGBA")


def compose(plate: Image.Image, art: Image.Image, glyph: np.ndarray, ratio: float) -> Image.Image:
    """底板铺满画布，亮色图形按 ratio 宽度等比放大后居中贴回。"""
    side = round(ratio * CANVAS)
    offset = (CANVAS - side) // 2

    ys, xs = np.nonzero(glyph)
    x0, y0 = int(xs.min()), int(ys.min())
    x1, y1 = int(xs.max()) + 1, int(ys.max()) + 1
    alpha = Image.fromarray((glyph[y0:y1, x0:x1] * 255).astype(np.uint8)).resize(
        (side, side), Image.LANCZOS
    )

    tone = tuple(int(v) for v in np.asarray(art)[glyph].mean(axis=0)[:3])
    canvas = plate.convert("RGB")
    canvas.paste(Image.new("RGBA", (side, side), (*tone, 255)), (offset, offset), alpha)
    return canvas


def build(art: Image.Image, glyph: np.ndarray, ratio: float) -> Image.Image:
    plate = extend_edges(erase_glyph(art, glyph)).convert("RGB")
    return compose(plate.resize((CANVAS, CANVAS), Image.LANCZOS), art, glyph, ratio)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--glyph", type=float, default=0.61,
                    help="图形占画布宽度的比例，默认 0.61（母版是 0.54）")
    args = ap.parse_args()
    if args.glyph <= 0.54:
        raise SystemExit("占比要大于母版的 0.54，否则盖不住原图形、会出现重影")

    art, glyph = load_art()
    icon = build(art, glyph, args.glyph).convert("RGBA")

    for target in TARGETS:
        target.parent.mkdir(parents=True, exist_ok=True)
        icon.save(target, "PNG", optimize=True)
        print(f"已写入 {target.relative_to(ROOT)}  {CANVAS}x{CANVAS} 全出血，"
              f"图形占 {args.glyph:.0%}")


if __name__ == "__main__":
    main()
