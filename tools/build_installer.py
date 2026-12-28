#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""构建 CTF-Astionax中枢 的干净 Windows 安装包。

用法：
  python tools/build_installer.py [--app-dir target/portable/release]

流程：
  1. 收集 open-source 版本桌面程序与许可证文档到 build/installer/payload；
  2. 生成 installer/payload.zip；
  3. dotnet publish 单文件 WinForms 安装器（installer/CTFAstionaxSetup.csproj）；
  4. 复制为 dist/CTF-Astionax中枢-Setup-<版本>.exe 并写出 .sha256。
"""
from __future__ import annotations

import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PAYLOAD_DIR = ROOT / "build" / "installer" / "payload"
PUBLISH_DIR = ROOT / "build" / "installer" / "publish"
PAYLOAD_ZIP = ROOT / "installer" / "payload.zip"
DIST = ROOT / "dist"
DOTNET = Path(os.environ.get("DOTNET_EXE") or (shutil.which("dotnet") or "dotnet"))

APP_FILES = [
    "ccb-desktop.exe",
    "ccb-archive-host.exe",
    "ccb-archive-cli.exe",
]
DOC_FILES = [
    "README.md",
    "LICENSE",
    "NOTICE.md",
    "THIRD-PARTY-NOTICES.md",
    "THIRD-PARTY.txt",
    "THIRD-PARTY-DOTNET-LICENSE.txt",
    "THIRD-PARTY-DOTNET-ThirdPartyNotices.txt",
    "DESKTOP.md",
]
DOC_SUBDIR = ["docs/UPDATER.md", "docs/CLI-REFERENCE.md"]


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def read_version() -> str:
    legal = (ROOT / "ui" / "src" / "legal.ts").read_text(encoding="utf-8")
    m = re.search(r"APP_VERSION\s*=\s*'([^']+)'", legal)
    if not m:
        raise SystemExit("无法从 ui/src/legal.ts 读取 APP_VERSION")
    version = m.group(1)
    installer = (ROOT / "installer" / "Program.cs").read_text(encoding="utf-8")
    if f'Version = "{version}"' not in installer:
        raise SystemExit(f"installer/Program.cs 的 Version 与 APP_VERSION ({version}) 不一致，请先同步版本号")
    return version


def copy_payload_file(src: Path, dst: Path) -> None:
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, dst)


def stage_payload(app_dir: Path) -> None:
    if PAYLOAD_DIR.exists():
        shutil.rmtree(PAYLOAD_DIR)
    app_out = PAYLOAD_DIR / "02-Control" / "app"
    app_out.mkdir(parents=True, exist_ok=True)

    missing = [f for f in APP_FILES if not (app_dir / f).is_file()]
    if missing:
        raise SystemExit(f"缺少构建产物 {missing}；请先运行 tools/portable-build.ps1")
    for name in APP_FILES:
        copy_payload_file(app_dir / name, app_out / name)

    for name in DOC_FILES:
        src = ROOT / name
        if not src.is_file():
            raise SystemExit(f"缺少文档 {src}")
        copy_payload_file(src, PAYLOAD_DIR / name)
        copy_payload_file(src, app_out / name)
    for rel in DOC_SUBDIR:
        src = ROOT / rel
        if not src.is_file():
            raise SystemExit(f"缺少文档 {src}")
        copy_payload_file(src, PAYLOAD_DIR / rel)
        copy_payload_file(src, app_out / rel)

    if PAYLOAD_ZIP.exists():
        PAYLOAD_ZIP.unlink()
    with zipfile.ZipFile(PAYLOAD_ZIP, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for cur, _dirs, files in os.walk(PAYLOAD_DIR):
            for name in sorted(files):
                p = Path(cur) / name
                arc = p.relative_to(PAYLOAD_DIR).as_posix()
                z.write(p, arc)
    print(f"payload: {PAYLOAD_ZIP} ({PAYLOAD_ZIP.stat().st_size} bytes)")


def publish_installer(version: str) -> Path:
    if not DOTNET.is_file():
        raise SystemExit(f"找不到 dotnet：{DOTNET}")
    if PUBLISH_DIR.exists():
        shutil.rmtree(PUBLISH_DIR)
    PUBLISH_DIR.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env.setdefault("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
    env.setdefault("DOTNET_NOLOGO", "1")
    cmd = [
        str(DOTNET), "publish", str(ROOT / "installer" / "CTFAstionaxSetup.csproj"),
        "-c", "Release",
        "-r", "win-x64",
        "--self-contained", "true",
        "-p:Version=" + version,
        "-p:DebugType=none",
        "-o", str(PUBLISH_DIR),
    ]
    print("run:", " ".join(cmd))
    r = subprocess.run(cmd, cwd=str(ROOT), env=env, text=True, encoding="utf-8", errors="replace")
    if r.returncode != 0:
        raise SystemExit(f"dotnet publish 失败（退出码 {r.returncode}）")
    exe = PUBLISH_DIR / "CTFAstionaxSetup.exe"
    if not exe.is_file():
        candidates = sorted(PUBLISH_DIR.glob("*.exe"))
        if not candidates:
            raise SystemExit("dotnet publish 未生成 exe")
        exe = candidates[0]
    return exe


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--app-dir", default=str(ROOT / "target" / "portable" / "release"))
    args = parser.parse_args()

    version = read_version()
    app_dir = Path(args.app_dir).resolve()
    print(f"CTF-Astionax中枢 安装包构建 v{version}；app_dir={app_dir}")

    stage_payload(app_dir)
    built = publish_installer(version)

    DIST.mkdir(parents=True, exist_ok=True)
    out_name = f"CTF-Astionax中枢-Setup-{version}.exe"
    out = DIST / out_name
    shutil.copy2(built, out)
    digest = sha256_file(out)
    (DIST / (out_name + ".sha256")).write_text(f"{digest}  {out_name}\n", encoding="utf-8")
    print(f"installer: {out} ({out.stat().st_size} bytes)")
    print(f"sha256: {digest}")
    print(f"checksum: {DIST / (out_name + '.sha256')}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
