"""Pair the CPUI render fixtures, validate pixel dimensions and create local review sheets."""
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
from io import BytesIO
from itertools import combinations, product
from hashlib import sha256
import json
import math
import re
from PIL import Image, ImageChops, ImageOps

ROOT = Path(__file__).resolve().parents[1] / "target"
INPUT = ROOT / "screens"
OUT = ROOT / "screen-review"
SCALES = (100, 150, 200)
THEMES = tuple(product(("light", "dark"), ("green", "indigo")))
NORMAL = {f"{mode}-{color}-{scale}" for (mode, color), scale in product(THEMES, SCALES)}
HIGH = {f"hc-{mode}-{scale}" for mode, scale in product(("light", "dark"), SCALES)}
PATTERN = re.compile(r"(accent-en|accent|overlay)-(.+?)-((?:hc-(?:light|dark)|(?:light|dark)-(?:green|indigo))-(100|150|200))$")
APPEARANCE = {("accent", "settings"), ("accent", "narrow"), ("accent-en", "page1"), ("accent-en", "narrow1")}
SWATCHES = {"light-green": (0, 101, 44), "dark-green": (121, 219, 141),
            "light-indigo": (56, 87, 200), "dark-indigo": (159, 181, 255)}


# An unrelated new scene must never compensate for a missing fixture.
UPDATES = {"update-" + x for x in "integrity missing pending portable ready untrusted version".split()}
RESTORES = "basic manual newer normal normal-review points repaired review unavailable".split()
OVERLAYS = set("""
batch-confirm directory-error directory-list directory-query empty-long-query
favorite-edit inline-preview window-confirm window-picker guide-key-conflict guide-perm-denied
""".split()) | UPDATES | {"restore-" + x for x in RESTORES}
DETAILS = set("""
bookmarks clipboard clipboard-clear environment evidence favorites launch logs mcp-auth
mcp-diagnostics overview policy portable recovery report rules rules-populated single sources-status update usage versions
""".split())
PAGES = set("""
apps files general guide guide2 guide3 guide4 guide5 home index layout mcp menu modules
narrow privacy results search settings sources version
""".split()) | {"detail-" + x for x in DETAILS}
EN_DETAILS = (DETAILS - {"rules-populated", "portable", "recovery", "single", "update"}) | UPDATES | {
    "recovery-" + x for x in RESTORES
} | set("""
aliases arguments dynamic favorite-edit folder-invalid folder-rule quick repair review
single-checked single-duplicate single-empty
""".split())
EN_PAGES = set("""
clipboard disabled files home menu narrow0 narrow1 suggestions tools-color tools-error guide-key-conflict guide-perm-denied
""".split()) | {f"guide{i}" for i in range(5)} | {f"page{i}" for i in range(11)} | {
    f"{name}-{width}" for name, width in product(EN_DETAILS, (780, 1000))
}
SCENES = {
    ("accent", False): PAGES,
    # The five existing high-contrast captures below use the overlay filename.
    ("accent", True): PAGES - {"files", "home", "menu", "detail-recovery", "results"},
    ("accent-en", False): EN_PAGES,
    ("accent-en", True): EN_PAGES,
    ("overlay", False): OVERLAYS,
    ("overlay", True): OVERLAYS | {"files", "home", "menu", "recovery", "results"},
}


def validate(groups):
    required = {(prefix, state, hc) for (prefix, hc), names in SCENES.items() for state in names}
    if required != groups.keys():
        raise ValueError(f"Missing {sorted(required - groups.keys())}, extra {sorted(groups.keys() - required)}")
    seen = {}
    for (prefix, state, hc), group in groups.items():
        expected = HIGH if hc else NORMAL
        if expected != group.keys():
            raise ValueError((prefix, state, expected ^ group.keys()))
        for axis in range(2):
            values = [s["logical"][axis] for s in group.values()]
            if max(values) - min(values) > 1:
                raise ValueError((state, "size mismatch", values))
        for variant, image in group.items():
            if "light" in variant and group[variant.replace("light", "dark")]["pixels"] == image["pixels"]:
                raise ValueError((state, variant, "identical light and dark"))
            if "green" in variant and group[variant.replace("green", "indigo")]["pixels"] == image["pixels"]:
                raise ValueError((state, variant, "identical accent previews"))
            key = (prefix, variant, image["width"], image["height"], image["pixels"])
            if key in seen:
                raise ValueError(f"Duplicate frames {seen[key]} and {image['file']}")
            seen[key] = image["file"]


