// R1 延迟基准：对比旧「逐请求 spawn」路径与新的常驻 core-serve 内核。
// 用法:
//   node tools/bench_core.cjs [--bin target/release] [--n 12]
//        [--workspace <已初始化工作区>] [--json target/bench-core-r1.json]
// 默认在临时目录创建隔离工作区与数据根，不触碰当前用户档案。
// 旧路径: platform-status 走 local-request（每次 spawn）；snapshot 走已启动 serve + 每次 spawn request-stdin。
// 新路径: 一个 core-serve 常驻子进程，行分隔 JSON 请求全部复用同一进程。
const cp = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const argv = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = argv.indexOf(name);
  return i >= 0 && i + 1 < argv.length ? argv[i + 1] : fallback;
};
const BIN_DIR = path.resolve(opt('--bin', 'target/release'));
const N = Math.max(3, Number.parseInt(opt('--n', '12'), 10) || 12);
const WORKSPACE = opt('--workspace', '');
const JSON_OUT = opt('--json', '');
const MODE = opt('--mode', 'both');
const HOST = path.join(BIN_DIR, 'ccb-archive-host.exe');
const CLI = path.join(BIN_DIR, 'ccb-archive-cli.exe');

for (const exe of [HOST, CLI]) {
  if (!fs.existsSync(exe)) {
    console.error('missing binary: ' + exe);
    process.exit(1);
  }
}

const tempRoot = fs.mkdtempSync(
  path.join(process.env.CCB_BENCH_TMP || process.env.TMPDIR || os.tmpdir(), 'ccb-bench-r1-'),
);
const dataRoot = path.join(tempRoot, 'data');
const credRoot = path.join(tempRoot, 'cred');
const env = {
  ...process.env,
  CCB_DATA_ROOT: dataRoot,
  CCB_CREDENTIAL_DIR: credRoot,
  CCB_HANDOFF_TICK_MS: '3600000',
};
let workspace = WORKSPACE ? path.resolve(WORKSPACE) : path.join(tempRoot, 'workspace');
let tempWorkspace = !WORKSPACE;

const runSync = (file, args, options = {}) =>
  cp.spawnSync(file, args, {
    encoding: 'utf8',
    windowsHide: true,
    env,
    ...options,
  });

if (tempWorkspace) {
  const init = runSync(CLI, ['init', workspace]);
  if (init.status !== 0) {
    console.error('init failed: ' + (init.stderr || init.stdout));
    process.exit(1);
  }
  for (const [op, args] of [
    ['contest', [workspace, 'c1', '基准测试赛']],
    ['task', [workspace, 'c1', 't1', 'web', '基准题一']],
    ['task', [workspace, 'c1', 't2', 'misc', '基准题二']],
    ['task', [workspace, 'c1', 't3', 'reverse', '基准题三']],
    ['task', [workspace, 'c1', 't4', 'pwn', '基准题四']],
    ['task', [workspace, 'c1', 't5', 'crypto', '基准题五']],
  ]) {
    const r = runSync(CLI, [op, ...args]);
    if (r.status !== 0) {
      console.error(op + ' failed: ' + (r.stderr || r.stdout));
      process.exit(1);
    }
  }
}
const marker = fs.readFileSync(path.join(workspace, '.ccb'), 'utf8');
const parts = marker.split('\n');
if (parts[0] !== 'CCB-LOCAL-ARCHIVE-2' || !parts[1]) {
  console.error('not a second-version workspace: ' + workspace);
  process.exit(1);
}
const wid = parts[1];
// 档案命令期望根路径与工作区一致；harness 参数也携带同一路径文本。
const rootText = workspace;

const nowMs = () => Number(process.hrtime.bigint()) / 1e6;
const since = (t0) => Number(process.hrtime.bigint() - t0) / 1e6;
const round = (v) => Math.round(v * 100) / 100;

function stats(values) {
  const all = values.map(round);
  const sorted = [...all].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  const p50 = sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
  return {
    n: all.length,
    p50_ms: round(p50),
    min_ms: sorted[0],
    max_ms: sorted[sorted.length - 1],
    all,
  };
}

function checkResult(op, result) {
  if (!result || typeof result !== 'object' || result.error) {
    throw new Error(op + ' failed: ' + JSON.stringify(result));
  }
  return result.result;
}

