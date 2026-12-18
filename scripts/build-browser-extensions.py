"""Build and verify local store-upload ZIPs. No browser profile, signing or upload."""
import argparse
from base64 import b64decode
from hashlib import sha256
from io import BytesIO
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "crates/flowgo-app/src/desktop/tabs/extension"
OUTPUT = ROOT / "target/browser-extensions"
SCRIPTS = ("popup.html", "popup.js", "bridge.js")


def verify_embedded(desktop, sources):
    """Catch a stale desktop before packaging a different set of extension files."""
    binary = desktop.read_bytes()
    for name, source in sources.items():
        if not source or source not in binary:
            raise ValueError(f"Desktop does not embed the current {name}")
    return sha256(binary).hexdigest()


def checked_manifest(firefox, sources):
    name = "firefox.json" if firefox else "chromium.json"
    manifest = json.loads(sources[name].decode("utf-8"))
    expected = {"manifest_version", "name", "description", "version", "permissions",
                "optional_permissions", "incognito", "action", "background"}
    expected |= {"browser_specific_settings"} if firefox else {"key", "minimum_chrome_version"}
    if set(manifest) != expected or manifest["manifest_version"] != 3:
        raise ValueError(f"Review manifest fields before packaging {name}")
    if (manifest["permissions"] != ["nativeMessaging", "storage", "alarms"] or manifest["optional_permissions"] != ["tabs"]
            or manifest["incognito"] != "not_allowed"):
        raise ValueError("Review permission changes before packaging")
    background = {"scripts": ["bridge.js"]} if firefox else {"service_worker": "bridge.js"}
    if (manifest["background"] != background or set(manifest["action"]) != {"default_title", "default_popup"}
            or manifest["action"]["default_popup"] != "popup.html"):
        raise ValueError("Unexpected extension entry point")
    # Compare against the host actually bundled with this checkout.
    host = (SOURCE.parent / "transport.rs").read_text(encoding="utf-8")
    if firefox:
        settings = manifest["browser_specific_settings"]
        if set(settings) != {"gecko"} or set(settings["gecko"]) != {"id", "strict_min_version"}:
            raise ValueError("Review Firefox-specific settings before packaging")
        addon = settings["gecko"]["id"]
        if f'const ADDON: &str = "{addon}";' not in host:
            raise ValueError("Firefox extension ID and host disagree")
    else:
        key = b64decode(manifest["key"], validate=True)
        extension_id = "".join("abcdefghijklmnop"[int(n, 16)] for n in sha256(key).hexdigest()[:32])
        if f'const DEVELOPMENT_ID: &str = "{extension_id}";' not in host:
            raise ValueError("Chromium development key and host disagree")
    return manifest


def icon(size):
    artwork = Image.new("RGBA", (512, 512))
    draw = ImageDraw.Draw(artwork)
    draw.rounded_rectangle((16, 16, 495, 495), radius=114, fill="#102B4A")
    draw.rounded_rectangle((95, 101, 310, 305), radius=42, fill="#47DDC4")
    draw.rounded_rectangle((150, 154, 425, 408), radius=50, fill="#102B4A")
    draw.rounded_rectangle((175, 179, 400, 383), radius=35, fill="#F4FAFF")
    draw.polygon([(221, 266), (298, 266), (298, 231), (355, 281),
                  (298, 331), (298, 296), (221, 296)], fill="#1466C2")
    output = BytesIO()
    artwork.resize((size, size), Image.Resampling.LANCZOS).save(output, format="PNG")
    return output.getvalue()


def verify_archive(data, files, run_tests):
    with ZipFile(BytesIO(data)) as archive:
        if (sorted(archive.namelist()) != sorted(files)
                or any(archive.read(name) != value for name, value in files.items())):
            raise ValueError("Archive verification failed")
        if run_tests:
            with TemporaryDirectory() as directory:
                for name in SCRIPTS:
                    (Path(directory) / name).write_bytes(archive.read(name))
                subprocess.run(["node", "--test", str(ROOT / "scripts/test-browser-extensions.mjs")],
                               env={**os.environ, "FLOWGO_TEST_EXTENSION_DIR": directory}, check=True)


def package(browser, manifest, sources, run_tests):
    firefox = browser == "firefox"
    if firefox:
        gecko = manifest["browser_specific_settings"]["gecko"]
        gecko["data_collection_permissions"] = {"required": ["browsingActivity", "websiteContent"]}
        gecko["strict_min_version"] = "140.0"
    else:
        # Store signers assign their own extension IDs. Never include a development identity.
        manifest.pop("key")
    icons = {str(n): f"icons/tab-{n}.png" for n in (16, 32, 48, 96, 128)}
    manifest["icons"] = icons
    manifest["action"]["default_icon"] = icons
    files = {path: icon(int(n)) for n, path in icons.items()}
    files["manifest.json"] = json.dumps(manifest, ensure_ascii=False, indent=2).encode()
    for name in SCRIPTS:
        files[name] = sources[name]
    version = manifest["version"]
    if not all(part.isdecimal() for part in version.split(".")):
        raise ValueError("Invalid extension version")
    dest = OUTPUT / f"flowgo-tabs-{browser}-{version}.zip"
    output = BytesIO()
    with ZipFile(output, "w") as archive:
        for name, data in sorted(files.items()):
            archive.writestr(ZipInfo(name), data, compress_type=ZIP_DEFLATED)
    data = output.getvalue()
    verify_archive(data, files, run_tests)
    dest.write_bytes(data)
    if dest.read_bytes() != data:
        raise ValueError("Archive changed on disk")
    return f"{sha256(data).hexdigest()}  {dest.name}"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, help="check the five bundled development files before packaging")
    parser.add_argument("--test", action="store_true", help="run synthetic browser tests against each verified ZIP")
    args = parser.parse_args()
    sources = {name: (SOURCE / name).read_bytes() for name in ("chromium.json", "firefox.json", *SCRIPTS)}
    if args.desktop:
        print("Desktop SHA-256", verify_embedded(args.desktop, sources))
    OUTPUT.mkdir(parents=True, exist_ok=True)
    for script in ("bridge.js", "popup.js"):
        subprocess.run(["node", "--check", "-"], input=sources[script], check=True)
    manifests = {name: checked_manifest(name == "firefox", sources) for name in ("chrome", "edge", "firefox")}
    if len({m["version"] for m in manifests.values()}) != 1:
        raise ValueError("Build the same extension version for all browsers")
    rows = [package(name, manifest, sources, args.test) for name, manifest in manifests.items()]
    (OUTPUT / "SHA256SUMS").write_text("\n".join(rows)+"\n", encoding="utf-8")
    print(*rows, sep="\n")
