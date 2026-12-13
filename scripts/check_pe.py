import argparse
import json
import struct
import sys
from pathlib import Path


def validate(path, version, require_static):
    image = Path(path).read_bytes()

    def number(offset, pattern):
        return struct.unpack_from(pattern, image, offset)[0]

    if image[:2] != b"MZ":
        raise ValueError("DOS signature is missing")
    pe = number(0x3C, "<I")
    if image[pe : pe + 4] != b"PE\0\0":
        raise ValueError("PE signature is missing")
    if number(pe + 4, "<H") != 0x8664:
        raise ValueError("expected the x86_64 Windows target")
    optional = pe + 24
    if number(optional, "<H") != 0x20B:
        raise ValueError("expected a PE32+ image")
    if number(optional + 68, "<H") != 2:
        raise ValueError("expected the Windows GUI subsystem")
    stack = number(optional + 72, "<Q")
    if stack < 8388608:
        raise ValueError("main-thread stack is smaller than 8 MiB")
    sections = []
    table = optional + number(pe + 20, "<H")
    for index in range(number(pe + 6, "<H")):
        offset = table + index * 40
        sections.append(
            tuple(number(offset + field, "<I") for field in (8, 12, 16, 20))
        )

    def file_offset(rva):
        for virtual_size, address, raw_size, raw in sections:
            if address <= rva < address + max(virtual_size, raw_size):
                delta = rva - address
                if delta >= raw_size or raw + delta >= len(image):
                    raise ValueError("RVA has no on-disk data")
                return raw + delta
        raise ValueError("RVA is outside every section")

    def directory(index):
        if number(optional + 108, "<I") <= index:
            raise ValueError("required data directory is missing")
        return number(optional + 112 + index * 8, "<I")

    imports = []
    import_rva = directory(1)
    if import_rva:
        offset = file_offset(import_rva)
        for index in range(1024):
            entry = offset + 20 * index
            values = struct.unpack_from("<IIIII", image, entry)
            if not any(values):
                break
            name = file_offset(values[3])
            end = image.index(0, name)
            imports.append(image[name:end].decode("ascii"))
        else:
            raise ValueError("import directory is unterminated")
    crt = [
        name
        for name in imports
        if name.lower().startswith(("vcruntime", "msvcp", "msvcr", "api-ms-win-crt-"))
        or name.lower() == "ucrtbase.dll"
    ]
    if require_static and crt:
        raise ValueError("external CRT imports: " + ", ".join(crt))

    resource_rva = directory(2)
    if not resource_rva:
        raise ValueError("resource directory is missing")
    resources = {}

    def walk(relative, keys):
        if len(keys) > 3:
            raise ValueError("resource nesting is invalid")
        offset = file_offset(resource_rva + relative)
        count = number(offset + 12, "<H") + number(offset + 14, "<H")
        if count > 1024:
            raise ValueError("resource directory is oversized")
        for index in range(count):
            name, child = struct.unpack_from("<II", image, offset + 16 + 8 * index)
            if name & 0x80000000:
                label = file_offset(resource_rva + (name & 0x7FFFFFFF))
                length = number(label, "<H")
                name = image[label + 2 : label + 2 + 2 * length].decode("utf-16-le")
            current = keys + (name,)
            if child & 0x80000000:
                walk(child & 0x7FFFFFFF, current)
            else:
                entry = file_offset(resource_rva + child)
                rva, size = struct.unpack_from("<II", image, entry)
                data = file_offset(rva)
                if data + size > len(image):
                    raise ValueError("resource data is truncated")
                resources[current] = image[data : data + size]

    walk(0, ())

    def resource(kind):
        values = [
            data
            for keys, data in resources.items()
            if len(keys) == 3 and keys[:2] == (kind, 1)
        ]
        if not values:
            raise ValueError(f"resource type {kind}, ID 1 is missing")
        return values[0]

    import xml.etree.ElementTree as xml

    manifest = xml.fromstring(resource(24))
    levels = [
        item for item in manifest.iter() if item.tag.endswith("requestedExecutionLevel")
    ]
    if (
        len(levels) != 1
        or levels[0].get("level") != "asInvoker"
        or levels[0].get("uiAccess") != "false"
    ):
        raise ValueError("manifest does not preserve asInvoker/uiAccess=false")
    icon = resource(14)
    reserved, kind, count = struct.unpack_from("<HHH", icon)
    if reserved != 0 or kind != 1 or len(icon) < 6 + 14 * count:
        raise ValueError("icon group is invalid")
    sizes = []
    for index in range(count):
        width, height = struct.unpack_from("<BB", icon, 6 + 14 * index)
        width, height = width or 256, height or 256
        if width != height:
            raise ValueError("icon frame is not square")
        sizes.append(width)
    if not {16, 32, 48, 256}.issubset(sizes):
        raise ValueError("icon group lacks required frame sizes")

    info = resource(16)
    strings = {}
    fixed = None

    def version_node(start):
        nonlocal fixed
        length, value_length, value_type = struct.unpack_from("<HHH", info, start)
        if length < 6 or start + length > len(info):
            raise ValueError("VERSIONINFO block is invalid")
        cursor = start + 6
        key_start = cursor
        while struct.unpack_from("<H", info, cursor)[0]:
            cursor += 2
            if cursor >= start + length:
                raise ValueError("VERSIONINFO key is unterminated")
        key = info[key_start:cursor].decode("utf-16-le")
        cursor = (cursor + 2 + 3) & ~3
        value_end = cursor + value_length * (2 if value_type else 1)
        if value_end > start + length:
            raise ValueError("VERSIONINFO value is truncated")
        if key == "VS_VERSION_INFO":
            fixed = info[cursor:value_end]
        elif value_type and value_length:
            strings[key] = info[cursor:value_end].decode("utf-16-le").rstrip("\0")
        cursor = (value_end + 3) & ~3
        while cursor + 6 <= start + length:
            child_length = struct.unpack_from("<H", info, cursor)[0]
            if child_length == 0:
                break
            version_node(cursor)
            cursor = (cursor + child_length + 3) & ~3

    version_node(0)
    expected = {
        "FileDescription": "WSLDesktop",
        "ProductName": "WSLDesktop",
        "CompanyName": "huanghanye0",
        "InternalName": "WSLDesktop",
        "OriginalFilename": "wsldesktop.exe",
        "LegalCopyright": "Copyright (c) 2026 huanghanye0",
        "FileVersion": version,
        "ProductVersion": version,
    }
    for key, value in expected.items():
        if strings.get(key) != value:
            raise ValueError(
                f"VERSIONINFO {key}: expected {value!r}, found {strings.get(key)!r}"
            )
    if (
        fixed is None
        or len(fixed) < 52
        or struct.unpack_from("<I", fixed)[0] != 0xFEEF04BD
    ):
        raise ValueError("fixed version information is invalid")
    first, second = struct.unpack_from("<II", fixed, 8)
    numeric = (first >> 16, first & 65535, second >> 16, second & 65535)
    base = version.split("-", 1)[0].split("+", 1)[0]
    if numeric != tuple(int(part) for part in base.split(".")) + (0,):
        raise ValueError("numeric file version differs from the package version")
    return {
        "version": version,
        "subsystem": "Windows GUI",
        "stack_bytes": stack,
        "manifest": "asInvoker",
        "icon_sizes": sizes,
        "crt_imports": crt,
        "imports": imports,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(
        description="Validate WSLDesktop's Windows PE metadata and CRT imports"
    )
    parser.add_argument("executable")
    parser.add_argument("--version", required=True)
    parser.add_argument("--require-static-crt", action="store_true")
    options = parser.parse_args()
    try:
        print(
            json.dumps(
                validate(
                    options.executable, options.version, options.require_static_crt
                ),
                indent=2,
            )
        )
    except (OSError, ValueError, struct.error) as error:
        print(f"PE validation failed: {error}", file=sys.stderr)
        sys.exit(1)