async function benchSpawn() {
  const serveEnv = { ...env, CCB_EXPECT_ROOT: fs.realpathSync(workspace) };
  const serve = cp.spawn(HOST, ['serve', workspace, wid], {
    env,
    windowsHide: true,
    stdio: 'ignore',
  });
  let serveExited = false;
  serve.on('exit', () => {
    serveExited = true;
  });
  let spawns = 1;
  const pingOk = () => {
    const r = runSync(HOST, ['request-stdin', wid, 'ping'], { input: '[]', env: serveEnv });
    spawns += 1;
    return r.status === 0;
  };
  const startPing = nowMs();
  let ready = false;
  while (nowMs() - startPing < 30000) {
    if (pingOk()) {
      ready = true;
      break;
    }
    await new Promise((r) => setTimeout(r, 80));
  }
  if (!ready) {
    serve.kill();
    throw new Error('serve did not become ready');
  }
  const spawnStatus = () => {
    const args = [rootText, wid, '{}'];
    const t0 = process.hrtime.bigint();
    const r = runSync(HOST, ['local-request', 'platform-status'], {
      input: JSON.stringify(args),
      env,
    });
    const ms = since(t0);
    spawns += 1;
    if (r.status !== 0) throw new Error('spawn platform-status failed: ' + (r.stderr || ''));
    checkResult('spawn platform-status', JSON.parse(r.stdout));
    return ms;
  };
  const spawnSnapshot = () => {
    const t0 = process.hrtime.bigint();
    const r = runSync(HOST, ['request-stdin', wid, 'snapshot'], {
      input: '[]',
      env: serveEnv,
    });
    const ms = since(t0);
    spawns += 1;
    if (r.status !== 0) throw new Error('spawn snapshot failed: ' + (r.stderr || ''));
    checkResult('spawn snapshot', JSON.parse(r.stdout));
    return ms;
  };
  // 预热与测量同样各做两次前缀调用；旧路径无缓存，预热只统一脚本节奏。
  const statusAll = [];
  const snapshotAll = [];
  for (let i = 0; i < 2; i++) {
    spawnStatus();
    spawnSnapshot();
  }
  const statusFirst = spawnStatus();
  const snapshotFirst = spawnSnapshot();
  for (let i = 0; i < N; i++) statusAll.push(spawnStatus());
  for (let i = 0; i < N; i++) snapshotAll.push(spawnSnapshot());
  runSync(HOST, ['request-stdin', wid, 'shutdown'], { input: '[]', env: serveEnv });
  spawns += 1;
  await new Promise((resolve) => {
    if (serveExited || serve.exitCode !== null) {
      resolve();
      return;
    }
    const timer = setTimeout(() => {
      serve.kill();
      resolve();
    }, 3000);
    serve.once('exit', () => {
      clearTimeout(timer);
      resolve();
    });
  });
  return {
    platform_status: { ...stats(statusAll), first_call_ms: round(statusFirst), spawns: N + 1 },
    snapshot: { ...stats(snapshotAll), first_call_ms: round(snapshotFirst), spawns: N + 1 },
    spawns_total: spawns,
    per_request_spawn: true,
  };
}

async function benchCore() {
  const t0 = process.hrtime.bigint();
  const core = cp.spawn(HOST, ['core-serve', workspace, wid], {
    env,
    windowsHide: true,
    stdio: ['pipe', 'pipe', 'ignore'],
  });
  let nextId = 0;
  const pending = new Map();
  let buffer = '';
  core.stdout.setEncoding('utf8');
  let coreExited = false;
  core.stdout.on('data', (chunk) => {
    buffer += chunk;
    let index;
    while ((index = buffer.indexOf('\n')) >= 0) {
      const line = buffer.slice(0, index);
      buffer = buffer.slice(index + 1);
      if (!line.trim()) continue;
      let message;
      try {
        message = JSON.parse(line);
      } catch {
        continue;
      }
      const waiter = pending.get(message.id);
      if (!waiter) continue;
      pending.delete(message.id);
      if (message.error != null) waiter.reject(new Error(message.error));
      else waiter.resolve(message.result);
    }
  });
  core.on('exit', () => {
    coreExited = true;
    for (const waiter of pending.values()) waiter.reject(new Error('core exited'));
    pending.clear();
  });
  const rpc = (kind, op, args) => {
    const id = ++nextId;
    const t = process.hrtime.bigint();
    return new Promise((resolve, reject) => {
      pending.set(id, {
        resolve: (result) => resolve({ result, ms: since(t) }),
        reject,
      });
      core.stdin.write(JSON.stringify({ id, kind, op, args }) + '\n');
    });
  };
  // 首个 ping 等待内核打开并恢复工作区。
  const ping = await rpc('request', 'ping', []);
  const startupMs = since(t0);
  if (ping.result.workspace_id !== wid) throw new Error('core workspace mismatch');
  const pid = core.pid;
  const statusCall = async () => {
    const { result, ms } = await rpc('local', 'platform-status', [rootText, wid, '{}']);
    checkResult('core platform-status', result);
    return ms;
  };
  const snapshotCall = async () => {
    const { result, ms } = await rpc('request', 'snapshot', []);
    checkResult('core snapshot', result);
    return ms;
  };
  for (let i = 0; i < 2; i++) {
    await statusCall();
    await snapshotCall();
  }
  const statusFirst = await statusCall();
  const snapshotFirst = await snapshotCall();
  const statusAll = [];
  const snapshotAll = [];
  for (let i = 0; i < N; i++) statusAll.push(await statusCall());
  for (let i = 0; i < N; i++) snapshotAll.push(await snapshotCall());
  // 全部请求复用同一子进程：PID 不变且只 spawn 一次。
  const samePid = core.pid === pid && core.exitCode === null;
  await rpc('request', 'shutdown', []);
  await new Promise((resolve) => {
    if (coreExited || core.exitCode !== null) {
      resolve();
      return;
    }
    const timer = setTimeout(() => {
      core.kill();
      resolve();
    }, 3000);
    core.once('exit', () => {
      clearTimeout(timer);
      resolve();
    });
  });
  return {
    startup_ms: round(startupMs),
    pid_constant: samePid,
    platform_status: { ...stats(statusAll), first_call_ms: round(statusFirst), spawns: 0 },
    snapshot: { ...stats(snapshotAll), first_call_ms: round(snapshotFirst), spawns: 0 },
    spawns_total: 1,
    per_request_spawn: false,
  };
}

