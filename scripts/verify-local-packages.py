"""Read-only checks for the project's unsigned local NSIS and portable builds."""
import argparse
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import re
import struct
from zipfile import ZipFile
import zlib


ROOT = Path(__file__).resolve().parents[1]
MAX_INSTALLER = 40_000_000
MAX_UNPACKED = 96 * 1024 * 1024


def read_bounded(path, limit=MAX_UNPACKED):
    with path.open("rb") as src:
        data = src.read(limit + 1)
    if not data or len(data) > limit:
        raise ValueError(f"Unexpected file size for {path.name}")
    return data


def installer_blocks(data):
    # Only the layout emitted by packaging/windows/flowgo.nsi (solid zlib,
    # unsigned x64 local package). Refuse unknown formats and appended data.
    marker = b"\xef\xbe\xad\xdeNullsoftInst"
    pos = data.find(marker)
    if (not data.startswith(b"MZ") or pos < 516 or (pos - 4) % 512
            or pos + 28 >= len(data) or data.count(marker) != 1):
        raise ValueError("Unexpected local NSIS header")
    header_size, archive_size = struct.unpack_from("<II", data, pos + len(marker))
    if archive_size != len(data) - pos + 4:
        raise ValueError("Unexpected archive size")
    if zlib.crc32(data[512:-4]) != int.from_bytes(data[-4:], "little"):
        raise ValueError("Installer CRC mismatch")
    stream = zlib.decompressobj(-15)
    payload = stream.decompress(data[pos + 24:-4], MAX_UNPACKED + 1)
    if not stream.eof or stream.unused_data or len(payload) > MAX_UNPACKED:
        raise ValueError("Incomplete, oversized or trailing compressed data")
    blocks = []
    offset = 0
    while offset < len(payload):
        if len(blocks) >= 64 or offset + 4 > len(payload):
            raise ValueError("Unexpected NSIS block table")
        length, = struct.unpack_from("<I", payload, offset)
        offset += 4
        if not length or offset + length > len(payload):
            raise ValueError("Invalid NSIS block size")
        blocks.append(payload[offset:offset + length])
        offset += length
    if not blocks or len(blocks[0]) != header_size:
        raise ValueError("NSIS metadata length mismatch")
    return blocks[1:]


def check_portable(archive, expected):
    entries = archive.infolist()
    if len(entries) != len(expected) or set(archive.namelist()) != set(expected):
        raise ValueError("Unexpected, missing or duplicate portable file")
    for info in entries:
        original = expected[info.filename]
        if info.file_size != len(original) or archive.read(info) != original:
            raise ValueError(f"Portable file mismatch for {info.filename}")


def describe(data):
    return dict(bytes=len(data), sha256=sha256(data).hexdigest().upper())


def verify(installer, portable, *, root=ROOT):
    match = re.fullmatch(r"flowGo-(\d+\.\d+\.\d+)-x64-local-unsigned\.exe", installer.name)
    if not match or portable.name != f"flowGo-{match[1]}-x64-portable-local-unsigned.zip":
        raise ValueError("Supply matching, unsigned local builds")
    folder = installer.parent
    program = read_bounded(root / "target/release/flowgo.exe")
    if program != read_bounded(folder / "flowgo.exe"):
        raise ValueError("Staged desktop executable differs from Release")
    helper = read_bounded(folder / "flowgo-maintenance.exe")
    materials = {
        "flowgo-portable.exe": program,
        "THIRD-PARTY.txt": read_bounded(portable.parent / "THIRD-PARTY.txt"),
        "PORTABLE.md": read_bounded(root / "packaging/windows/PORTABLE.md"),
    }
    setup = read_bounded(installer, MAX_INSTALLER)
    blocks = installer_blocks(setup)
    for name, body in [("flowgo.exe", program), ("flowgo-maintenance.exe", helper),
                       ("THIRD-PARTY.txt", materials["THIRD-PARTY.txt"])]:
        if blocks.count(body) != 1:
            raise ValueError(f"Missing, duplicate or changed installer payload for {name}")
    compressed = read_bounded(portable)
    with ZipFile(BytesIO(compressed)) as archive:
        check_portable(archive, materials)
    return dict(version=match[1], installer=describe(setup), portable=describe(compressed),
                helper=describe(helper), files={k: describe(v) for k, v in materials.items()},
                portable_unpacked=sum(map(len, materials.values())))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("installer", type=Path)
    parser.add_argument("portable", type=Path)
    args = parser.parse_args()
    print(json.dumps(verify(args.installer, args.portable), indent=2))

