"""把整包的 MiSans 切成小片，页面只加载用得到的字。

整包每个字重约 5 MB，解压后 6.6 MB，每个网页进程各留一份。常用字沿用 misans-normal 的分片方式，
其余的字按编码顺序每 SLICE_SIZE 个一片。只取子集，字形、字距和度量都不变。

用法: python3 scripts/fonts/slice_misans.py <整包字体所在目录> public/fonts
需要 fonttools 和 brotli
"""

import re
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont

SLICE_SIZE = 600
# 一行里挨着的西文之间有字距调整，拆到不同片里就会失效
LATIN = [(0x20, 0x24F), (0x2B0, 0x36F), (0x1E00, 0x1EFF), (0x2000, 0x206F), (0x20A0, 0x20CF), (0xFB00, 0xFB06)]
# 页面字重 → 字体文件。往细挪一级的原因见 index.html
WEIGHTS = {"Regular": "500", "Medium": "600", "Semibold": "700", "Bold": "800 900"}


def parse_ranges(text: str) -> set[int]:
    points: set[int] = set()
    for item in text.split(","):
        first, _, last = item.strip()[2:].partition("-")
        points |= set(range(int(first, 16), int(last or first, 16) + 1))
    return points


def format_ranges(points: list[int]) -> str:
    groups: list[list[int]] = []
    for point in points:
        if groups and point == groups[-1][1] + 1:
            groups[-1][1] = point
        else:
            groups.append([point, point])
    return ",".join(f"U+{a:X}" if a == b else f"U+{a:X}-{b:X}" for a, b in groups)


def face(file: str, weight: str, ranges: str) -> str:
    return (
        f"@font-face{{font-family:MiSans;font-style:normal;font-weight:{weight};font-display:swap;"
        f"src:url('{file}') format('woff2');unicode-range:{ranges}}}"
    )


def plan(covered: set[int], normal: list[set[int]]) -> list[list[int]]:
    latin = {point for a, b in LATIN for point in range(a, b + 1)} & covered
    slices = [latin]
    left = covered - latin
    for points in normal:
        slices.append(points & left)
        left -= points
    rest = sorted(left)
    slices += [set(rest[i : i + SLICE_SIZE]) for i in range(0, len(rest), SLICE_SIZE)]
    return [sorted(points) for points in slices if points]


def write_slice(job: tuple[str, str, list[int]]) -> int:
    source, target, points = job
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
    return Path(target).stat().st_size


def main() -> None:
    source, output = Path(sys.argv[1]), Path(sys.argv[2])
    css = (output / "misans-normal/MiSans-Normal.css").read_text()
    normal = [parse_ranges(text) for text in re.findall(r"unicode-range:([^;}]+)", css)]
    common = set().union(*normal)
    rules, jobs = [], []
    for name, weight in WEIGHTS.items():
        font = source / f"MiSans-{name}.woff2"
        slices = plan(set(TTFont(font).getBestCmap()), normal)
        folder = output / f"misans-{name.lower()}"
        folder.mkdir(parents=True, exist_ok=True)
        for index, points in enumerate(slices):
            file = f"{folder.name}/{index}.woff2"
            jobs.append((str(font), str(output / file), points))
            rules.append(face(file, weight, format_ranges(points)))
            # 400 用的 Normal 只有常用字，缺的由 Regular 补上
            missing = [point for point in points if point not in common]
            if name == "Regular" and missing:
                rules.append(face(file, "400", format_ranges(missing)))
    with ProcessPoolExecutor(max_workers=4) as pool:
        total = sum(pool.map(write_slice, jobs, chunksize=4))
    (output / "misans.css").write_text("\n".join(rules) + "\n")
    print(f"{len(jobs)} slices, {total / 1e6:.1f} MB")


if __name__ == "__main__":
    main()
