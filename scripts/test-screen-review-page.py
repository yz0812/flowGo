"""Exercise the generated local gallery in a disposable, offline browser."""
import json
from pathlib import Path

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[1] / "target/screen-review"

# Use the page controls to navigate. No HTTP server, signed-in profile or network.
CHECK = """async () => {
  const check = (ok, message) => { if (!ok) throw new Error(message); };
  const select = (control, value) => {
    control.value = value;
    control.dispatchEvent(new Event("change"));
  };
  const figures = () => [...document.querySelectorAll("#grid figure")];
  const pictures = new Set();
  let scrolled = 0, targets = 0, paired = 0;
  el("bounds").click();
  for (const [group, states] of Object.entries(data)) {
    select(kind, group);
    for (const [name, variants] of Object.entries(states)) {
      select(state, name);
      check(!scale.disabled, name);
      for (const pct of ["100", "150", "200"]) {
        select(scale, pct);
        const tiles = figures();
        check(tiles.length === (group === "hc" ? 2 : 4), group + "/" + name);
        const buttons = [...tiles[0].querySelectorAll("button")];
        check(sync.parentElement.hidden === !buttons.length, name);
        for (const step of [0, ...buttons.slice(1).map(b => Number(b.dataset.step))]) {
          if (step) buttons.find(b => Number(b.dataset.step) === step).click();
          await Promise.all(tiles.map(async tile => {
            const img = tile.querySelector("img"), link = tile.querySelector("a");
            const variant = tile.querySelector("figcaption").textContent.split(" ")[0];
            const row = variants[variant];
            check(row && variant.endsWith("-" + pct), name + "/" + variant);
            const file = row.file;
            const expected = (step ? "scroll-" + step + "-" : "") + file;
            check(img.src.endsWith("/" + expected) && img.src === link.href, expected);
            await img.decode();
            check(img.naturalWidth === row.width && img.naturalHeight === row.height, expected);
            const visible = positions[file].filter(c => step ? c.scroll?.step === step :
              !c.scroll && c.rect[1] < row.logical[1] && c.rect[3] > 0);
            check(tile.querySelectorAll(".outline").length === visible.length, expected);
            check(tile.querySelectorAll(".active").length === visible.filter(c => c.focus).length, expected);
            if (buttons.length) {
              const active = tile.querySelectorAll('button[aria-pressed="true"]');
              check(active.length === 1 && Number(active[0].dataset.step) === step, expected);
            }
            if (step) {
              check(visible.length && visible.every(c => tile.querySelector(".hint").textContent.includes(c.label)), expected);
              targets += visible.length;
              scrolled++;
            } else {
              check(!pictures.has(file), file);
              pictures.add(file);
            }
          }));
        }
        if (!buttons.length) continue;
        buttons[0].click();
        for (const tile of tiles) {
          check(tile.querySelector('button[aria-pressed="true"]').dataset.step === "0", name);
          check(!tile.querySelector("img").src.includes("/scroll-"), name);
        }
        paired++;
      }
    }
  }
  // Every high-contrast group has one ordinary counterpart, including recovery.
  select(kind, "hc");
  select(scale, "150");
  for (const [name, [category, page]] of Object.entries(pairs)) {
    select(state, name);
    check(!el("contrast").hidden, name);
    el("contrast").click();
    check(kind.value === category && state.value === page && figures().length === 4, name);
    el("contrast").click();
    check(kind.value === "hc" && state.value === name && figures().length === 2 && scale.value === "150", name);
  }
  check(Object.keys(pairs).length === Object.keys(data.hc).length, "unpaired contrast scene");
  // Unlink the four previews. Toggling outlines and zoom must preserve each
  // preview's position, while changing scenes must reset the whole group.
  select(kind, "accent-en");
  select(state, "mcp-auth-780");
  check(!el("contrast").hidden, "English contrast switch missing");
  el("contrast").click();
  check(kind.value === "hc" && state.value === "en-mcp-auth-780", "English contrast destination");
  el("contrast").click();
  check(kind.value === "accent-en" && state.value === "mcp-auth-780", "English return");
  sync.click();
  figures()[0].querySelectorAll("button")[1].click();
  const steps = () => figures().map(tile => tile.querySelector('button[aria-pressed="true"]')?.dataset.step || "0");
  const separate = steps();
  check(separate[0] !== "0" && separate.slice(1).every(s => s === "0"), "independent positions");
  select(scale, "100");
  el("bounds").click();
  check(!document.querySelector("#grid .outline") && steps().join() === separate.join(), "preserve positions");
  sync.click();
  check(steps().every(s => s === separate[0]), "resync");
  el("next").click();
  check(steps().every(s => s === "0"), "scene reset");
  el("prev").click();
  check(state.value === "mcp-auth-780" && steps().every(s => s === "0"), "return to scene");
  return {first: pictures.size, scrolled, targets, paired};
}"""


def main():
    layout = json.loads((ROOT / "layout.json").read_text(encoding="utf8"))
    stats = layout["stats"]
    with sync_playwright() as p:
        options = {} if Path(p.chromium.executable_path).exists() else {"channel": "msedge"}
        browser = p.chromium.launch(headless=True, **options)
        try:
            page = browser.new_context(offline=True, viewport={"width": 1280, "height": 1024}).new_page()
            page.goto((ROOT / "index.html").as_uri())
            result = page.evaluate(CHECK)
        finally:
            browser.close()
    if (layout["problems"] or result["first"] != stats["frames"]
            or result["scrolled"] != stats["scroll_captures"]
            or result["targets"] != stats["scroll_controls"]):
        raise ValueError(f"Gallery and layout counts differ: {result}")
    print(json.dumps(result))


if __name__ == "__main__":
    main()