def check_accent(frame, controls):
    match = PATTERN.fullmatch(frame)
    if not match or match.groups()[:2] not in APPEARANCE:
        return
    green = "-green-" in match[3] or match[3].startswith("hc-")
    if match[1] == "accent-en":
        choices, suffix = ("Default green", "Indigo"), ", selected"
    else:
        choices, suffix = ("默认绿", "靛蓝"), "，已选中"
    labels = [c["label"] for c in controls]
    for name, selected in zip(choices, (green, not green)):
        if labels.count(name + suffix) != int(selected) or labels.count(name) != int(not selected):
            raise ValueError(f"Wrong accent selection in {frame}")


def check_contrast_swatches(path, controls, variant, scale):
    # In contrast mode the saved accent remains selected, but all five dots
    # use the system foreground. Sample above the centre to avoid the tick.
    foreground = (0, 0, 0) if variant.startswith("hc-light-") else (255, 255, 255)
    with Image.open(path) as im:
        names = (("Default green, selected", "Indigo", "Violet", "Amber", "Windows accent")
                 if path.name.startswith("accent-en-") else
                 ("默认绿，已选中", "靛蓝", "紫罗兰", "琥珀", "Windows 强调色"))
        for name in names:
            bounds = [c["rect"] for c in controls if c["role"] == "Button" and c["label"] == name]
            if len(bounds) != 1:
                raise ValueError(f"Missing or duplicate {name} in {path.name}")
            left, top, right, _ = bounds[0]
            x, y = int((left + right) / 2 * scale), int((top - 19) * scale)
            if im.crop((x-1, y-1, x+2, y+2)).convert("RGB").getcolors() != [(9, foreground)]:
                raise ValueError(f"Incorrect system foreground for {name} in {path.name}")


def check_swatch(path, controls):
    match = PATTERN.fullmatch(path.stem)
    if not match or match.groups()[:2] not in APPEARANCE:
        return
    if match[3].startswith("hc-"):
        return check_contrast_swatches(path, controls, match[3], int(match[4]) / 100)
    name = "Custom accent" if match[1] == "accent-en" else "自定义主题色"
    inputs = [c["rect"] for c in controls if c["role"] == "TextInput" and c["label"] == name]
    if len(inputs) != 1:
        raise ValueError(f"Missing or duplicated accent field in {path.name}")
    # The actual-color preview is a 14px swatch 10 logical pixels after the HEX input.
    _, y, right, bottom = inputs[0]
    scale = int(match[4]) / 100
    x, y = int((right + 17) * scale), int((y + bottom) / 2 * scale)
    expected = SWATCHES[match[3].rsplit("-", 1)[0]]
    with Image.open(path) as im:
        sample = im.crop((x - 1, y - 1, x + 2, y + 2)).convert("RGB")
        if sample.getcolors() != [(9, expected)]:
            raise ValueError(f"Incorrect rendered accent in {path.name}, expected {expected}")


def control_key(control):
    label = control["label"]
    # Selection is announced in the accessible name when the accent changes.
    if label in ("默认绿，已选中", "靛蓝，已选中"):
        label = label.removesuffix("，已选中")
    if label in ("Default green, selected", "Indigo, selected"):
        label = label.removesuffix(", selected")
    return control["role"], label


def valid_rect(rect):
    return (isinstance(rect, list) and len(rect) == 4
            and all(type(n) in (int, float) and math.isfinite(n) for n in rect))


def check_guide(layout):
    # Guide fixtures have no scrolling or text inside the reported control bounds.
    frame = layout["frame"]
    width, height = layout["size"]
    texts = layout.get("guide_text")
    if not isinstance(texts, list) or not texts:
        raise ValueError(f"Missing guide text in {frame}")
    for item in texts:
        if (not isinstance(item, dict) or not isinstance(item.get("text"), str)
                or not item["text"].strip() or not valid_rect(item.get("rect"))):
            raise ValueError(f"Invalid guide text in {frame}")
    boxes = [item["rect"] for item in layout["controls"] + texts]
    for x, y, right, bottom in boxes:
        if not (0 <= x < right <= width and 0 <= y < bottom <= height):
            raise ValueError(f"Clipped guide content in {frame}")
    for a, b in combinations(boxes, 2):
        if max(a[0], b[0]) < min(a[2], b[2]) and max(a[1], b[1]) < min(a[3], b[3]):
            raise ValueError(f"Overlapping guide content in {frame}: {a} and {b}")
    for case, prefixes in [("perm-denied", ("无法读取目录", "Access denied")),
                           ("key-conflict", ("唤醒键已被占用", "Hotkey already in use"))]:
        if case in frame:
            en = frame.startswith("accent-en-")
            required = {"Skip", "Next"} if en else {"跳过", "下一步"}
            buttons = {c["label"] for c in layout["controls"] if c["role"] == "Button"}
            if not required <= buttons or not any(t["text"].startswith(prefixes[int(en)]) for t in texts):
                raise ValueError(f"Missing feedback or navigation in {frame}")