function baselineRef() {
  try {
    const raw = JSON.parse(
      fs.readFileSync(path.resolve('target/baseline-latency-r1.json'), 'utf8'),
    );
    return {
      platform_status_p50_ms: raw.platform_status && raw.platform_status.p50_ms,
      snapshot_p50_ms: raw.snapshot && raw.snapshot.p50_ms,
      note: raw.note,
    };
  } catch {
    return null;
  }
}

(async () => {
  const result = {
    when: new Date().toISOString(),
    binary: HOST,
    workspace: { root: workspace, workspace_id: wid, isolated: tempWorkspace },
    n: N,
    baseline_ref: baselineRef(),
    modes: {},
  };
  if (MODE !== 'core') result.modes.spawn = await benchSpawn();
  if (MODE !== 'spawn') result.modes.core = await benchCore();
  const line = (label, s) =>
    `${label}: p50=${s.p50_ms}ms min=${s.min_ms}ms max=${s.max_ms}ms (n=${s.n}, first=${s.first_call_ms}ms)`;
  console.log('workspace: ' + workspace + ' (isolated=' + tempWorkspace + ', id=' + wid + ')');
  if (result.modes.spawn) {
    console.log('[spawn] ' + line('platform-status', result.modes.spawn.platform_status));
    console.log('[spawn] ' + line('snapshot', result.modes.spawn.snapshot));
    console.log(
      '[spawn] total spawns=' +
        result.modes.spawn.spawns_total +
        ' per_request_spawn=' +
        result.modes.spawn.per_request_spawn,
    );
  }
  if (result.modes.core) {
    console.log(
      '[core]  startup=' +
        result.modes.core.startup_ms +
        'ms pid_constant=' +
        result.modes.core.pid_constant,
    );
    console.log('[core]  ' + line('platform-status', result.modes.core.platform_status));
    console.log('[core]  ' + line('snapshot', result.modes.core.snapshot));
    console.log(
      '[core]  total spawns=' +
        result.modes.core.spawns_total +
        ' per_request_spawn=' +
        result.modes.core.per_request_spawn,
    );
  }
  if (result.modes.spawn && result.modes.core) {
    const s = result.modes.spawn;
    const c = result.modes.core;
    console.log(
      'delta: platform-status p50 ' +
        s.platform_status.p50_ms +
        'ms -> ' +
        c.platform_status.p50_ms +
        'ms (' +
        round((1 - c.platform_status.p50_ms / s.platform_status.p50_ms) * 100) +
        '% lower); snapshot p50 ' +
        s.snapshot.p50_ms +
        'ms -> ' +
        c.snapshot.p50_ms +
        'ms (' +
        round((1 - c.snapshot.p50_ms / s.snapshot.p50_ms) * 100) +
        '% lower)',
    );
  }
  if (result.baseline_ref) {
    console.log(
      'baseline(.25.17): platform-status p50=' +
        result.baseline_ref.platform_status_p50_ms +
        'ms snapshot p50=' +
        result.baseline_ref.snapshot_p50_ms +
        'ms',
    );
  }
  if (JSON_OUT) {
    const target = path.resolve(JSON_OUT);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, JSON.stringify(result, null, 2) + '\n');
    console.log('wrote ' + target);
  }
  fs.rmSync(tempRoot, { recursive: true, force: true });
})().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  fs.rmSync(tempRoot, { recursive: true, force: true });
  process.exit(1);
});
