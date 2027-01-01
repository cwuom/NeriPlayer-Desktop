"""把整包的 MiSans 切成小片，页面只加载用得到的字。

整包每个字重约 5 MB，解压后 6.6 MB，每个网页进程各留一份。字分三层：西文、常用字、其余常用字和生僻字，
每层按编码顺序切开，一片只管一段连续的编码。WebKit 会给每种字号和字重的组合各存一份
“哪段编码用哪片”的表，按使用频率零散地分片时有上万段，一份就要 230 KB。
声明的范围因此比片里的字要宽：后写的规则先查，片里没有的字由浏览器接着查前面的规则。
只取子集，字形、字距和度量都不变。

用法: python3 scripts/fonts/slice_misans.py <原始字体目录> public/fonts
原始字体目录里放 MiSans-Regular.woff2 等四个整包和 misans-normal 文件夹，都在仓库历史的 2eaecab6 里
需要 fonttools 和 brotli
"""

import re
import shutil
import sys
import tempfile
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont

# 一行里挨着的西文之间有字距调整，拆到不同片里就会失效
LATIN = [(0x20, 0x24F), (0x2B0, 0x36F), (0x1E00, 0x1EFF), (0x2000, 0x206F), (0x20A0, 0x20CF), (0xFB00, 0xFB06)]
# 页面字重 → 字体文件。往细挪一级的原因见 index.html
WEIGHTS = {"Normal": "400", "Regular": "500", "Medium": "600", "Semibold": "700", "Bold": "800 900"}
# Normal 现成的切片按使用频率排列，前这么多片算常用字，约 3000 个，一般的页面几乎都用得到
FREQUENT_SLICES = 15
FREQUENT_SIZE, COMMON_SIZE, RARE_SIZE = 600, 300, 600
# 两个字之间连续这么多个编码都没有字时不声明，免得为了谚文、表情去加载用不上的片
MAX_GAP = 16

# 来源字体、片里的字、要从来源里取的字；最后一项为空时整个文件照搬
Piece = tuple[Path, list[int], list[int] | None]
# 文件名和声明的范围
Rule = tuple[str, str]


def format_ranges(groups: list[list[int]]) -> str:
    return ",".join(f"U+{a:X}" if a == b else f"U+{a:X}-{b:X}" for a, b in groups)


def declared(points: list[int], others: set[int], covered: set[int]) -> list[list[int]]:
    """把相邻的字连成一段。中间有同样先查的别的片的字、或一大截没有字的编码时才断开"""
    groups: list[list[int]] = []
    for point in points:
        blank = longest = 0
        for between in range(groups[-1][1] + 1 if groups else point, point):
            blank = 0 if between in covered else blank + 1
            longest = MAX_GAP if between in others else max(longest, blank)
            if longest >= MAX_GAP:
                break
        if groups and longest < MAX_GAP:
            groups[-1][1] = point
        else:
            groups.append([point, point])
    return groups


def face(file: str, weight: str, ranges: str) -> str:
    return (
        f"@font-face{{font-family:MiSans;font-style:normal;font-weight:{weight};font-display:swap;"
        f"src:url('{file}') format('woff2');unicode-range:{ranges}}}"
    )


def join_slices(files: list[Path], target: Path) -> None:
    """Normal 没有整包，把现成的切片按原来的字形编号拼回一份。只用于没有字距、替换规则的片"""
    font = subset.load_font(files[0], subset.Options())
    cff = font["CFF "].cff
    cff.desubroutinize()
    top = cff.topDictIndex[0]
    order, charset = list(font.getGlyphOrder()), top.CharStrings
    cmap = dict(font.getBestCmap())
    known = {repr(sorted(item.Private.rawDict.items())): index for index, item in enumerate(top.FDArray)}
    for file in files[1:]:
        part = subset.load_font(file, subset.Options())
        part["CFF "].cff.desubroutinize()
        source = part["CFF "].cff.topDictIndex[0]
        cmap |= part.getBestCmap()
        for glyph in part.getGlyphOrder():
            if glyph in charset.charStrings:
                continue
            shape, select = source.CharStrings.getItemAndSelector(glyph)
            key = repr(sorted(source.FDArray[select].Private.rawDict.items()))
            if key not in known:
                known[key] = len(top.FDArray)
                top.FDArray.append(source.FDArray[select])
            shape.decompile()
            shape.private = top.FDArray[known[key]].Private
            shape.globalSubrs = cff.GlobalSubrs
            charset.charStrings[glyph] = len(charset.charStringsIndex)
            charset.charStringsIndex.append(shape)
            top.FDSelect.append(known[key])
            order.append(glyph)
            for table in ("hmtx", "vmtx"):
                font[table].metrics[glyph] = part[table].metrics[glyph]
            if glyph in part["VORG"].VOriginRecords:
                font["VORG"].VOriginRecords[glyph] = part["VORG"].VOriginRecords[glyph]
    font.setGlyphOrder(order)
    top.charset = order
    font["maxp"].numGlyphs = len(order)
    for table in ("GSUB", "GPOS"):
        del font[table]
    for table in font["cmap"].tables:
        table.cmap = {point: name for point, name in cmap.items() if table.format == 12 or point < 0x10000}
    font.flavor = None
    font.save(target)