def scroll_step(control, size):
    width, height = size
    x, y, right, bottom = control["rect"]
    scroll = control.get("scroll")
    if scroll is None and y >= 0 and bottom <= height:
        return None
    if not (isinstance(scroll, dict) and type(scroll.get("step")) is int
            and 1 <= scroll["step"] <= 24 and valid_rect(scroll.get("rect"))
            and isinstance(scroll.get("viewport"), list) and len(scroll["viewport"]) == 2
            and all(type(n) in (int, float) and math.isfinite(n) for n in scroll["viewport"])):
        raise ValueError(f"Missing or invalid scroll evidence for {control['label']}")
    top, limit = scroll["viewport"]
    left, up, end, down = scroll["rect"]
    if (control["focus"] or not (0 <= top <= up < down <= limit <= height and 0 <= left < end <= width)
            or not (bottom > limit or y < top)
            or max(abs(x-left), abs(right-end), abs((bottom-y)-(down-up))) > 2):
        raise ValueError(f"Control not fully revealed by scrolling: {control['label']}")
    return scroll["step"]


def scroll_delta(initial, current):
    first, second = initial.get("scroll"), current.get("scroll")
    if first is None and second is None:
        return None
    if (not first or not second or first["step"] != second["step"]
            or first["viewport"] != second["viewport"]):
        raise ValueError("Different controls revealed by the same scroll sequence")
    return max(abs(a-b) for a, b in zip(first["rect"], second["rect"]))


def read_layout(path, image):
    data = path.with_suffix(".layout.json").read_bytes()
    layout = json.loads(data)
    if layout["frame"] != path.stem or layout["size"] != image["logical"]:
        raise ValueError(f"Layout does not match {path.name}")
    controls = layout["controls"]
    if not isinstance(controls, list) or not controls:
        raise ValueError(f"No controls in {path.name}")
    steps = set()
    for control in controls:
        if (not isinstance(control, dict)
                or any(not isinstance(control.get(k), str) or not control[k].strip()
                       for k in ("label", "role"))
                or not isinstance(control.get("focus"), bool)):
            raise ValueError(f"Invalid accessible control in {path.name}")
        if not valid_rect(control.get("rect")):
            raise ValueError(f"Invalid control bounds in {path.name}")
        step = scroll_step(control, image["logical"])
        if step is not None:
            steps.add(step)
    hashes = {}
    pixels = set()
    for step in sorted(steps):
        capture = path.with_name(f"scroll-{step}-{path.name}")
        with Image.open(capture) as im:
            rgb = im.convert("RGB")
            if match := PATTERN.fullmatch(path.stem):
                check_contrast_palette(rgb, match[3], capture.name)
            digest = sha256(rgb.tobytes()).hexdigest()
            if (im.size != (image["width"], image["height"]) or digest == image["pixels"]
                    or digest in pixels or not any(a != b for a, b in rgb.getextrema())):
                raise ValueError(f"Invalid or repeated scroll capture: {capture.name}")
            pixels.add(digest)
        hashes[str(step)] = sha256(capture.read_bytes()).hexdigest()
    if hashes:
        image["scroll_sha256"] = hashes
    if sum(c["focus"] for c in controls) > 1:
        raise ValueError(f"Multiple focused controls in {path.name}")
    check_accent(path.stem, controls)
    check_swatch(path, controls)
    if path.stem.startswith(("accent-guide", "accent-en-guide", "overlay-guide")):
        check_guide(layout)
    image["layout_sha256"] = sha256(data).hexdigest()
    return controls


def verify_record(path, image):
    for file, key in [(path, "sha256"), (path.with_suffix(".layout.json"), "layout_sha256")]:
        if sha256(file.read_bytes()).hexdigest() != image.get(key):
            raise ValueError(f"Stale review data for {file.name}. Run scripts/review-screens.py again")
    for step, digest in image.get("scroll_sha256", {}).items():
        capture = path.with_name(f"scroll-{step}-{path.name}")
        if sha256(capture.read_bytes()).hexdigest() != digest:
            raise ValueError(f"Stale scroll capture: {capture.name}")


