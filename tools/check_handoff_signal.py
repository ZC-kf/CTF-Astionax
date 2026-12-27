"""V-P0-04 蜂群未解信号钩子测试（extension-overlay/backend/handoff_signal.py）。

只验证本地信号文件生成逻辑：未解终局写文件、已知已解/已拿到 flag 不写、无令牌/无联网。
用法: python tools/check_handoff_signal.py
"""
from __future__ import annotations

import asyncio
import importlib.util
import json
import os
import sys
import tempfile
import types
from pathlib import Path
from types import SimpleNamespace

if not __debug__:
    raise RuntimeError("Enable assertions")

ROOT = Path(__file__).resolve().parent.parent
OVERLAY = next(
    (
        base
        for base in (
            ROOT / "system-installer" / "extension-overlay" / "backend",
            ROOT.parent / "system-installer" / "extension-overlay" / "backend",
        )
        if (base / "handoff_signal.py").is_file()
    ),
    ROOT / "system-installer" / "extension-overlay" / "backend",
)


def main() -> None:
    tmp = tempfile.mkdtemp(prefix="ccb-signal-py-")
    os.environ["CCB_HANDOFF_SIGNAL_DIR"] = tmp
    # 最小 stub：只提供 FLAG_FOUND 常量，避免引入蜂群运行依赖
    stub = types.ModuleType("backend.solver_base")
    stub.FLAG_FOUND = "flag_found"
    sys.modules.setdefault("backend.solver_base", stub)
    pkg = types.ModuleType("backend")
    pkg.__path__ = [str(OVERLAY.parent)]
    sys.modules.setdefault("backend", pkg)
    spec = importlib.util.spec_from_file_location("backend.handoff_signal", OVERLAY / "handoff_signal.py")
    assert spec and spec.loader
    hs = importlib.util.module_from_spec(spec)
    sys.modules["backend.handoff_signal"] = hs
    spec.loader.exec_module(hs)

    class FakeSwarm:
        def __init__(self, name, *, solved=False, flag=None, gave_up=True):
            self.meta = SimpleNamespace(name=name)
            self.settings = SimpleNamespace(ccb_handoff_signal_dir="", ctfd_token="should-not-be-written")
            self.confirmed_flag = None
            self.winner = None
            self.solved = solved
            self.flag = flag
            self.gave_up = gave_up
            self.ctfd = SimpleNamespace(fetch_solved_names=self._solved_names)

        async def _solved_names(self):
            return {self.meta.name} if self.solved else set()

        async def run(self):
            if self.flag:
                return SimpleNamespace(status="flag_found", flag=self.flag)
            return SimpleNamespace(status="gave_up" if self.gave_up else "cancelled", flag=None)

    hs.install_unresolved_hook(FakeSwarm)

    async def exercise():
        await FakeSwarm("Web 未解题").run()
        await FakeSwarm("已解题", solved=True).run()
        await FakeSwarm("有flag题", flag="flag{ok}").run()
        await FakeSwarm("取消但未解", gave_up=False).run()

    asyncio.run(exercise())
    files = sorted(Path(tmp).glob("*.json"))
    assert len(files) == 2, f"应写 2 个未解信号，实际 {len(files)}"
    names = set()
    for file in files:
        data = json.loads(file.read_text(encoding="utf-8"))
        assert data["schema"] == "ccb-handoff-signal/1"
        assert data["source"] == "swarm"
        assert data["stage"] == "swarm-finished"
        assert data["challenge"] in {"Web 未解题", "取消但未解"}
        assert data["status"] in {"gave_up", "cancelled"}
        raw = file.read_text(encoding="utf-8")
        assert "should-not-be-written" not in raw and "flag{" not in raw
        names.add(data["challenge"])
    assert names == {"Web 未解题", "取消但未解"}, names
    # 显式 settings 目录优先于环境变量
    custom = Path(tmp) / "custom"
    out = hs.emit_unresolved(SimpleNamespace(ccb_handoff_signal_dir=str(custom)), challenge="显式目录题", run_id="r1")
    assert out and out.parent == custom and out.exists()
    data = json.loads(out.read_text(encoding="utf-8"))
    assert data["challenge"] == "显式目录题" and data["run"] == "r1"
    print("SIGNAL HOOK PASSED files=2 explicit_dir=ok no_secret=ok")


if __name__ == "__main__":
    main()