def write_slice(job: tuple[Path, Path, list[int] | None]) -> int:
    source, target, points = job
    if points is None:
        shutil.copyfile(source, target)
        return target.stat().st_size
    options = subset.Options()
    options.flavor = "woff2"
    options.layout_features = ["*"]
    options.name_IDs = ["*"]
    options.notdef_outline = True
    options.recalc_timestamp = False
    font = subset.load_font(source, options)
    tool = subset.Subsetter(options)
    tool.populate(unicodes=points)
    tool.subset(font)
    subset.save_font(font, target, options)
    return target.stat().st_size


class Normal:
    """400 用的字体只有常用字，而且没有整包，只有切好的片"""

    def __init__(self, folder: Path, joined: Path) -> None:
        css = (folder / "MiSans-Normal.css").read_text()
        files = [folder / name for name in re.findall(r"url\('([^']+)'\)", css)]
        points = [set(TTFont(file).getBestCmap()) for file in files]
        self.common = set().union(*points)
        self.frequent = set().union(*points[:FREQUENT_SLICES])
        # 带字距、替换规则的片原样保留，其余的拼起来重新切
        kept = [index for index, file in enumerate(files) if TTFont(file)["GPOS"].table.FeatureList.FeatureRecord]
        self.ready = [(files[index], sorted(points[index]), None) for index in kept]
        self.joined = joined
        join_slices([file for index, file in enumerate(files) if index not in kept], joined)


def tiers_of(font: Path, normal: Normal) -> list[list[Piece]]:
    """一个字重要切出的片，越靠前的层越先查"""
    ready = normal.ready if font == normal.joined else []
    left = set(TTFont(font).getBestCmap()) - points_of(ready)
    latin = left & {point for a, b in LATIN for point in range(a, b + 1)}
    left -= latin

    def cut(points: set[int], size: int) -> list[Piece]:
        ordered = sorted(points)
        parts = [ordered[i : i + size] for i in range(0, len(ordered), size)]
        return [(font, part, part) for part in parts]

    return [
        [*ready, *cut(latin, max(len(latin), 1))],
        cut(left & normal.frequent, FREQUENT_SIZE),
        cut((left & normal.common) - normal.frequent, COMMON_SIZE),
        cut(left - normal.common, RARE_SIZE),
    ]


def points_of(pieces: list[Piece]) -> set[int]:
    return {point for _, points, _ in pieces for point in points}


def describe(tiers: list[list[Piece]], folder: str, lacking: set[int]) -> tuple[list[Rule], list[Rule]]:
    """每片的文件名和声明的范围，以及只管 `lacking` 里那些字的一份"""
    covered = points_of([piece for tier in tiers for piece in tier])
    first = points_of(tiers[0])
    rules: list[Rule] = []
    partial: list[Rule] = []
    for tier in tiers:
        everyone = points_of(tier)
        for _, points, _ in tier:
            file = f"{folder}/{len(rules)}.woff2"
            rules.append((file, format_ranges(declared(points, (everyone | first) - set(points), covered))))
            wanted = [point for point in points if point in lacking]
            if wanted:
                partial.append((file, format_ranges(declared(wanted, everyone - set(wanted), covered))))
    return rules, partial


def main() -> None:
    source, output = Path(sys.argv[1]), Path(sys.argv[2])
    css: dict[str, list[str]] = {}
    jobs: list[tuple[Path, Path, list[int] | None]] = []
    with tempfile.TemporaryDirectory() as folder:
        normal = Normal(source / "misans-normal", Path(folder) / "MiSans-Normal.otf")
        fonts = {name: source / f"MiSans-{name}.woff2" for name in WEIGHTS} | {"Normal": normal.joined}
        # 400 缺的字由 Regular 补上
        lacking = set(TTFont(fonts["Regular"]).getBestCmap()) - normal.common
        for name, weight in WEIGHTS.items():
            tiers = tiers_of(fonts[name], normal)
            rules, partial = describe(tiers, f"misans/{name.lower()}", lacking)
            (output / "misans" / name.lower()).mkdir(parents=True, exist_ok=True)
            pieces = [piece for tier in tiers for piece in tier]
            jobs += [(font, output / file, wanted) for (font, _, wanted), (file, _) in zip(pieces, rules, strict=True)]
            css.setdefault(name, []).extend(face(file, weight, ranges) for file, ranges in rules)
            if name == "Regular":
                css["Normal"] += [face(file, WEIGHTS["Normal"], ranges) for file, ranges in partial]
        with ProcessPoolExecutor(max_workers=4) as pool:
            total = sum(pool.map(write_slice, jobs, chunksize=4))
    # 后写的规则先查
    lines = [rule for rules in css.values() for rule in reversed(rules)]
    (output / "misans.css").write_text("\n".join(lines) + "\n")
    print(f"{len(jobs)} slices, {total / 1e6:.1f} MB")


if __name__ == "__main__":
    main()
