"""官网资源：裁剪字体、生成拼音表、从 README 取性能数据、更新版本号。

依赖：pip install fonttools brotli pypinyin
用法：python scripts/website-assets.py
改了 website/ 的文字、样式、脚本或 README 的性能表之后重新运行一次。
"""

import gzip
import hashlib
import html
import io
import re
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from pypinyin import lazy_pinyin

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT / "website"
FONTS = SITE / "assets" / "fonts"
NOTO = ROOT / "crates/flowgo-ui/assets/fonts/NotoSansSC-flowgo.ttf.gz"
ASCII = "".join(map(chr, range(32, 127)))


def shrink(source, chars, target):
    font = TTFont(source, recalcTimestamp=False)
    options = subset.Options(flavor="woff2", layout_features=["kern", "liga", "tnum", "locl"])
    options.name_IDs = [0, 1, 2, 13, 14]
    tool = subset.Subsetter(options)
    tool.populate(text=chars)
    tool.subset(font)
    font.flavor = "woff2"
    font.save(target)
    print(f"{target.relative_to(ROOT)}  {target.stat().st_size / 1024:.0f} KB  {len(set(chars))} 字")


def benchmark(page):
    readme = (ROOT / "README.md").read_text(encoding="utf-8")
    start = readme.index("| 类型 | 查询 | Everything (ms)")
    body, count = [], 0
    for line in readme[start:].split("\n\n")[0].splitlines()[2:]:
        cells = [c.strip().replace("\\|", "|").strip("*") for c in re.split(r"(?<!\\)\|", line)[1:-1]]
        kind, query, everything, again, first, _, hits = cells
        if kind:
            body.append(f'<tr><th scope="rowgroup" colspan="5">{html.escape(kind)}</th></tr>')
        query = re.sub(r"`([^`]*)`", lambda m: f"<code>{m[1]}</code>", html.escape(query))
        body.append("<tr>" + "".join(f"<td>{c}</td>" for c in (query, everything, first, again, hits)) + "</tr>")
        count += 1
    assert count == 33, f"README 性能表应有 33 行，读到 {count} 行"
    rows = "<!-- bench:start -->\n<tbody>\n" + "\n".join(body) + "\n</tbody>\n<!-- bench:end -->"
    return re.sub(r"<!-- bench:start -->.*?<!-- bench:end -->", lambda _: rows, page, flags=re.S)


def main():
    FONTS.mkdir(parents=True, exist_ok=True)

    index = SITE / "index.html"
    page = benchmark(index.read_text(encoding="utf-8"))
    scripts = {n: (SITE / n).read_text(encoding="utf-8") for n in ("app.js", "files.js")}

    table = {}
    for char in sorted(set(re.findall(r"[\u4e00-\u9fff]", scripts["files.js"]))):
        table.setdefault(lazy_pinyin(char)[0], []).append(char)
    pinyin = "".join(key + "".join(chars) for key, chars in sorted(table.items()))
    (SITE / "pinyin.js").write_text(
        f'/* 由 scripts/website-assets.py 生成 */\nwindow.FLOWGO_PINYIN = "{pinyin}";\n', encoding="utf-8", newline="\n"
    )

    shrink(io.BytesIO(gzip.decompress(NOTO.read_bytes())), ASCII + page + "".join(scripts.values()), FONTS / "noto-sc.woff2")

    def stamp(text):
        def version(match):
            data = (SITE / match[1]).read_bytes()
            return f"{match[1]}?v={hashlib.sha256(data).hexdigest()[:8]}"

        return re.sub(r"(assets/[\w/-]+\.(?:woff2|webp|png|jpg)|\w+\.(?:css|js))\?v=\w+", version, text)

    css = SITE / "styles.css"
    css.write_text(stamp(css.read_text(encoding="utf-8")), encoding="utf-8", newline="\n")
    index.write_text(stamp(page), encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
