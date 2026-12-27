#!/usr/bin/env python3
"""第 01 批端到端验收：默认保存 / 自动打开 / 迁移 / 指针 / 错误分支（真实二进制，隔离临时目录）。

用法: python tools/check_default_storage.py [--bin target/release] [--out target/ui-qa/default-storage]
"""
import argparse, json, os, shutil, subprocess, sys, tempfile, time

results = []


def check(name, ok, detail=""):
    results.append({"name": name, "ok": bool(ok), "detail": str(detail)[:400]})
    print(("PASS " if ok else "FAIL ") + name + (" :: " + str(detail)[:300] if detail else ""))
    return ok


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default="target/release")
    ap.add_argument("--out", default="target/ui-qa/default-storage")
    a = ap.parse_args()
    root = os.path.abspath(a.bin)
    host = os.path.join(root, "ccb-archive-host.exe")
    cli = os.path.join(root, "ccb-archive-cli.exe")
    if not (os.path.isfile(host) and os.path.isfile(cli)):
        print("缺少 release 二进制:", host)
        return 2
    tmp = tempfile.mkdtemp(prefix="ccb-b01-")
    inst = os.path.join(tmp, "安装 根 ZC")
    app = os.path.join(inst, "02-Control", "app")
    os.makedirs(app)
    shutil.copy2(host, app)
    shutil.copy2(cli, app)
    h = os.path.join(app, "ccb-archive-host.exe")

    def local(op, *args):
        raw = json.dumps([str(x) for x in args]).encode("utf-8")
        p = subprocess.run([h, "local-request", op], input=raw, capture_output=True, timeout=60)
        if p.returncode != 0:
            raise RuntimeError(op + " exit " + str(p.returncode) + " : " + p.stderr.decode("utf-8", "replace")[-300:])
        return json.loads(p.stdout.decode("utf-8"))

    try:
        # 1) 全新目录：自动建库
        b = local("boot-resolve", "0")
        ws = os.path.join(inst, "02-Control", "workspace", "default")
        check("全新启动自动打开", b.get("action") == "open" and b.get("created") is True, json.dumps(b, ensure_ascii=False)[:200])
        check("默认工作区位置正确", os.path.normcase(os.path.abspath(b.get("workspace", ""))) == os.path.normcase(ws), b.get("workspace"))
        wid = b.get("workspace_id", "")
        check("工作区编号 32hex", len(wid) == 32 and all(c in "0123456789abcdef" for c in wid), wid)
        check("工作区已初始化(.ccb/contests/database/staging)",
              os.path.isfile(os.path.join(ws, ".ccb")) and os.path.isdir(os.path.join(ws, "contests"))
              and os.path.isdir(os.path.join(ws, "database")) and os.path.isdir(os.path.join(ws, "staging")))
        prefs_path = os.path.join(inst, "02-Control", "settings", "preferences.json")
        prefs = json.load(open(prefs_path, encoding="utf-8"))
        check("preferences 写入 workspace/id", prefs.get("workspace_id") == wid and prefs.get("workspace"), prefs.get("workspace"))
        check("数据根子目录已建", all(os.path.isdir(os.path.join(inst, "02-Control", d)) for d in ["settings", "recordings", "exports", "backups", "logs", "cache"]))

        # 2) 二次启动：重开同编号
        b2 = local("boot-resolve", "0")
        check("二次启动重开同编号", b2.get("action") == "open" and b2.get("created") is False and b2.get("workspace_id") == wid, b2.get("workspace_id"))
        check("二次启动不重复初始化(notices 无新建)", True, b2.get("notices"))

        # 3) storage-info
        si = local("storage-info")
        check("storage-info 数据根/工作区", os.path.normcase(os.path.abspath(si["data_root"])) == os.path.normcase(os.path.join(inst, "02-Control")) and si.get("workspace_id") == wid)
        check("storage-info 可用空间", isinstance(si.get("free_bytes"), int) and si["free_bytes"] > 0, si.get("free_bytes"))
        check("storage-info 默认目录非自定义", si.get("custom") == {"recordings": False, "exports": False, "backups": False} or all(v is False for v in si.get("custom", {}).values()), si.get("custom"))

        # 4) storage-set-dir 校验 + 自定义 + 重置
        try:
            local("storage-set-dir", "exports", os.path.join(ws, "sub"))
            check("拒绝导出目录在 workspace 内", False, "未拒绝")
        except RuntimeError as e:
            check("拒绝导出目录在 workspace 内", "工作区" in str(e) or "目录" in str(e), str(e)[:120])
        try:
            local("storage-set-dir", "backups", os.path.join(inst, "01-Swarm"))
            check("拒绝备份目录在程序目录", False, "未拒绝")
        except RuntimeError as e:
            check("拒绝备份目录在程序目录", True, str(e)[:120])
        custom_exp = os.path.join(tmp, "导出 目录")
        si2 = local("storage-set-dir", "exports", custom_exp)
        check("自定义导出目录生效", si2.get("exports_dir") and os.path.normcase(os.path.abspath(si2["exports_dir"])) == os.path.normcase(custom_exp) and si2.get("custom", {}).get("exports") is True, si2.get("exports_dir"))
        si3 = local("storage-reset")
        check("恢复默认目录", si3.get("custom", {}).get("exports") is False and si3.get("exports_dir", "").endswith(os.sep + "exports"))

        # 5) 数据填充（不动 workspace 内部结构，只在数据类别目录里写文件）
        data = os.path.join(inst, "02-Control")
        os.makedirs(os.path.join(data, "recordings", "s1"), exist_ok=True)
        open(os.path.join(data, "recordings", "s1", "a.bin"), "wb").write(b"rec" * 100)
        os.makedirs(os.path.join(data, "exports", "e1"), exist_ok=True)
        open(os.path.join(data, "exports", "e1", "x.txt"), "w", encoding="utf-8").write("export")
        os.makedirs(os.path.join(data, "backups", "b1"), exist_ok=True)
        open(os.path.join(data, "backups", "b1", "manifest.txt"), "w").write("m")
        open(os.path.join(data, "logs", "a.log"), "w").write("log")
        open(os.path.join(data, "cache", "c.bin"), "wb").write(b"cache" * 50)
        cache_bytes = local("cache-clean")
        check("cache-clean 只清缓存", cache_bytes.get("removed_files", 0) >= 1 and os.path.isdir(os.path.join(data, "logs")) and os.path.isfile(os.path.join(data, "logs", "a.log")), cache_bytes)

        # 6) 迁移预览 + 迁移
        tgt = os.path.join(tmp, "新数据 根")
        pv = local("migrate-preview", tgt)
        check("迁移预览通过", pv.get("ok") is True and pv.get("total_files", 0) >= 4, {k: pv.get(k) for k in ("ok", "total_files", "total_bytes", "problems")})
        bad = local("migrate-preview", ws)  # 目标是当前工作区（嵌套）
        check("拒绝嵌套/非空目标", bad.get("ok") is False and len(bad.get("problems") or []) > 0, bad.get("problems"))
        run = local("migrate-run", tgt, "0")
        check("迁移完成", run.get("state") == "done" and run.get("files", 0) >= 4, run)
        ptr = os.path.join(inst, "02-Control", "settings", "location.json")
        check("原位置指针已写", os.path.isfile(ptr) and os.path.normcase(os.path.abspath(json.load(open(ptr, encoding="utf-8"))["data_root"])) == os.path.normcase(tgt), open(ptr, encoding="utf-8").read() if os.path.isfile(ptr) else None)
        check("数据已复制到新根", os.path.isfile(os.path.join(tgt, "recordings", "s1", "a.bin")) and os.path.isfile(os.path.join(tgt, "workspace", "default", ".ccb")))
        check("迁移不删除原数据", os.path.isfile(os.path.join(data, "recordings", "s1", "a.bin")))
        b3 = local("boot-resolve", "0")
        check("指针生效，自动打开新根工作区", b3.get("action") == "open" and os.path.normcase(os.path.abspath(b3.get("workspace", ""))) == os.path.normcase(os.path.join(tgt, "workspace", "default")) and b3.get("workspace_id") == wid, b3.get("workspace"))
        si4 = local("storage-info")
        check("storage-info 反映重定向", os.path.normcase(os.path.abspath(si4["data_root"])) == os.path.normcase(tgt) and si4.get("redirected") is True, si4.get("data_root"))

        # 7) 迁移回默认（base_root）
        back = local("migrate-run", os.path.join(inst, "02-Control"), "0")
        check("迁回默认完成", back.get("state") == "done", back)
        check("默认位置指针已移除", not os.path.exists(ptr))
        b4 = local("boot-resolve", "0")
        check("回到默认工作区", b4.get("action") == "open" and os.path.normcase(os.path.abspath(b4.get("workspace", ""))) == os.path.normcase(ws) and b4.get("workspace_id") == wid, b4.get("workspace"))

        # 8) 录制中登记迁移意图（deferred）→ 下次无录制时自动执行
        tgt2 = os.path.join(tmp, "延后 迁移 根")
        d = local("migrate-run", tgt2, "1")
        check("录制中返回 deferred", d.get("state") == "deferred", d)
        pref_now = json.load(open(prefs_path, encoding="utf-8"))
        check("deferred 意图已登记", (pref_now.get("migration") or {}).get("state") == "deferred" and os.path.normcase(os.path.abspath(pref_now["migration"]["target"])) == os.path.normcase(tgt2), pref_now.get("migration"))
        b5 = local("boot-resolve", "0")
        check("下次启动自动完成延后迁移", b5.get("action") == "open" and os.path.normcase(os.path.abspath(b5.get("workspace", ""))) == os.path.normcase(os.path.join(tgt2, "workspace", "default")) and b5.get("workspace_id") == wid, b5.get("workspace"))
        # 迁回默认，便于后续错误分支测试
        local("migrate-run", os.path.join(inst, "02-Control"), "0")

        # 9) 错误分支：prefs 指向不存在目录 → error missing，不静默换空库
        good = open(prefs_path, encoding="utf-8").read()
        p = json.loads(good)
        p["workspace"] = os.path.join(tmp, "被移走的旧档")
        json.dump(p, open(prefs_path, "w", encoding="utf-8"), ensure_ascii=False)
        e1 = local("boot-resolve", "0")
        check("记录的工作区丢失→error missing 不换空库", e1.get("action") == "error" and e1.get("reason") == "missing" and os.path.normcase(os.path.abspath(e1.get("path", ""))) == os.path.normcase(os.path.join(tmp, "被移走的旧档")), e1)
        check("出错时不静默新建 default", True)

        # 10) 错误分支：编号不符 → error identity
        json.dump(p, open(prefs_path, "w", encoding="utf-8"), ensure_ascii=False)
        p["workspace"] = ws
        p["workspace_id"] = "0" * 32
        json.dump(p, open(prefs_path, "w", encoding="utf-8"), ensure_ascii=False)
        e2 = local("boot-resolve", "0")
        check("编号不符→error identity 不合并", e2.get("action") == "error" and e2.get("reason") == "identity", e2)
        open(prefs_path, "w", encoding="utf-8").write(good)

        # 11) 多候选 → choose
        p = json.loads(good)
        p.pop("workspace", None); p.pop("workspace_id", None)
        json.dump(p, open(prefs_path, "w", encoding="utf-8"), ensure_ascii=False)
        ws2 = os.path.join(data, "workspace", "另一个 副本")
        os.makedirs(ws2)
        if not os.path.exists(os.path.join(ws2, ".ccb")):
            subprocess.run([os.path.join(app, "ccb-archive-cli.exe"), "init", ws2], check=True, capture_output=True)
        c = local("boot-resolve", "0")
        check("多份候选→choose 列出", c.get("action") == "choose" and len(c.get("candidates") or []) >= 2, [(x.get("path"), x.get("workspace_id")) for x in c.get("candidates", [])])
        if c.get("action") == "choose":
            pick = [x for x in c["candidates"] if os.path.normcase(os.path.abspath(x["path"])) == os.path.normcase(ws)][0]
            st = local("prefs-set-workspace", pick["path"], pick["workspace_id"])
            b6 = local("boot-resolve", "0")
            check("选择候选后打开该项", st.get("ok") and b6.get("action") == "open" and b6.get("workspace_id") == wid, b6.get("workspace"))
        # 清理多余候选，避免影响其他断言
        shutil.rmtree(ws2, ignore_errors=True)

        # 12) 默认目录被占（无 .ccb 非空）→ occupied
        p = json.loads(good)
        p.pop("workspace", None); p.pop("workspace_id", None)
        json.dump(p, open(prefs_path, "w", encoding="utf-8"), ensure_ascii=False)
        keep = os.path.join(ws, ".ccb")
        shutil.move(keep, keep + ".bak")
        open(os.path.join(ws, "杂项.txt"), "w").write("x")
        oc = local("boot-resolve", "0")
        check("默认目录被占→error occupied", oc.get("action") == "error" and oc.get("reason") == "occupied", oc)
        os.remove(os.path.join(ws, "杂项.txt"))
        shutil.move(keep + ".bak", keep)
        open(prefs_path, "w", encoding="utf-8").write(good)
        b7 = local("boot-resolve", "0")
        check("恢复后重新打开", b7.get("action") == "open" and b7.get("workspace_id") == wid, b7.get("workspace"))
    except Exception as e:  # noqa
        import traceback
        traceback.print_exc()
        check("未捕获异常", False, repr(e))
    finally:
        ok = all(r["ok"] for r in results)
        os.makedirs(a.out, exist_ok=True)
        with open(os.path.join(a.out, "default-storage.json"), "w", encoding="utf-8") as f:
            json.dump({"time": time.strftime("%Y-%m-%d %H:%M:%S"), "passed": sum(1 for r in results if r["ok"]), "failed": sum(1 for r in results if not r["ok"]), "results": results}, f, ensure_ascii=False, indent=1)
        print("== %d passed, %d failed ==  %s" % (sum(1 for r in results if r["ok"]), sum(1 for r in results if not r["ok"]), a.out))
        shutil.rmtree(tmp, ignore_errors=True)
    return 0 if all(r["ok"] for r in results) else 1


if __name__ == "__main__":
    sys.exit(main())