def scene_name(prefix, state, hc):
    # The review gallery combines high-contrast captures in one selector.
    return "en-" + state if hc and prefix == "accent-en" else state


def contrast_pairs(groups):
    pairs = {}
    for source, state, hc in groups:
        if not hc:
            continue
        page = "detail-recovery" if state == "recovery" else state
        prefix = "overlay" if page in OVERLAYS else "accent"
        if source == "accent-en":
            prefix, page = source, state
        key = scene_name(source, state, hc)
        if key in pairs or (prefix, page, False) not in groups:
            raise ValueError(f"Ambiguous or missing contrast pair for {state}")
        pairs[key] = (prefix, page)
    return pairs


def compare_contrast(groups, rows, stats, problems):
    pairs = contrast_pairs(groups)
    shifts = []
    stats.update(contrast_pairs=0, contrast_controls=0, contrast_shifts=0)
    for (source, state, hc), group in groups.items():
        if not hc:
            continue
        standard = groups[(*pairs[scene_name(source, state, hc)], False)]
        for variant, image in group.items():
            _, mode, scale = variant.split("-")
            ref = standard[f"{mode}-green-{scale}"]
            stats["contrast_pairs"] += 1
            base, current = rows[ref["file"]], rows[image["file"]]
            if (ref["logical"] != image["logical"]
                    or [(control_key(c), c["focus"]) for c in base] !=
                       [(control_key(c), c["focus"]) for c in current]):
                problems.append([image["file"], "high-contrast size, order, name or focus changed", ref["file"]])
                continue
            previous = len(shifts)
            for a, b in zip(base, current):
                stats["contrast_controls"] += 1
                delta = [y-x for x, y in zip(a["rect"], b["rect"])]
                if max(map(abs, delta)) > 2:
                    shifts.append(dict(file=image["file"], reference=ref["file"], label=b["label"], delta=delta))
            if len(shifts) > previous:
                problems.append([image["file"], "high-contrast geometry changed by >2 px", ref["file"]])
    stats["contrast_shifts"] = len(shifts)
    return shifts


def layouts(groups):
    rows = {}
    stats = {"frames": 0, "controls": 0, "comparisons": 0, "outside_vertical": 0,
             "focused": 0, "max_edge_delta": 0, "scroll_controls": 0, "scroll_captures": 0,
             "scroll_comparisons": 0, "max_scroll_delta": 0}
    problems = []
    for group in groups.values():
        baseline = None
        for image in group.values():
            path = INPUT / image["file"]
            controls = read_layout(path, image)
            width, height = image["logical"]
            stats["frames"] += 1
            stats["controls"] += len(controls)
            stats["scroll_captures"] += len(image.get("scroll_sha256", {}))
            rows[path.name] = controls
            for c in controls:
                x, y, right, bottom = c["rect"]
                if right <= x or bottom <= y or x < -2 or right > width + 2:
                    problems.append([path.name, "horizontal or empty bounds", c])
                # Scrollable settings pages expose rows below the initial viewport.
                if "scroll" in c:
                    stats["scroll_controls"] += 1
                if y < 0 or bottom > height:
                    stats["outside_vertical"] += 1
                    if c["focus"]:
                        problems.append([path.name, "focused outside viewport", c])
                if c["focus"]:
                    stats["focused"] += 1
            if baseline is None:
                baseline = controls
                continue
            if list(map(control_key, baseline)) != list(map(control_key, controls)):
                problems.append([path.name, "control order or accessible name changed"])
                continue
            for initial, current in zip(baseline, controls):
                stats["comparisons"] += 1
                delta = max(abs(a-b) for a, b in zip(initial["rect"], current["rect"]))
                stats["max_edge_delta"] = max(stats["max_edge_delta"], delta)
                if delta > 2 or initial["focus"] != current["focus"]:
                    problems.append([path.name, "edge or focus mismatch", initial, current])
                try:
                    moved = scroll_delta(initial, current)
                except ValueError as exc:
                    problems.append([path.name, str(exc), initial, current])
                    continue
                if moved is not None:
                    stats["scroll_comparisons"] += 1
                    stats["max_scroll_delta"] = max(stats["max_scroll_delta"], moved)
                    if moved > 2:
                        problems.append([path.name, "scroll bounds mismatch", initial, current])
    shifts = compare_contrast(groups, rows, stats, problems)
    report = dict(stats=stats, problems=problems, controls=rows, contrast_shifts=shifts)
    (OUT / "layout.json").write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf8")
    print(f"Layout: {stats}, problems={len(problems)}")
    if problems:
        raise ValueError(f"See {OUT / 'layout.json'} for {len(problems)} layout discrepancies")
    return rows


