"""列出一个改动碰到的、只有真机才试得出来的部分，以及各要试哪几步。

    python3 -B tools/quality/device_checks.py --base origin/main

只看改动的文件路径，不需要任何人声明。范围和步骤写在 config/quality/device-checks.json。
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CONFIG = ROOT / "config/quality/device-checks.json"
# 测试和说明文件不会装到用户的电脑上
NOT_SHIPPED = re.compile(r"(?:^|/)(?:__tests__|tests|fixtures)/|(?:^|/)tests\.rs$|_tests\.rs$|\.test\.\w+$|\.md$")


def changed_paths(root: Path, base: str, head: str) -> list[str]:
    # 不认重命名：文件搬出某个目录时，原来的路径也要算上
    command = ["git", "-C", str(root), "diff", "--no-renames", "--name-only", "-z", f"{base}...{head}"]
    output = subprocess.run(command, check=True, capture_output=True, text=True, encoding="utf-8").stdout
    return [path for path in output.split("\0") if path]


def touched(areas: list[dict], paths: list[str]) -> list[dict]:
    shipped = [path for path in paths if not NOT_SHIPPED.search(path)]
    return [area for area in areas if any(re.search(pattern, path) for pattern in area["paths"] for path in shipped)]


def report(areas: list[dict]) -> str:
    if not areas:
        return "## 真机试什么\n\n这次没有碰到 config/quality/device-checks.json 里列的部分。\n"
    return "\n".join(["## 真机试什么", "", *(f"- [ ] **{area['area']}**：{area['try']}" for area in areas), ""])


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--config", type=Path, default=CONFIG)
    parser.add_argument("--base", required=True)
    parser.add_argument("--head", default="HEAD")
    arguments = parser.parse_args(argv)
    try:
        areas = json.loads(arguments.config.read_text(encoding="utf-8"))
        text = report(touched(areas, changed_paths(arguments.root, arguments.base, arguments.head)))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"列不出改动：{(getattr(error, 'stderr', None) or str(error)).strip()}", file=sys.stderr)
        return 2
    print(text)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a", encoding="utf-8") as file:
            file.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
