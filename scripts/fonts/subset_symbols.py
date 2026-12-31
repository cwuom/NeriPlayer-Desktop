"""从完整的 Material Symbols Rounded 里取出界面用到的图标。

完整字体有三千多个图标，解压后约 15 MB，每个网页进程各留一份。代码里出现过的、和图标同名的单词都算用到，
宁可多留几个。字形不变，只去掉没用过的粗细（wght）和强调（GRAD）变化。

用法: python3 scripts/fonts/subset_symbols.py <完整字体.woff2> public/fonts/MaterialSymbolsRounded.woff2
会同时更新 scripts/fonts/symbols/ 下的两份名单，vitest 靠它们发现漏掉的图标。需要 fonttools 和 brotli
"""

import re
import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

ROOT = Path(__file__).resolve().parents[2]
LISTS = Path(__file__).parent / "symbols"


def ligatures(font: TTFont) -> dict[str, str]:
    """图标名 → 字形名"""
    characters = {glyph: chr(point) for point, glyph in font.getBestCmap().items() if point < 0x7F}
    found = {}
    for lookup in font["GSUB"].table.LookupList.Lookup:
        for table in lookup.SubTable:
            table = getattr(table, "ExtSubTable", table)
            for first, entries in getattr(table, "ligatures", {}).items():
                for entry in entries:
                    letters = [first, *entry.Component]
                    if all(letter in characters for letter in letters):
                        found["".join(characters[letter] for letter in letters)] = entry.LigGlyph
    return found


def words_in_source() -> set[str]:
    words: set[str] = set()
    for path in (ROOT / "src").rglob("*"):
        if path.suffix in {".ts", ".vue"} and "__tests__" not in path.parts:
            words |= set(re.findall(r"[a-z0-9_]+", path.read_text()))
    return words


def main() -> None:
    source, target = Path(sys.argv[1]), Path(sys.argv[2])
    font = TTFont(source)
    icons = ligatures(font)
    used = sorted(words_in_source() & icons.keys())
    options = subset.Options()
    options.flavor = "woff2"
    options.layout_features = ["*"]
    # 按字母推算的话，每个图标都能拼出来，等于一个都不去掉
    options.layout_closure = False
    options.glyph_names = False
    options.name_IDs = ["*"]
    options.recalc_timestamp = False
    order = set(font.getGlyphOrder())
    glyphs = [name for icon in used for name in (icons[icon], f"{icons[icon]}.fill") if name in order]
    tool = subset.Subsetter(options)
    tool.populate(glyphs=glyphs, unicodes=[ord(letter) for letter in "abcdefghijklmnopqrstuvwxyz0123456789_ "])
    tool.subset(font)
    font = instancer.instantiateVariableFont(font, {"wght": 400, "GRAD": 0})
    subset.save_font(font, str(target), options)
    LISTS.mkdir(exist_ok=True)
    (LISTS / "all.txt").write_text("\n".join(sorted(icons)) + "\n")
    (LISTS / "used.txt").write_text("\n".join(used) + "\n")
    print(f"{len(used)} of {len(icons)} icons, {target.stat().st_size / 1e3:.0f} KB")


if __name__ == "__main__":
    main()
