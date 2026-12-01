#!/usr/bin/env python3
"""把图标与版本信息写进已编译好的 exe（追加一个 .rsrc 节）。

为什么不用 windres / rc.exe：
    本项目的构建链是 stable-x86_64-pc-windows-gnu，机器上既没有 mingw 的
    windres，也没有 Windows SDK 的 rc.exe，winres / embed-resource 这类
    build script 都跑不起来。资源节内容本身只是「目录 + 数据」，结构固定、
    与代码无关，所以直接按 PE 规范手写一个 .rsrc 节追加进去。

用法：
    python scripts/embed_resources.py <exe> <ico> <version>

写入的资源：RT_ICON（各尺寸）、RT_GROUP_ICON（资源 ID 1）、RT_VERSION。
只接受「还没有 .rsrc 节」的 exe——每次发布都重新编译再跑本脚本。
"""

from __future__ import annotations

import argparse
import struct
from pathlib import Path

RT_ICON = 3
RT_GROUP_ICON = 14
RT_VERSION = 16
LANG_ZH_CN = 0x0804
ICON_GROUP_ID = 1


def align_up(n: int, a: int) -> int:
    return (n + a - 1) // a * a


def utf16z(s: str) -> bytes:
    return s.encode("utf-16-le") + b"\x00\x00"


def pad4(b: bytes) -> bytes:
    return b + b"\x00" * (align_up(len(b), 4) - len(b))


# ---------------------------------------------------------------- 图标


def parse_ico(data: bytes) -> list[dict]:
    reserved, itype, count = struct.unpack_from("<HHH", data, 0)
    if reserved != 0 or itype != 1:
        raise SystemExit("不是合法的 .ico 文件")
    entries = []
    for i in range(count):
        off = 6 + 16 * i
        w, h, colors, _res, planes, bits, size, offset = struct.unpack_from(
            "<BBBBHHII", data, off
        )
        blob = data[offset : offset + size]
        if len(blob) != size:
            raise SystemExit(f"第 {i} 个图标数据被截断")
        entries.append(
            {
                "width": w or 256,
                "height": h or 256,
                "colors": colors,
                "planes": planes,
                "bits": bits,
                "data": blob,
            }
        )
    return entries


def build_group_icon(entries: list[dict]) -> bytes:
    """GRPICONDIR：组图标表，逐项指向 RT_ICON（ID = 序号，从 1 起）。"""
    out = bytearray(struct.pack("<HHH", 0, 1, len(entries)))
    for idx, e in enumerate(entries, start=1):
        out += struct.pack(
            "<BBBBHHIH",
            0 if e["width"] >= 256 else e["width"],
            0 if e["height"] >= 256 else e["height"],
            e["colors"],
            0,
            e["planes"],
            e["bits"],
            len(e["data"]),
            idx,
        )
    return bytes(out)


# ---------------------------------------------------------------- 版本信息


