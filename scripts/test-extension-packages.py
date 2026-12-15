"""Regression checks for candidate extensions, without a browser or installed host."""
from io import BytesIO
import json
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
import warnings
from zipfile import ZipFile

build = runpy.run_path(str(Path(__file__).with_name("build-browser-extensions.py")))
scripts = build["SCRIPTS"]
sources = {name: (build["SOURCE"] / name).read_bytes()
           for name in ("chromium.json", "firefox.json", *scripts)}


def archive(pairs):
    buffer = BytesIO()
    with ZipFile(buffer, "w") as output, warnings.catch_warnings():
        warnings.filterwarnings("ignore", "Duplicate name:")
        for name, data in pairs:
            output.writestr(name, data)
    return buffer.getvalue()


class ExtensionPackages(unittest.TestCase):
    def test_embedded_files_must_all_match(self):
        with TemporaryDirectory() as root:
            desktop = Path(root) / "fake.exe"
            desktop.write_bytes(b"\0".join(sources.values()))
            build["verify_embedded"](desktop, sources)
            for missing in sources:
                with self.subTest(missing=missing), self.assertRaisesRegex(ValueError, missing):
                    desktop.write_bytes(b"\0".join(data for name, data in sources.items() if name != missing))
                    build["verify_embedded"](desktop, sources)

    def test_manifest_changes_require_review(self):
        for firefox in (False, True):
            build["checked_manifest"](firefox, sources)
        cases = [
            ("chromium.json", "incognito", "split"),
            ("chromium.json", "background", {"service_worker": "other.js"}),
            ("chromium.json", "host_permissions", ["<all_urls>"]),
            ("chromium.json", "optional_permissions", ["tabs", "history"]),
            ("chromium.json", "permissions", ["tabs", "nativeMessaging"]),
            ("chromium.json", "key", "AAAA"),
            ("firefox.json", "action.default_popup", "other.html"),
            ("firefox.json", "action.extra", True),
            ("firefox.json", "browser_specific_settings.gecko.id", "other@example.org"),
            ("firefox.json", "browser_specific_settings.gecko.extra", True),
        ]
        for name, field, value in cases:
            manifest = json.loads(sources[name])
            *parents, key = field.split(".")
            target = manifest
            for parent in parents:
                target = target[parent]
            target[key] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                build["checked_manifest"](name == "firefox.json", {name: json.dumps(manifest).encode()})

    def test_unverified_script_never_runs(self):
        entries = list(sources.items())
        with patch("subprocess.run") as node:
            for pairs in (entries[:-1], entries + [entries[-1]], entries + [("../extra", b"")],
                          entries[:-1] + [(entries[-1][0], b"modified")]):
                with self.assertRaises(ValueError):
                    build["verify_archive"](archive(pairs), sources, True)
            node.assert_not_called()
            build["verify_archive"](archive(entries), sources, True)
            node.assert_called_once()


if __name__ == "__main__":
    unittest.main()
