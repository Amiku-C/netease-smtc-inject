#!/usr/bin/env python3
"""由 icon.png 生成多尺寸 icon.ico。

小尺寸（≤64）用 BMP 存，兼容性最稳；128 / 256 用 PNG 存，
否则 256 档单张就是 256×256×4 ≈ 262 KB，比整张图还大。

用法：
    python scripts/make_icon.py [源图] [输出]
"""

from __future__ import annotations

import io
import struct
import sys
from pathlib import Path

from PIL import Image

SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
PNG_FROM = 128  # 从这一档起用 PNG 压缩


def bmp_entry(img: Image.Image) -> tuple[tuple[int, int, int, int], bytes]:
    """借 Pillow 写单档 BMP 格式 ICO，再把它那一段数据抠出来。"""
    buf = io.BytesIO()
    img.save(buf, format="ICO", sizes=[img.size], bitmap_format="bmp")
    data = buf.getvalue()
    _r, _t, count = struct.unpack_from("<HHH", data, 0)
    assert count == 1
    w, h, colors, _res, _planes, bits, size, offset = struct.unpack_from("<BBBBHHII", data, 6)
    # Pillow 写出来的 planes 是 0，资源管理器能认，但按规范应为 1
    return (w, h, colors, 0, 1, bits), data[offset : offset + size]


def main() -> int:
    src = Path(sys.argv[1] if len(sys.argv) > 1 else "tool/assets/icon.png")
    out = Path(sys.argv[2] if len(sys.argv) > 2 else "tool/assets/icon.ico")
    base = Image.open(src).convert("RGBA")

    entries = []
    for size in SIZES:
        img = base.resize((size, size), Image.LANCZOS)
        if size >= PNG_FROM:
            buf = io.BytesIO()
            img.save(buf, format="PNG", optimize=True)
            blob = buf.getvalue()
            byte = 0 if size >= 256 else size  # 256 在 ICO 头里必须写 0
            entries.append(((byte, byte, 0, 0, 1, 32), blob))
        else:
            entries.append(bmp_entry(img))

    header = struct.pack("<HHH", 0, 1, len(entries))
    offset = 6 + 16 * len(entries)
    table = b""
    payload = b""
    for (w, h, colors, _res, planes, bits), blob in entries:
        table += struct.pack("<BBBBHHII", w, h, colors, 0, planes, bits, len(blob), offset)
        payload += blob
        offset += len(blob)

    out.write_bytes(header + table + payload)
    print(f"{out}  {len(header + table + payload)} 字节  档位 {SIZES}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