def build_version_info(version: str, filename: str, description: str) -> bytes:
    parts = [int(p) for p in version.split(".")]
    while len(parts) < 4:
        parts.append(0)
    v = parts[:4]
    ms = (v[0] << 16) | v[1]
    ls = (v[2] << 16) | v[3]

    def node(
        key: str,
        value: bytes = b"",
        children: list[bytes] | None = None,
        value_len: int = 0,
        wtype: int = 1,
    ) -> bytes:
        head = struct.pack("<HHH", 0, value_len, wtype) + utf16z(key)
        body = pad4(head)
        if value:
            body += pad4(value)
        for c in children or []:
            body += c
        body += b"\x00" * (align_up(len(body), 4) - len(body))
        return struct.pack("<H", len(body)) + body[2:]

    def text_node(key: str, text: str) -> bytes:
        raw = utf16z(text)
        return node(key, raw, value_len=len(raw) // 2, wtype=1)

    fixed = struct.pack(
        "<13I",
        0xFEEF04BD,  # dwSignature
        0x00010000,  # dwStrucVersion
        ms,
        ls,
        ms,
        ls,
        0x3F,        # dwFileFlagsMask
        0,           # dwFileFlags
        0x00040004,  # dwFileOS = VOS_NT_WINDOWS32
        1,           # dwFileType = VFT_APP
        0,           # dwFileSubtype
        0,           # dwFileDateMS
        0,           # dwFileDateLS
    )

    strings = [
        text_node("CompanyName", "netease-smtc-inject"),
        text_node("FileDescription", description),
        text_node("FileVersion", f"{v[0]}.{v[1]}.{v[2]}.{v[3]}"),
        text_node("InternalName", "ncm-smtc-tool"),
        text_node("LegalCopyright", "MIT License"),
        text_node("OriginalFilename", filename),
        text_node("ProductName", description),
        text_node("ProductVersion", f"{v[0]}.{v[1]}.{v[2]}"),
    ]
    string_table = node("080404B0", children=strings, wtype=1)
    string_file_info = node("StringFileInfo", children=[string_table], wtype=1)
    translation = struct.pack("<HH", LANG_ZH_CN, 1200)
    var_file_info = node(
        "VarFileInfo",
        children=[node("Translation", translation, value_len=len(translation), wtype=0)],
        wtype=1,
    )
    return node(
        "VS_VERSION_INFO",
        fixed,
        children=[string_file_info, var_file_info],
        value_len=len(fixed),
        wtype=0,
    )


# ---------------------------------------------------------------- 资源节


def build_resource_section(tree: dict) -> tuple[bytes, list[tuple[int, int]]]:
    """tree: {type: {id: {lang: bytes}}} → (.rsrc 节内容, [(数据项偏移, 数据偏移)])"""
    dir_order: list[tuple] = [()]
    leaf_order: list[tuple] = []

    def walk(path: tuple, node: dict):
        for key, val in node.items():
            child = path + (key,)
            if isinstance(val, dict):
                dir_order.append(child)
                walk(child, val)
            else:
                leaf_order.append((path, key, val))

    walk((), tree)

    dir_off: dict[tuple, int] = {}
    cursor = 0
    for path in dir_order:
        dir_off[path] = cursor
        node = tree
        for k in path:
            node = node[k]
        cursor = align_up(cursor + 16 + 8 * len(node), 4)

    data_entry_off: dict[tuple, int] = {}
    for path, key, _ in leaf_order:
        data_entry_off[(path, key)] = cursor
        cursor = align_up(cursor + 16, 4)

    blob_off: dict[tuple, int] = {}
    for path, key, blob in leaf_order:
        cursor = align_up(cursor, 4)
        blob_off[(path, key)] = cursor
        cursor += len(blob)

    out = bytearray(cursor)

    def write_dir(path: tuple):
        node = tree
        for k in path:
            node = node[k]
        base = dir_off[path]
        # 本项目所有资源都用数字 ID，故命名条目数恒为 0；
        # 数字条目必须按 ID 升序排列，否则系统按二分查找会找不到。
        items = sorted(node.items(), key=lambda kv: kv[0])
        struct.pack_into(
            "<IIHHHH",
            out,
            base,
            0,
            0,
            0,
            0,
            0,          # NumberOfNamedEntries
            len(items), # NumberOfIdEntries
        )
        for i, (key, val) in enumerate(items):
            entry = base + 16 + 8 * i
            child = path + (key,)
            if isinstance(val, dict):
                struct.pack_into("<II", out, entry, key, 0x80000000 | dir_off[child])
                write_dir(child)
            else:
                struct.pack_into("<II", out, entry, key, data_entry_off[(path, key)])

    write_dir(())

    fixups: list[tuple[int, int]] = []
    for path, key, blob in leaf_order:
        off = data_entry_off[(path, key)]
        struct.pack_into("<IIII", out, off, 0, len(blob), 0, 0)
        fixups.append((off, blob_off[(path, key)]))
        start = blob_off[(path, key)]
        out[start : start + len(blob)] = blob

    return bytes(out), fixups


# ---------------------------------------------------------------- PE


def embed(exe: Path, ico: Path, version: str) -> None:
    data = bytearray(exe.read_bytes())
    pe_off = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe_off : pe_off + 4] != b"PE\0\0":
        raise SystemExit("不是 PE 文件")

    coff = pe_off + 4
    num_sec = struct.unpack_from("<H", data, coff + 2)[0]
    opt_size = struct.unpack_from("<H", data, coff + 16)[0]
    opt = coff + 20
    if struct.unpack_from("<H", data, opt)[0] != 0x20B:
        raise SystemExit("只处理 PE32+（x64）")

    sec_align = struct.unpack_from("<I", data, opt + 32)[0]
    file_align = struct.unpack_from("<I", data, opt + 36)[0]
    size_image = struct.unpack_from("<I", data, opt + 56)[0]
    size_headers = struct.unpack_from("<I", data, opt + 60)[0]
    size_init = struct.unpack_from("<I", data, opt + 8)[0]
    dd_off = opt + 112

    sec_table = opt + opt_size
    last_va = last_vsize = 0
    for i in range(num_sec):
        o = sec_table + 40 * i
        name = bytes(data[o : o + 8]).rstrip(b"\x00").decode(errors="replace")
        vs, va = struct.unpack_from("<II", data, o + 8)
        if name == ".rsrc":
            raise SystemExit("该 exe 已有 .rsrc 节：请重新编译后再运行本脚本")
        last_va, last_vsize = va, vs

    # ico 传 "-" 时只写版本信息（DLL 用不着图标）
    entries = [] if str(ico) == "-" else parse_ico(ico.read_bytes())
    tree: dict = {
        RT_ICON: {i: {LANG_ZH_CN: e["data"]} for i, e in enumerate(entries, start=1)},
        RT_GROUP_ICON: ({ICON_GROUP_ID: {LANG_ZH_CN: build_group_icon(entries)}} if entries else {}),
        RT_VERSION: {
            ICON_GROUP_ID: {
                LANG_ZH_CN: build_version_info(version, exe.name, "网易云 SMTC 高清封面注入器")
            }
        },
    }

    blob, fixups = build_resource_section(tree)
    blob = bytearray(blob)
    new_va = align_up(last_va + last_vsize, sec_align)
    for entry_off, data_off in fixups:
        struct.pack_into("<I", blob, entry_off, new_va + data_off)

    raw_size = align_up(len(blob), file_align)
    new_ptr = align_up(len(data), file_align)

    if entries:
        print(f"  图标条目 {len(entries)} 个：{[e['width'] for e in entries]} px")
    else:
        print("  仅写入版本信息（无图标）")
    print(f"  .rsrc VA 0x{new_va:x} / 文件偏移 0x{new_ptr:x} / {len(blob)} 字节")

    sec_slot = sec_table + 40 * num_sec
    if sec_slot + 40 > size_headers:
        raise SystemExit("节表空间不足，无法追加节头")

    new_sec = bytearray(40)
    new_sec[0:8] = b".rsrc\0\0\0"
    struct.pack_into(
        "<IIIIIIHHI",
        new_sec,
        8,
        len(blob),
        new_va,
        raw_size,
        new_ptr,
        0,
        0,
        0,
        0,
        0x40000040,  # CNT_INITIALIZED_DATA | MEM_READ
    )
    data[sec_slot : sec_slot + 40] = new_sec
    struct.pack_into("<H", data, coff + 2, num_sec + 1)
    struct.pack_into("<I", data, opt + 8, size_init + raw_size)
    struct.pack_into("<I", data, opt + 56, align_up(new_va + len(blob), sec_align))
    struct.pack_into("<II", data, dd_off + 8 * 2, new_va, len(blob))
    struct.pack_into("<I", data, opt + 64, 0)  # Checksum 置 0

    if len(data) < new_ptr:
        data += b"\x00" * (new_ptr - len(data))
    data += blob
    data += b"\x00" * (raw_size - len(blob))

    exe.write_bytes(data)
    old_image = size_image
    new_image = struct.unpack_from("<I", data, opt + 56)[0]
    print(f"  SizeOfImage 0x{old_image:x} → 0x{new_image:x}，文件 {len(data)} 字节")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("exe")
    ap.add_argument("ico")
    ap.add_argument("version")
    a = ap.parse_args()
    print(f"写入资源 → {a.exe}")
    embed(Path(a.exe), Path(a.ico), a.version)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
