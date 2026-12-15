"""Synthetic integrity and cross-build failures. No installed code is run."""
from functools import partial
from io import BytesIO
from pathlib import Path
import runpy
import struct
import tempfile
import unittest
import warnings
from zipfile import ZipFile
import zlib

verify = runpy.run_path(str(Path(__file__).with_name("verify-local-packages.py")))["verify"]
PROGRAM = b"test launcher"
HELPER = b"test helper"
NOTICES = b"test notices"
README = b"portable instructions"


def setup(blocks, extra=b""):
    contents = b"".join(struct.pack("<I", len(b)) + b for b in [b"head", *blocks])
    compressor = zlib.compressobj(wbits=-15)
    compressed = compressor.compress(contents) + compressor.flush() + extra
    header = struct.pack("<II12sII", 8, 0xDEADBEEF, b"NullsoftInst", 4, 32 + len(compressed))
    return (b"MZ" + bytes(510) + header + compressed
            + struct.pack("<I", zlib.crc32(header + compressed)))


class LocalPackages(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.verify = partial(verify, root=root)
        self.installer = root / "flowGo-0.1.0-x64-local-unsigned.exe"
        self.portable = root / "flowGo-0.1.0-x64-portable-local-unsigned.zip"
        for name, data in [("flowgo.exe", PROGRAM), ("target/release/flowgo.exe", PROGRAM),
                           ("flowgo-maintenance.exe", HELPER), ("THIRD-PARTY.txt", NOTICES),
                           ("packaging/windows/PORTABLE.md", README)]:
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        self.blocks = [HELPER, PROGRAM, NOTICES]
        self.installer.write_bytes(setup(self.blocks))
        self.entries = [("flowgo-portable.exe", PROGRAM), ("THIRD-PARTY.txt", NOTICES),
                        ("PORTABLE.md", README)]
        self.pack(self.entries)

    def pack(self, entries):
        buf = BytesIO()
        with warnings.catch_warnings(), ZipFile(buf, "w") as archive:
            warnings.filterwarnings("ignore", message="Duplicate name")
            for name, body in entries:
                archive.writestr(name, body)
        self.portable.write_bytes(buf.getvalue())

    def test_matching_materials(self):
        result = self.verify(self.installer, self.portable)
        self.assertEqual(result["portable_unpacked"], sum(len(b) for _, b in self.entries))

    def test_installer_damage_and_cross_build_files(self):
        data = self.installer.read_bytes()
        for sample in [data[:-1], data[:-4] + bytes(4), setup(self.blocks, b"trailing"),
                       setup([*self.blocks, PROGRAM]), setup([HELPER, b"old", NOTICES]),
                       setup([b"old", PROGRAM, NOTICES]), setup([HELPER, PROGRAM, b"old"])]:
            self.installer.write_bytes(sample)
            with self.assertRaises(ValueError):
                self.verify(self.installer, self.portable)

    def test_zip_must_have_exactly_three_matching_files(self):
        for entries in [self.entries[1:], self.entries + [self.entries[0]],
                        self.entries + [("config/settings.json", b"private")],
                        self.entries[:2] + [("PORTABLE.md", b"old")],
                        [("flowgo-portable.exe", b"old")] + self.entries[1:]]:
            self.pack(entries)
            with self.assertRaises(ValueError):
                self.verify(self.installer, self.portable)


if __name__ == "__main__":
    unittest.main()
