"""用导出的两版同场景 PNG 生成单文件展示页。需要 Pillow。"""
import base64
import json
from io import BytesIO
from PIL import Image
from pathlib import Path
import sys


def decode(images):
    """将应用导出的预乘 BGRA 缓冲区转换为有透明通道的 PNG。"""
    for path in images.glob("*_studio*.bmp"):
        with Image.open(path) as bmp:
            size = bmp.size
        for suffix, name in ((".bgra", path.stem), (".frost", path.stem + "_frost")):
            src = path.with_suffix(suffix)
            if src.is_file():
                image = Image.frombytes("RGBa", size, src.read_bytes(), "raw", "BGRa")
                image.convert("RGBA").save(images / (name + ".png"))


def build(images, output):
    names = [
        "before", "studio", "studio_hover-toggle", "studio_input", "studio_menu",
        "studio_frost",
    ]
    names.extend(f"studio_transparency={t}_frost={f}" for t in range(5) for f in range(5))
    names.extend(f"studio_weight={w}_size={s}" for w in range(300, 701, 100) for s in range(11, 21))
    data = {}
    for theme in ("light", "dark"):
        for name in names:
            key = f"{theme}_{name}"
            raw = (images / (key + ".png")).read_bytes()
            if raw[:8] != b"\x89PNG\r\n\x1a\n" or raw[16:24] != bytes.fromhex("000002f80000041c"):
                raise ValueError(f"{key} 需为 760 × 1052 PNG")
            if "weight=" in name:
                # 每组字体均为实际排版，独立压缩以控制单文件大小。
                with Image.open(BytesIO(raw)) as image, BytesIO() as buf:
                    image.save(buf, format="WEBP", quality=93, method=3)
                    data[key] = "data:image/webp;base64," + base64.b64encode(buf.getvalue()).decode("ascii")
            elif "transparency=" in name:
                # 无损 WebP 保留细小字形和玻璃边缘。
                with Image.open(BytesIO(raw)) as image, BytesIO() as buf:
                    image.save(buf, format="WEBP", lossless=True, method=2)
                    data[key] = "data:image/webp;base64," + base64.b64encode(buf.getvalue()).decode("ascii")
            else:
                data[key] = "data:image/png;base64," + base64.b64encode(raw).decode("ascii")
    page = Path(__file__).with_name("showcase.html.in").read_text(encoding="utf8")
    output.write_text(page.replace("__RENDERS__", json.dumps(data)), encoding="utf8")

if __name__ == "__main__":
    if len(sys.argv) not in (3, 4) or (len(sys.argv) == 4 and sys.argv[3] != "--decode"):
        raise SystemExit("build_showcase.py <预览目录> <输出页面> [--decode]")
    if len(sys.argv) == 4:
        decode(Path(sys.argv[1]))
    build(Path(sys.argv[1]), Path(sys.argv[2]))
