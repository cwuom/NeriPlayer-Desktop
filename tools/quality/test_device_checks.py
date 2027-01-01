from __future__ import annotations

import io
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))

import device_checks  # noqa: E402


class DeviceChecksTest(unittest.TestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.git("init", "-q")
        self.commit({"areas.json": json.dumps([{"area": "声音", "paths": ["^audio/"], "try": "播一首歌"}, {"area": "同步", "paths": ["^sync/"], "try": "同步一次"}])})
        self.git("tag", "start")

    def git(self, *arguments: str) -> None:
        environment = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_SYSTEM=os.devnull)
        subprocess.run(["git", "-C", str(self.root), "-c", "user.name=t", "-c", "user.email=t@example.org", *arguments], check=True, capture_output=True, env=environment)

    def commit(self, files: dict[str, str]) -> None:
        for path, text in files.items():
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            (self.root / path).write_text(text, encoding="utf-8")
        self.git("add", "-A")
        self.git("commit", "-qm", "change")

    def listed(self, base: str = "start") -> tuple[int, str]:
        summary = self.root / "summary.md"
        with patch.dict(os.environ, GITHUB_STEP_SUMMARY=str(summary)), redirect_stdout(io.StringIO()) as printed, redirect_stderr(io.StringIO()):
            code = device_checks.main(["--root", str(self.root), "--config", str(self.root / "areas.json"), "--base", base])
        if code == 0:
            self.assertEqual(printed.getvalue().strip(), summary.read_text(encoding="utf-8").strip())
        return code, printed.getvalue()

    def test_every_touched_area_is_listed_with_its_steps(self) -> None:
        self.commit({"audio/output.rs": "1"})
        self.commit({"docs/a.txt": "1"})
        self.assertEqual((0, "## 真机试什么\n\n- [ ] **声音**：播一首歌\n\n"), self.listed())

    def test_tests_and_documents_need_no_computer(self) -> None:
        self.commit({"audio/tests.rs": "1", "audio/__tests__/a.ts": "1", "audio/README.md": "1"})
        self.assertIn("没有碰到", self.listed()[1])

    def test_a_file_that_leaves_an_area_still_counts(self) -> None:
        self.commit({"audio/output.rs": "fn play() {}\n" * 9})
        self.git("tag", "-f", "start")
        self.git("mv", "audio/output.rs", "output.rs")
        self.git("commit", "-qm", "move")
        self.assertIn("**声音**", self.listed()[1])

    def test_an_unknown_base_is_an_error(self) -> None:
        self.assertEqual(2, self.listed("no-such-commit")[0])

    def test_every_path_of_the_real_settings_matches_a_shipped_file(self) -> None:
        files = subprocess.run(["git", "-C", str(device_checks.ROOT), "ls-files"], check=True, capture_output=True, text=True, encoding="utf-8").stdout.splitlines()
        shipped = [path for path in files if not device_checks.NOT_SHIPPED.search(path)]
        for area in json.loads(device_checks.CONFIG.read_text(encoding="utf-8")):
            for pattern in area["paths"]:
                with self.subTest(area=area["area"], pattern=pattern):
                    self.assertTrue(any(re.search(pattern, path) for path in shipped))

    def test_the_root_file_of_a_store_belongs_to_the_area_of_its_folder(self) -> None:
        areas = json.loads(device_checks.CONFIG.read_text(encoding="utf-8"))
        for path, area in (("src/stores/player.ts", "播放与音频输出"), ("src/stores/player/transport.ts", "播放与音频输出"), ("src/stores/auth.ts", "登录"),
                           ("src/stores/download.ts", "下载与本地音乐"), ("src/stores/sync.ts", "与手机同步"), ("src/stores/settings.ts", "旧版本的数据"),
                           ("src-tauri/src/commands/player_cmd/mod.rs", "播放与音频输出"), ("src-tauri/src/commands/listen_together_cmd.rs", "一起听")):
            with self.subTest(path=path):
                self.assertIn(area, [one["area"] for one in areas if any(re.search(pattern, path) for pattern in one["paths"])])


if __name__ == "__main__":
    unittest.main()