def check_contrast_palette(rgb, variant, name):
    if not variant.startswith("hc-"):
        return
    # Both fixtures use black and white, with opposite background/ink.
    background, ink = [(255, 255, 255), (0, 0, 0)]
    if variant.startswith("hc-dark-"):
        background, ink = ink, background
    # The extrema of the three channels coincide only at pure black/white.
    channels = rgb.split()
    low = ImageChops.lighter(ImageChops.lighter(*channels[:2]), channels[2])
    high = ImageChops.darker(ImageChops.darker(*channels[:2]), channels[2])
    colors = {(0, 0, 0): low.histogram()[0], (255, 255, 255): high.histogram()[255]}
    if not colors[background] > colors[ink] > 0:
        raise ValueError(f"Missing or inverted high-contrast palette in {name}")


def inspect_image(path):
    match = PATTERN.fullmatch(path.stem)
    if not match or match[2] == "directory-blank":  # replaced by directory-query
        return None
    prefix, state, variant, scale = match.groups()
    data = path.read_bytes()
    with Image.open(BytesIO(data)) as im:
        rgb = im.convert("RGB")
        if not any(a != b for a, b in rgb.getextrema()):
            raise ValueError(f"Blank frame {path}")
        check_contrast_palette(rgb, variant, path.name)
        record = dict(file=path.name, width=im.width, height=im.height,
                      logical=[round(n * 100 / int(scale), 1) for n in im.size],
                      pixels=sha256(rgb.tobytes()).hexdigest(), sha256=sha256(data).hexdigest())
    return (prefix, state, variant.startswith("hc-")), variant, record


def inspect():
    groups = {}
    with ThreadPoolExecutor(max_workers=4) as pool:
        for result in pool.map(inspect_image, sorted(INPUT.glob("*.png"))):
            if result is not None:
                key, variant, record = result
                groups.setdefault(key, {})[variant] = record
    validate(groups)
    return groups


def sheet(entries, name):
    for i in range(0, len(entries), 5):
        rows = entries[i:i + 5]
        canvas = Image.new("RGB", (4 * 360, 238 * len(rows)), "#89939e")
        from PIL import ImageDraw
        draw = ImageDraw.Draw(canvas)
        for y, (state, group, variants) in enumerate(rows):
            for x, variant in enumerate(variants):
                left, top = x * 360, y * 238
                draw.text((left + 6, top + 3), f"{state} / {variant}", fill="black")
                with Image.open(INPUT / group[variant]["file"]) as image:
                    thumb = ImageOps.contain(image.convert("RGB"), (352, 210))
                    canvas.paste(thumb, (left + 4, top + 21))
        canvas.save(OUT / f"{name}-{i//5+1:02}.png")


if __name__ == "__main__":
    OUT.mkdir(exist_ok=True)
    groups = inspect()
    controls = layouts(groups)
    for category in ["accent", "overlay", "hc", "accent-en"]:
        rows = []
        for (prefix, state, hc), group in groups.items():
            if ("hc" if hc else prefix) != category:
                continue
            variants = (["hc-light-100", "hc-dark-100"] if hc else
                        [f"{m}-{c}-100" for c in ("green", "indigo") for m in ("light", "dark")])
            rows.append((scene_name(prefix, state, hc), group, variants))
        sheet(rows, category)
    records = [r for g in groups.values() for r in g.values()]
    pages = {}
    for (prefix, state, hc), group in groups.items():
        pages.setdefault("hc" if hc else prefix, {})[scene_name(prefix, state, hc)] = group
    template = Path(__file__).with_name("screen-review.html").read_text(encoding="utf8")
    payload = json.dumps(pages, sort_keys=True).replace("<", r"\u003c")
    template = template.replace("/*GROUPS*/{}", payload)
    template = template.replace("/*PAIRS*/{}", json.dumps(contrast_pairs(groups), sort_keys=True))
    positions = json.dumps(controls, separators=(",", ":")).replace("<", r"\u003c")
    (OUT / "index.html").write_text(template.replace("/*CONTROLS*/{}", positions), encoding="utf8")
    (OUT / "matrix.json").write_text(json.dumps(records, indent=2), encoding="utf8")
    print(f"{len(records)} frames / {len(groups)} groups / {OUT}")
