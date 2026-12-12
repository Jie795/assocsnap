"""生成 AssocSnap 的应用图标。

产物（提交进仓库，构建时会用到）：
  assets/app-icon.png        1024×1024，用于 README 与仓库配图
  assets/app-icon.ico        16/20/24/32/40/48/64/96/128/256 多尺寸，嵌入 exe
  assets/app-icon-64.rgba    64×64 原始 RGBA，运行时作为窗口/任务栏图标
  assets/repo-social.png     1280×640，GitHub 社交预览（需在网页端上传）

用法：python scripts/make_icon.py
"""

from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
ASSETS.mkdir(exist_ok=True)

SIZE = 1024
SS = 2  # 超采样倍数
W = SIZE * SS

TOP = (59, 130, 246)     # #3B82F6
BOTTOM = (29, 52, 145)   # #1D3491
INK = (255, 255, 255)

FONT_CANDIDATES = [
    r"C:\Windows\Fonts\segoeuib.ttf",
    r"C:\Windows\Fonts\seguisb.ttf",
    r"C:\Windows\Fonts\arialbd.ttf",
]

# 中文需要 CJK 字体，Segoe UI 里没有汉字字形
CJK_FONT_CANDIDATES = [
    r"C:\Windows\Fonts\msyhbd.ttc",
    r"C:\Windows\Fonts\msyh.ttc",
    r"C:\Windows\Fonts\simhei.ttf",
    r"C:\Windows\Fonts\simsun.ttc",
]


def load_font(px: int) -> ImageFont.FreeTypeFont:
    for p in FONT_CANDIDATES:
        if Path(p).is_file():
            return ImageFont.truetype(p, px)
    return ImageFont.load_default()


def load_cjk_font(px: int) -> ImageFont.FreeTypeFont:
    for p in CJK_FONT_CANDIDATES:
        if Path(p).is_file():
            return ImageFont.truetype(p, px)
    return load_font(px)


def vertical_gradient(size: int, top, bottom) -> Image.Image:
    img = Image.new("RGB", (1, size))
    px = img.load()
    for y in range(size):
        t = y / max(1, size - 1)
        px[0, y] = tuple(round(top[i] + (bottom[i] - top[i]) * t) for i in range(3))
    return img.resize((size, size), Image.BICUBIC)


def rounded_mask(size: int, radius: int) -> Image.Image:
    mask = Image.new("L", (size, size), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, size - 1, size - 1), radius=radius, fill=255)
    return mask


def build_icon() -> Image.Image:
    base = vertical_gradient(W, TOP, BOTTOM)

    # 左上角高光，增加一点层次
    gloss = Image.new("L", (W, W), 0)
    gd = ImageDraw.Draw(gloss)
    gd.ellipse((-W * 0.35, -W * 0.75, W * 1.05, W * 0.55), fill=46)
    white = Image.new("RGB", (W, W), (255, 255, 255))
    base = Image.composite(white, base, gloss.point(lambda v: min(v, 255)))

    draw = ImageDraw.Draw(base)
    # 字母 A：粗体、居中偏上
    font = load_font(int(W * 0.62))
    draw.text((W / 2, W * 0.47), "A", font=font, fill=INK, anchor="mm")

    # 底部一条细白线，暗示“快照基线”
    bar_w = int(W * 0.30)
    bar_h = max(2, int(W * 0.028))
    x0 = (W - bar_w) // 2
    y0 = int(W * 0.755)
    draw.rounded_rectangle((x0, y0, x0 + bar_w, y0 + bar_h), radius=bar_h // 2, fill=INK)

    # 圆角裁切
    base.putalpha(rounded_mask(W, int(W * 0.225)))
    return base.resize((SIZE, SIZE), Image.LANCZOS)


def build_social(icon: Image.Image) -> Image.Image:
    w, h = 1280, 640
    img = Image.new("RGB", (w, h), (12, 20, 38))
    d = ImageDraw.Draw(img)
    for y in range(h):
        t = y / (h - 1)
        d.line([(0, y), (w, y)], fill=(round(12 + 20 * t), round(20 + 28 * t), round(38 + 52 * t)))
    big = icon.resize((320, 320), Image.LANCZOS)
    img.paste(big, (90, (h - 320) // 2), big)
    title_font = load_font(96)
    sub_font = load_cjk_font(38)
    d.text((470, 232), "AssocSnap", font=title_font, fill=(255, 255, 255))
    d.text((474, 350), "Windows 默认打开方式快照管理", font=sub_font, fill=(190, 205, 230))
    d.text((474, 414), "备份 · 对比 · 一键恢复 · 锁定检测", font=sub_font, fill=(140, 160, 195))
    return img


def main() -> None:
    icon = build_icon()
    icon.save(ASSETS / "app-icon.png")

    sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
    icon.save(ASSETS / "app-icon.ico", sizes=[(s, s) for s in sizes])

    rgba = icon.resize((64, 64), Image.LANCZOS).convert("RGBA")
    (ASSETS / "app-icon-64.rgba").write_bytes(rgba.tobytes())

    build_social(icon).save(ASSETS / "repo-social.png")

    for name in ("app-icon.png", "app-icon.ico", "app-icon-64.rgba", "repo-social.png"):
        p = ASSETS / name
        print(f"{name}: {p.stat().st_size} bytes")


if __name__ == "__main__":
    main()
