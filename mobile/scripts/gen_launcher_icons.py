"""从 PC 的应用图标（pc-gpui/crates/app/assets/icon.icns 的 1024 像素图）生成 Android 启动图标，写进
mobile/android/app/src/main/res/。需要 Pillow。改了 PC 图标后重跑一次：

  python mobile/scripts/gen_launcher_icons.py

PC 图标 = 纯色蓝底（#3B82F6）圆角方块 + 中间一张白色清单纸。生成：
- 自适应图标（Android 8+，mipmap-anydpi-v26/ic_launcher.xml）：背景 = 同一种蓝（values/ic_launcher_background.xml），
  前景 = 整个 PC 图标缩到画布的 60% 居中（圆角外是透明的，露出同色的背景，看起来就是蓝底上一张纸；纸高约为可见区域 72dp 的
  55%，对角线落在 66dp 的安全圆里，各家启动器的圆形 / 方形遮罩都裁不到它）
- 单色层（Android 13 主题图标）：纸张的白色部分（勾选框、横线留空），系统按主题着色
- 旧图标（Android 7.x，minSdk 24）：mipmap-*/ic_launcher.png = PC 图标原样缩放
"""

from __future__ import annotations

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "pc-gpui" / "crates" / "app" / "assets" / "icon.icns"
RES = ROOT / "mobile" / "android" / "app" / "src" / "main" / "res"

BACKGROUND = "#3B82F6"
# 前景占画布（108dp）的比例。纸张约占 PC 图标的 56% × 62%：0.60 时纸高 ≈ 40dp（可见区域 72dp 的 55%），
# 半对角线 ≈ 27dp < 安全圆半径 33dp
FOREGROUND_SCALE = 0.60
# 单色层：比这更白的像素算纸张（纸上的横线是 #E5E7EB，勾选框是蓝色，都低于它，留空）
WHITE_THRESHOLD = 245

# 密度 → 倍率（mdpi = 1）
DENSITIES = {"mdpi": 1, "hdpi": 1.5, "xhdpi": 2, "xxhdpi": 3, "xxxhdpi": 4}

ADAPTIVE_XML = """<?xml version="1.0" encoding="utf-8"?>
<!-- 由 mobile/scripts/gen_launcher_icons.py 生成，不要手改 -->
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background" />
    <foreground android:drawable="@mipmap/ic_launcher_foreground" />
    <monochrome android:drawable="@mipmap/ic_launcher_monochrome" />
</adaptive-icon>
"""

COLOR_XML = f"""<?xml version="1.0" encoding="utf-8"?>
<!-- 由 mobile/scripts/gen_launcher_icons.py 生成：与 PC 图标的蓝底同色 -->
<resources>
    <color name="ic_launcher_background">{BACKGROUND}</color>
</resources>
"""


def load_source() -> Image.Image:
    im = Image.open(SOURCE)
    im.size = (1024, 1024)  # icns 里取 512@2x
    im.load()
    return im.convert("RGBA")


def flatten_on_background(src: Image.Image) -> Image.Image:
    """铺到同色蓝底上，并把接近这种蓝的像素（圆角方块边缘的抗锯齿）统一成同一种蓝：否则缩小后在背景上留一圈淡淡的方框"""
    blue = tuple(int(BACKGROUND[i : i + 2], 16) for i in (1, 3, 5))
    flat = Image.new("RGBA", src.size, (*blue, 255))
    flat.alpha_composite(src)
    px = flat.load()
    w, h = flat.size
    for y in range(h):
        for x in range(w):
            r, g, b, _ = px[x, y]
            if abs(r - blue[0]) + abs(g - blue[1]) + abs(b - blue[2]) <= 24:
                px[x, y] = (*blue, 255)
    return flat


def centered(src: Image.Image, canvas: int, scale: float) -> Image.Image:
    size = round(canvas * scale)
    layer = Image.new("RGBA", (canvas, canvas), (0, 0, 0, 0))
    scaled = src.resize((size, size), Image.LANCZOS)
    offset = (canvas - size) // 2
    layer.alpha_composite(scaled, (offset, offset))
    return layer


def monochrome(src: Image.Image) -> Image.Image:
    out = Image.new("RGBA", src.size, (0, 0, 0, 0))
    px_in = src.load()
    px_out = out.load()
    w, h = src.size
    for y in range(h):
        for x in range(w):
            r, g, b, a = px_in[x, y]
            if a > 0 and min(r, g, b) >= WHITE_THRESHOLD:
                px_out[x, y] = (255, 255, 255, a)
    return out


def save(img: Image.Image, path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    img.save(path, optimize=True)
    print(path.relative_to(ROOT))


def main() -> None:
    src = load_source()
    flat = flatten_on_background(src)
    mono_src = monochrome(src)
    for name, factor in DENSITIES.items():
        folder = RES / f"mipmap-{name}"
        adaptive = round(108 * factor)
        save(centered(flat, adaptive, FOREGROUND_SCALE), folder / "ic_launcher_foreground.png")
        save(centered(mono_src, adaptive, FOREGROUND_SCALE), folder / "ic_launcher_monochrome.png")
        legacy = round(48 * factor)
        save(src.resize((legacy, legacy), Image.LANCZOS), folder / "ic_launcher.png")
    anydpi = RES / "mipmap-anydpi-v26" / "ic_launcher.xml"
    anydpi.parent.mkdir(parents=True, exist_ok=True)
    anydpi.write_text(ADAPTIVE_XML, encoding="utf-8", newline="\n")
    print(anydpi.relative_to(ROOT))
    color = RES / "values" / "ic_launcher_background.xml"
    color.write_text(COLOR_XML, encoding="utf-8", newline="\n")
    print(color.relative_to(ROOT))


if __name__ == "__main__":
    main()
