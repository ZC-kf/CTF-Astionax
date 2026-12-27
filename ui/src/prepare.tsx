// 赛事准备台（31 号文档 §4.1 / V-P0-07，批次 A1）。
//
// 独立组件，供主控接入「比赛工具 → 赛事准备台（原赛前检查 tab）」；本文件不改动现有页面。
// 约定的 archive ops（主控在 crates/commands dispatch 与 apps/desktop 白名单里接线）：
//   prepare-overview <contest>                  → PrepareOverview（只读聚合：status/fields/dirs/issues）
//   prepare-scaffold <contest>                  → PrepareScaffoldResult（幂等：补建交接目录 inbox/outbox，
//                                                  没有本场 handoff-config 且平台地址可用时自动写入默认配置）
//   prepare-contest-create <name> <start_ms>    → PrepareCreateResult（建赛 + 脚手架 + 总览；start_ms=0 取当前时间）
// 复用的现有 op：
//   platform-save  （JSON 载荷字符串 {contest, kind, base_url, contest_url, contest_key, token, auto_sync, apply_swarm}）
//   platform-check （JSON 载荷字符串 {contest}；保存后触发连通性自检）
//
// 安全：Token / 模型 Key 只写不回显；界面只显示已保存 / 未保存 / 已过期；任何响应都不含明文凭据。
import {useCallback, useEffect, useRef, useState} from 'react'
import {ExternalLink, FolderPlus, KeyRound, Plus, RefreshCw, ShieldCheck, Wrench} from 'lucide-react'
import {api, time, type Contest, type Snapshot, type Task} from './archive'
import './control.css'
import './prepare.css'
import './delivery.css'

export type PrepareTone = 'ok' | 'warn' | 'bad' | 'muted'

export type PrepareIssue = {
  id: string
  severity: 'error' | 'warn' | 'info' | string
  title: string
  why: string
  action: string
  action_label?: string
}

export type PreparePlatformField = {
  label?: string
  state?: PrepareTone | string
  configured?: boolean
  kind?: string
  kind_mode?: string
  kind_label?: string
  base_url?: string
  contest_key?: string
  token_saved?: boolean
  token_state?: string
  token_label?: string
  gate_status?: string
  gate_label?: string
  gate_message?: string
  gate_checked_ms?: number | null
  paused?: boolean
  auto_sync?: boolean
  last_sync_ms?: number | null
  summary?: string
}

export type PrepareModelApp = {interface?: string; model?: string; state?: string; label?: string}

export type PrepareModelField = {
  label?: string
  state?: PrepareTone | string
  configured?: boolean
  interfaces?: number
  interfaces_with_key?: number
  key_saved?: boolean
  vendors?: string[]
  apps_bound?: number
  apps?: Record<string, PrepareModelApp>
  summary?: string
}

export type PrepareHandoffField = {
  label?: string
  state?: PrepareTone | string
  configured?: boolean
  customized?: boolean
  path?: string
  bridge?: string
  default_bridge?: string
  exists?: boolean
  inbox?: boolean
  outbox?: boolean
  auto?: boolean
  platform?: string
  summary?: string
  options?: Record<string, unknown>
}

export type PrepareOverview = {
  ok?: boolean
  error?: string
  contest?: string
  name?: string
  generated_ms?: number
  status?: 'ready' | 'needs_attention' | 'blocked' | string
  ready?: boolean
  issue_count?: number
  fields?: {
    contest?: {label?: string; value?: string; state?: string; auto?: boolean}
    name?: {label?: string; value?: string; state?: string; required?: boolean}
    start?: {label?: string; value_ms?: number | null; state?: string}
    platform?: PreparePlatformField
    model?: PrepareModelField
    handoff?: PrepareHandoffField
  }
  dirs?: {handoff?: string; inbox?: string; outbox?: string; handoff_root?: string; data_root?: string; customized?: boolean}
  issues?: PrepareIssue[]
}

export type PrepareScaffoldInfo = {
  handoff_dir?: string
  default_handoff_dir?: string
  customized?: boolean
  dir_ok?: boolean
  dir_error?: string | null
  created?: string[]
  config_written?: boolean
  config_revision?: number | null
  config_note?: string
}

export type PrepareScaffoldResult = {
  ok?: boolean
  error?: string
  contest?: string
  scaffold?: PrepareScaffoldInfo
  overview?: PrepareOverview
}

export type PrepareCreateResult = {
  ok?: boolean
  error?: string
  contest?: string
  name?: string
  started_ms?: number
  scaffold?: PrepareScaffoldInfo
  scaffold_error?: string | null
  overview?: PrepareOverview
}

type PlatformSaveReply = {ok?: boolean; error?: string; message?: string; warnings?: string[]}
type PlatformCheckReply = {ok?: boolean; status?: string; error_kind?: string; message?: string; error?: string; missing?: string[]}

export type PreparePanelProps = {
  contest?: Contest
  disabled?: boolean
  notify?: (message: string) => void
  reload?: () => Promise<void> | void
  /** 新建赛事成功后回调（主控用它选择新赛事并刷新快照）；不传时仅在本页提示。 */
  onCreated?: (contestId: string) => void
}

const errText = (e: unknown) => (e instanceof Error ? e.message : String(e ?? '未知错误'))
const isUrl = (v: string) => /^https?:\/\//i.test(v)
const CHUNQIU_HOST = /match\.ichunqiu\.com/i
const ACTIONS = ['go-platform', 'go-models', 'go-handoff', 'retry-check', 'create-handoff']

type WpLayerInfo = {known: boolean; draftOk: boolean; formal: boolean}
// 与后端 task.wp 四种标签对齐（Summary::wp）；未识别标签视为未知，不猜有/无正式稿。
const wpLayerOf = (wp?: string): WpLayerInfo => {
  const label = typeof wp === 'string' ? wp : ''
  const known =
    label === '底稿可用' || label === '底稿待核' || label === '有正式稿文件，待本人确认' || label === '有正式稿，底稿待核'
  return {
    known,
    draftOk: known && (label === '底稿可用' || label === '有正式稿文件，待本人确认'),
    formal: known && label.startsWith('有正式稿'),
  }
}

const MISSING_LABELS: Record<string, string> = {
  '01-题面与附件': '题面/附件',
  attachment: '题面/附件',
  '02-蜂群记录': '蜂群记录',
  swarm: '蜂群记录',
  '03-BTFly记录': 'BTFly 记录',
  btfly: 'BTFly 记录',
  '04-人工记录': '人工记录',
  note: '人工记录',
  '05-过程文件': '过程文件',
  artifact: '过程文件',
  '06-截图': '截图',
  screenshot: '截图',
  '07-回执': '回执',
  receipt: '回执',
  '08-录像索引': '录像索引/视频',
  video: '录像索引/视频',
  '09-用量': '用量',
  usage: '用量',
  '10-WP': 'WP 材料',
  report: 'WP 材料',
}
const missingLabel = (s: string) => MISSING_LABELS[s] ?? s

type CopyCheck = {
  id: string
  title: string
  requiredMissing: string[]
  advisory: string[]
  evidence: 'ok' | 'missing' | 'unknown'
}
// 全场副本缺项：必需缺项来自快照 unregistered（题面/附件、截图、回执、录像索引），
// 另列出提醒项（日志、记录、WP 正式稿）；缺失字段按未知处理，不伪造。
function copyCheckOf(t: Task): CopyCheck {
  const un = Array.isArray(t.unregistered) ? t.unregistered : null
  const requiredMissing = un === null ? [] : un.map(missingLabel)
  const origins = t.origins ?? {}
  const sum = (keys: string[]) => keys.reduce((n, k) => n + (typeof origins[k] === 'number' ? origins[k] : 0), 0)
  const wp = wpLayerOf(t.wp)
  const runs = typeof t.runs === 'number' ? t.runs : null
  const advisory: string[] = []
  if (runs === null) advisory.push('日志运行数缺失')
  else if (runs === 0) advisory.push('日志未关联')
  if (!wp.known) advisory.push('WP 分层标签缺失/未识别')
  else if (!wp.formal) advisory.push('缺队员正式稿（仅底稿）')
  if (sum(['02-蜂群记录', 'swarm', '03-BTFly记录', 'btfly', '04-人工记录', 'note']) === 0) advisory.push('未见解题/人工记录')
  if (sum(['01-题面与附件', 'attachment']) === 0 && !requiredMissing.includes('题面/附件')) advisory.push('题面/附件未见登记')
  return {
    id: typeof t.task === 'string' ? t.task : '未知题号',
    title: typeof t.title === 'string' ? t.title : '',
    requiredMissing,
    advisory,
    evidence: un === null ? 'unknown' : un.length === 0 ? 'ok' : 'missing',
  }
}

function detectKind(raw: string): 'ctfd' | 'chunqiu' {
  const v = raw.trim()
  if (!v) return 'ctfd'
  if (CHUNQIU_HOST.test(v) || /[?&]k=[^&#\s]+/i.test(v)) return 'chunqiu'
  if (!isUrl(v)) return 'chunqiu'
  return 'ctfd'
}

function parseChunqiuLink(raw: string): {url?: string; key?: string} {
  const v = raw.trim()
  if (!v) return {}
  if (isUrl(v)) {
    let key = ''
    try {
      const u = new URL(v)
      key = u.searchParams.get('k') ?? ''
    } catch {
      const m = /[?&]k=([^&#\s]+)/i.exec(v)
      if (m) key = decodeURIComponent(m[1])
    }
    return {url: v, key: key || undefined}
  }
  return {key: v}
}

function credentialJsonOk(tok: string) {
  if (!tok.startsWith('{')) return false
  try {
    JSON.parse(tok)
    return true
  } catch {
    return false
  }
}

function defaultStartValue() {
  const d = new Date()
  const p = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}`
}

function emitGoto(page: 'tools' | 'settings' | 'archive' | 'usage', tab: string) {
  window.dispatchEvent(new CustomEvent('ccb-goto', {detail: {page, tab}}))
}

const badgeTone = (s?: string): 'ok' | 'pending' | 'bad' | 'muted' =>
  s === 'ok' ? 'ok' : s === 'bad' ? 'bad' : s === 'warn' ? 'pending' : 'muted'
const pillTone = (s?: string): 'ok' | 'warn' | 'bad' | 'idle' =>
  s === 'ok' ? 'ok' : s === 'bad' ? 'bad' : s === 'warn' ? 'warn' : 'idle'
const kpiClass = (s?: string) =>
  s === 'ok' ? 'plat-ok' : s === 'bad' ? 'plat-fail' : s === 'muted' ? 'plat-muted' : 'plat-warn'

export function PreparePanel({contest, disabled = false, notify, reload, onCreated}: PreparePanelProps) {
  const [overview, setOverview] = useState<PrepareOverview | null>(null)
  const [scaffoldInfo, setScaffoldInfo] = useState<PrepareScaffoldInfo | null>(null)
  const [loading, setLoading] = useState(false)
  const [busy, setBusy] = useState('')
  const [error, setError] = useState('')
  const [notice, setNotice] = useState('')
  const [platformError, setPlatformError] = useState('')
  const [pLink, setPLink] = useState('')
  const [pToken, setPToken] = useState('')
  const [createName, setCreateName] = useState('')
  const [createStart, setCreateStart] = useState(() => defaultStartValue())
  const [advancedOpen, setAdvancedOpen] = useState(false)
  const [snapTasks, setSnapTasks] = useState<Task[] | null>(null)
  const [snapError, setSnapError] = useState('')
  const [snapTick, setSnapTick] = useState(0)
  const alive = useRef(true)
  const lock = useRef('')
  const advRef = useRef<HTMLDetailsElement | null>(null)
  const contestId = contest?.id ?? ''

  const say = useCallback(
    (message: string) => {
      if (notify) notify(message)
    },
    [notify],
  )

  const fetchOverview = useCallback(async (): Promise<PrepareOverview> => {
    if (!contestId) throw new Error('请先选择赛事。')
    const v = await api<PrepareOverview>('prepare-overview', contestId)
    if (!v || typeof v !== 'object') throw new Error('后台未返回准备台状态')
    if (v.ok === false) throw new Error(v.error || '准备台状态读取失败')
    return v
  }, [contestId])

  useEffect(() => {
    alive.current = true
    return () => {
      alive.current = false
    }
  }, [])

  // 切换赛事：只读加载总览。交接目录由新建赛事/主动「一键准备」创建，打开页面不产生写入。
  useEffect(() => {
    let cancelled = false
    setOverview(null)
    setScaffoldInfo(null)
    setNotice('')
    setError('')
    setPlatformError('')
    setPLink('')
    setPToken('')
    setBusy('')
    setAdvancedOpen(false)
    setSnapTasks(null)
    setSnapError('')
    lock.current = ''
    if (!contestId) return
    const init = async () => {
      setLoading(true)
      try {
        const v = await fetchOverview()
        if (cancelled || !alive.current) return
        setOverview(v)
        setError('')
      } catch (e) {
        if (!cancelled && alive.current) setError(errText(e))
      } finally {
        if (!cancelled && alive.current) setLoading(false)
      }
    }
    void init()
    return () => {
      cancelled = true
    }
  }, [contestId, fetchOverview])

  // 只读读取题目快照，用于「全场副本缺项」与「WP 分层检查」；读取失败时显示错误，不伪造数据。
  useEffect(() => {
    let dead = false
    if (!contestId) {
      setSnapTasks(null)
      setSnapError('')
      return
    }
    api<Snapshot>('snapshot')
      .then((v) => {
        if (dead) return
        const rows = Array.isArray(v?.tasks) ? v.tasks.filter((t) => t.contest === contestId) : []
        setSnapTasks(rows)
        setSnapError('')
      })
      .catch((e) => {
        if (dead) return
        setSnapTasks(null)
        setSnapError(errText(e))
      })
    return () => {
      dead = true
    }
  }, [contestId, snapTick])

  async function refresh(silent = false) {
    if (disabled || !contestId || lock.current) return
    lock.current = 'refresh'
    if (!silent) setBusy('refresh')
    try {
      const v = await fetchOverview()
      if (!alive.current) return
      setOverview(v)
      setError('')
      setSnapTick((t) => t + 1)
    } catch (e) {
      const msg = errText(e)
      if (!alive.current) return
      setError(msg)
      if (!silent) say('刷新准备台失败：' + msg)
    } finally {
      lock.current = ''
      if (!silent && alive.current) setBusy('')
    }
  }

  async function runScaffold() {
    if (disabled || !contestId || lock.current) return
    lock.current = 'scaffold'
    setBusy('scaffold')
    setNotice('')
    try {
      const v = await api<PrepareScaffoldResult>('prepare-scaffold', contestId)
      if (!alive.current) return
      if (!v || typeof v !== 'object') throw new Error('后台未返回准备结果')
      if (v.ok === false) throw new Error(v.error || '准备失败')
      if (v.overview) setOverview(v.overview)
      setScaffoldInfo(v.scaffold ?? null)
      setError('')
      const sc = v.scaffold
      let msg = '已执行准备。'
      if (sc) {
        if (sc.dir_ok === false) msg = sc.dir_error || '交接目录不可用'
        else if (sc.config_written) msg = '已完成：交接目录就绪，并写入本场交接配置（自动值守默认关）。'
        else if (sc.config_note) msg = '已完成：' + sc.config_note
        else msg = '已完成交接目录检查。'
      }
      setNotice(msg)
      say(msg)
      try {
        await reload?.()
      } catch {
        /* 快照刷新失败不影响准备台状态 */
      }
    } catch (e) {
      const msg = errText(e)
      if (!alive.current) return
      setError('准备失败：' + msg)
      say('准备失败：' + msg)
    } finally {
      lock.current = ''
      if (alive.current) setBusy('')
    }
  }

  async function runPlatformCheck() {
    if (disabled || !contestId || lock.current) return
    lock.current = 'check'
    setBusy('check')
    try {
      const r = await api<PlatformCheckReply>('platform-check', JSON.stringify({contest: contestId}))
      if (!alive.current) return
      const msg = checkSummary(r)
      say(msg)
      setNotice(msg)
      try {
        setOverview(await fetchOverview())
        setError('')
      } catch {
        /* 忽略二次读取失败，保留提示 */
      }
    } catch (e) {
      const msg = errText(e)
      if (!alive.current) return
      setError('自检请求失败：' + msg)
      say('自检请求失败：' + msg)
    } finally {
      lock.current = ''
      if (alive.current) setBusy('')
    }
  }

  function checkSummary(r: PlatformCheckReply | null | undefined): string {
    if (!r || typeof r !== 'object') return '连通性自检未返回结果'
    const st = typeof r.status === 'string' ? r.status : ''
    if (st === 'unverified' || r.error_kind === 'unverified') {
      return r.message || '春秋平台待实机验证，暂不发起真实自检'
    }
    if (r.ok === true && st !== 'failed') return '连通性自检通过，自动同步可用'
    const why = r.message || r.error || (Array.isArray(r.missing) && r.missing.length ? `缺失项 ${r.missing.join('、')}` : '未通过')
    return `连通性自检未通过：${why}`
  }

  async function savePlatform() {
    if (disabled || !contestId || lock.current) return
    const link = pLink.trim()
    const tok = pToken.trim()
    const kind = detectKind(link)
    setPlatformError('')
    if (!link) {
      setPlatformError('请填写平台地址或春秋比赛链接。')
      return
    }
    const payload: Record<string, unknown> = {
      contest: contestId,
      kind,
      auto_sync: true,
      sync_interval_ms: 2000,
      apply_swarm: true,
    }
    if (kind === 'ctfd') {
      if (!isUrl(link)) {
        setPlatformError('平台地址需以 http:// 或 https:// 开头。')
        return
      }
      if (CHUNQIU_HOST.test(link)) {
        setPlatformError('该链接是春秋比赛链接，请改为粘贴春秋链接（自动识别）或平台的 CTFd 地址。')
        return
      }
      payload.base_url = link
    } else {
      if (isUrl(link)) {
        if (!CHUNQIU_HOST.test(link)) {
          setPlatformError('春秋比赛链接需为 match.ichunqiu.com 的链接（…/index?k=…），或仅填写比赛 k。')
          return
        }
        const parsed = parseChunqiuLink(link)
        if (!parsed.key) {
          setPlatformError('春秋比赛链接中缺少 k 参数。')
          return
        }
        payload.base_url = link
        payload.contest_url = link
        payload.contest_key = parsed.key
      } else {
        if (/\s/.test(link) || link.length > 256) {
          setPlatformError('比赛 k 格式不正确（不含空白，长度不超过 256）。')
          return
        }
        payload.contest_key = link
      }
      if (tok && !/^login:match_/.test(tok) && !credentialJsonOk(tok)) {
        setPlatformError('春秋登录凭据仅接受以 login:match_ 开头的值或整段 JSON（password 字段）。')
        return
      }
    }
    if (tok) payload.token = tok

    lock.current = 'platform'
    setBusy('platform')
    try {
      const saved = await api<PlatformSaveReply>('platform-save', JSON.stringify(payload))
      if (!alive.current) return
      if (!saved || typeof saved !== 'object') throw new Error('后台未返回保存结果')
      if (saved.ok === false) {
        const why = saved.error || saved.message || '后台返回失败'
        setPlatformError('保存失败：' + why)
        say('平台配置保存失败：' + why)
        return
      }
      setPLink('')
      setPToken('')
      let checkMsg = ''
      try {
        const r = await api<PlatformCheckReply>('platform-check', JSON.stringify({contest: contestId}))
        checkMsg = '；' + checkSummary(r)
      } catch (e) {
        checkMsg = '；连通性自检请求失败：' + errText(e)
      }
      try {
        setOverview(await fetchOverview())
        setError('')
      } catch {
        /* 保存已成功，读取总览失败由错误横幅兜底 */
      }
      const warnText = Array.isArray(saved.warnings) && saved.warnings.length ? `（有 ${saved.warnings.length} 条提示）` : ''
      const msg = '平台配置已保存' + warnText + checkMsg
      setNotice(msg)
      say(msg)
      try {
        await reload?.()
      } catch {
        /* 快照刷新失败不影响保存结果 */
      }
    } catch (e) {
      const msg = errText(e)
      if (!alive.current) return
      setPlatformError('保存失败：' + msg)
      say('平台配置保存失败：' + msg)
    } finally {
      lock.current = ''
      if (alive.current) setBusy('')
    }
  }

  async function createContest() {
    if (disabled || lock.current) return
    const name = createName.trim()
    if (!name) {
      setError('请填写赛事名称。')
      return
    }
    let startMs = 0
    if (createStart) {
      const t = new Date(createStart).getTime()
      if (Number.isFinite(t) && t > 0) startMs = t
    }
    lock.current = 'create'
    setBusy('create')
    setError('')
    setNotice('')
    try {
      const v = await api<PrepareCreateResult>('prepare-contest-create', name, String(startMs))
      if (!alive.current) return
      if (!v || typeof v !== 'object') throw new Error('后台未返回建赛结果')
      if (v.ok === false) throw new Error(v.error || '建赛失败')
      const cid = typeof v.contest === 'string' ? v.contest : ''
      const msg = `已创建赛事：${v.name ?? name}${cid ? `（${cid}）` : ''}，交接目录已自动准备。`
      setNotice(msg)
      say(msg)
      setCreateName('')
      setCreateStart(defaultStartValue())
      if (v.overview) {
        setOverview(v.overview)
        setScaffoldInfo(v.scaffold ?? null)
      }
      if (cid && onCreated) onCreated(cid)
      else {
        try {
          await reload?.()
        } catch {
          /* 忽略快照刷新失败 */
        }
      }
    } catch (e) {
      const msg = errText(e)
      if (!alive.current) return
      setError('建赛失败：' + msg)
      say('建赛失败：' + msg)
    } finally {
      lock.current = ''
      if (alive.current) setBusy('')
    }
  }

  async function runIssueAction(action: string) {
    if (disabled || lock.current) return
    if (action === 'go-platform') {
      emitGoto('tools', 'platform')
      return
    }
    if (action === 'go-models') {
      emitGoto('settings', 'models')
      return
    }
    if (action === 'go-handoff') {
      emitGoto('tools', 'handoff')
      return
    }
    if (action === 'retry-check') {
      await runPlatformCheck()
      return
    }
    if (action === 'create-handoff') {
      await runScaffold()
    }
  }

  // 高级设置默认收起；首屏「填写平台地址与凭据」只负责展开并定位，表单仍复用原 id 与事件。
  function openAdvanced() {
    setAdvancedOpen(true)
    window.setTimeout(() => advRef.current?.scrollIntoView({block: 'nearest'}), 0)
  }

  const f = overview?.fields
  const platform: PreparePlatformField = f?.platform ?? {}
  const model: PrepareModelField = f?.model ?? {}
  const handoff: PrepareHandoffField = f?.handoff ?? {}
  const dirs = overview?.dirs ?? {}
  const issues = Array.isArray(overview?.issues) ? overview!.issues : []
  const statusKey = overview?.status ?? ''
  const statusTone = statusKey === 'ready' ? 'ok' : statusKey === 'blocked' ? 'bad' : statusKey === 'needs_attention' ? 'pending' : 'muted'
  const statusLabel =
    statusKey === 'ready'
      ? '已就绪'
      : statusKey === 'blocked'
        ? '已阻塞 · 需处理'
        : statusKey === 'needs_attention'
          ? `待处理 ${issues.length} 项`
          : ''
  const startedMs = typeof f?.start?.value_ms === 'number' ? f.start.value_ms : null
  const handoffPath = handoff.path || handoff.bridge || dirs.handoff || ''
  const defaultHandoff = handoff.default_bridge || dirs.handoff || ''
  const inputKind = detectKind(pLink)
  const anyBusy = !!busy
  const handoffState = handoff.state ?? 'warn'
  const contestTasks = (snapTasks ?? []).filter((t) => t.contest === contestId)
  const taskChecks = contestTasks.map((t) => ({task: t, check: copyCheckOf(t), wp: wpLayerOf(t.wp)}))
  const evidenceOk = taskChecks.filter((x) => x.check.evidence === 'ok').length
  const evidenceUnknown = taskChecks.filter((x) => x.check.evidence === 'unknown').length
  const wpKnown = taskChecks.filter((x) => x.wp.known)
  const wpDraftOk = wpKnown.filter((x) => x.wp.draftOk).length
  const wpDraftStale = wpKnown.length - wpDraftOk
  const wpFormalCount = wpKnown.filter((x) => x.wp.formal).length
  const wpUnknown = taskChecks.length - wpKnown.length
  const wpFormalTasks = wpKnown.filter((x) => x.wp.formal)
  const wpStaleTasks = wpKnown.filter((x) => !x.wp.draftOk)

  return (
    <section className="plat-panel prep-panel" aria-label="赛事准备台" aria-busy={!!busy || loading}>
      <header className="plat-head">
        <div>
          <h2>赛事准备台</h2>
          <small>
            {contest
              ? `${contest.name} · ${contest.id}　只需一次填写赛事名、平台与模型；交接目录与默认计划自动生成，问题同页收口`
              : '新建赛事只填名称（开始时间默认可改），其余自动生成；创建后直接进入准备台'}
          </small>
        </div>
        <div className="ctl-row prep-head-actions">
          {overview && statusLabel && (
            <span className={'plat-gate-badge ' + statusTone} role="status">
              {statusLabel}
            </span>
          )}
          {contest && (
            <button
              type="button"
              className="plat-refresh"
              disabled={disabled || anyBusy || loading}
              onClick={() => void refresh()}
              aria-label="刷新准备台状态"
              title="刷新准备台状态"
            >
              <RefreshCw className={loading || busy === 'refresh' ? 'ctl-spin' : ''} />
              {loading ? '读取中…' : '刷新状态'}
            </button>
          )}
        </div>
      </header>

      {error && (
        <div className="plat-banner" role="alert">
          <span>{error}</span>
          <button type="button" disabled={loading || !!busy} onClick={() => void refresh()}>
            重试
          </button>
        </div>
      )}
      {notice && (
        <p className="plat-msg ok" role="status">
          {notice}
        </p>
      )}

      {!contest && (
        <div className="plat-card">
          <div className="plat-card-head">
            <h3>新建赛事（只填名称）</h3>
            <span className="plat-tag">自动脚手架</span>
          </div>
          <div className="prep-form-grid">
            <label htmlFor="prep-create-name">
              赛事名称（必填）
              <input
                id="prep-create-name"
                type="text"
                value={createName}
                disabled={disabled || busy === 'create'}
                maxLength={120}
                placeholder="例如：2026-长城杯-模拟赛"
                autoComplete="off"
                onChange={(e) => setCreateName(e.target.value)}
              />
            </label>
            <label htmlFor="prep-create-start">
              开始时间（默认为当前时间，可改）
              <input
                id="prep-create-start"
                type="datetime-local"
                value={createStart}
                disabled={disabled || busy === 'create'}
                onChange={(e) => setCreateStart(e.target.value)}
              />
            </label>
          </div>
          <div className="ctl-row">
            <button type="button" className="primary" disabled={disabled || anyBusy} onClick={() => void createContest()}>
              {busy === 'create' ? (
                <>
                  <RefreshCw className="ctl-spin" />
                  正在创建…
                </>
              ) : (
                <>
                  <Plus />
                  创建并进入准备台
                </>
              )}
            </button>
            <small className="plat-hint">
              提交后自动：生成赛事编号 → 创建交接目录（含 inbox/outbox）→ 写入默认交接配置 → 预检查平台与模型。
            </small>
          </div>
        </div>
      )}

      {contest && !overview && loading && (
        <p className="plat-emptyline" role="status">
          正在读取准备台状态…
        </p>
      )}

      {contest && overview && (
        <>
          <section className="prep-section" aria-label="需要你填与确认">
            <h3 className="prep-h3">需要你填 / 确认</h3>
            <div className="prep-cards">
              <div className="plat-card">
                <div className="plat-card-head">
                  <h3>赛事信息</h3>
                  <span className={'plat-tag ' + (f?.name?.state === 'ok' ? '' : 'warn')}>
                    {f?.name?.state === 'ok' ? '已确认' : '请确认'}
                  </span>
                </div>
                <div className="plat-kv prep-kv">
                  <div>
                    <span>赛事编号（自动）</span>
                    <b>{f?.contest?.value || contest.id}</b>
                  </div>
                  <div>
                    <span>赛事名称</span>
                    <b>{f?.name?.value || contest.name}</b>
                  </div>
                  <div>
                    <span>开始时间</span>
                    <b title={startedMs ? time(startedMs) : ''}>{startedMs ? time(startedMs) : '未设置'}</b>
                  </div>
                  <div>
                    <span>比赛计划</span>
                    <b>默认生成 · 高级可改</b>
                  </div>
                </div>
              </div>

              <div className="plat-card">
                <div className="plat-card-head">
                  <h3>平台连接</h3>
                  <span className={'plat-tag ' + (platform.configured ? '' : 'muted')}>{platform.kind_label || '未配置'}</span>
                </div>
                {platform.configured ? (
                  <>
                    <div className="plat-kv prep-kv">
                      <div>
                        <span>连接</span>
                        <b className={kpiClass(platform.state)}>{platform.summary || platform.gate_label || '已配置'}</b>
                      </div>
                      <div>
                        <span>连通性门禁</span>
                        <b className={kpiClass(platform.state)}>{platform.gate_label || '待自检'}</b>
                      </div>
                      <div>
                        <span>{platform.kind === 'chunqiu' ? '登录凭据' : 'API Token'}</span>
                        <b className={platform.token_saved ? 'plat-ok' : 'plat-warn'}>
                          {platform.token_label || (platform.token_saved ? '已保存（不回显）' : '未保存')}
                        </b>
                      </div>
                      {platform.base_url && (
                        <div>
                          <span>平台地址</span>
                          <b title={platform.base_url}>{platform.base_url}</b>
                        </div>
                      )}
                      {typeof platform.last_sync_ms === 'number' && platform.last_sync_ms > 0 && (
                        <div>
                          <span>最近同步</span>
                          <b>{time(platform.last_sync_ms)}</b>
                        </div>
                      )}
                      {platform.gate_message && platform.state !== 'ok' && (
                        <div className="plat-kv-wide">
                          <span>最近错误</span>
                          <b className="plat-fail">{platform.gate_message}</b>
                        </div>
                      )}
                    </div>
                    <div className="ctl-row">
                      <button type="button" disabled={disabled || anyBusy} onClick={() => emitGoto('tools', 'platform')}>
                        <ExternalLink />
                        去平台设置
                      </button>
                      <button type="button" disabled={disabled || anyBusy} onClick={() => void runPlatformCheck()}>
                        {busy === 'check' ? (
                          <>
                            <RefreshCw className="ctl-spin" />
                            自检中…
                          </>
                        ) : (
                          '运行连通性自检'
                        )}
                      </button>
                    </div>
                    <p className="plat-hint">
                      已有平台配置则自动复用（不再重复输入地址与令牌）；更换或清除凭据请到「平台与派发」。
                    </p>
                  </>
                ) : (
                  <>
                    <p className="plat-hint">
                      尚未绑定平台。展开下方「高级设置 → 平台手动绑定」可填写平台地址或春秋比赛链接与 Token；也可到「平台与派发」统一配置与自检。
                    </p>
                    <div className="ctl-row">
                      <button type="button" className="primary" disabled={disabled || anyBusy} onClick={openAdvanced}>
                        <KeyRound />
                        填写平台地址与凭据
                      </button>
                      <button type="button" disabled={disabled || anyBusy} onClick={() => emitGoto('tools', 'platform')}>
                        <ExternalLink />
                        去平台设置
                      </button>
                    </div>
                  </>
                )}
              </div>

              <div className="plat-card">
                <div className="plat-card-head">
                  <h3>模型接入</h3>
                  <span className={'plat-tag ' + (model.configured ? '' : 'warn')}>{model.configured ? '已就绪' : '未配置'}</span>
                </div>
                <div className="plat-kv prep-kv">
                  <div>
                    <span>模型接口</span>
                    <b className={model.configured ? 'plat-ok' : 'plat-warn'}>{model.summary || '未配置'}</b>
                  </div>
                  <div>
                    <span>API Key</span>
                    <b className={model.key_saved ? 'plat-ok' : 'plat-warn'}>
                      {model.key_saved
                        ? `已保存（不回显）· ${model.interfaces_with_key ?? 0} 个接口`
                        : '未保存'}
                    </b>
                  </div>
                  <div>
                    <span>角色绑定</span>
                    <b className={(model.apps_bound ?? 0) >= 3 ? 'plat-ok' : 'plat-warn'}>
                      {model.apps_bound ?? 0}/3（蜂群 / BTFLy / 中控台）
                    </b>
                  </div>
                </div>
                <div className="ctl-row">
                  <button type="button" disabled={disabled || anyBusy} onClick={() => emitGoto('settings', 'models')}>
                    <ExternalLink />
                    去模型中心
                  </button>
                  <small className="plat-hint">已有模型接口与 Key 自动复用，不需要再填；缺 Key 时到模型中心一次保存。</small>
                </div>
              </div>
            </div>
          </section>

          <section className="prep-section" aria-label="已自动完成的项">
            <div className="ctl-head prep-sec-head">
              <div>
                <h2>已自动完成</h2>
                <span className="ctl-updated">只读状态 · 必要时重试</span>
              </div>
              <div className="ctl-row">
                <button type="button" className="primary" disabled={disabled || anyBusy} onClick={() => void runScaffold()}>
                  {busy === 'scaffold' ? (
                    <>
                      <RefreshCw className="ctl-spin" />
                      正在准备…
                    </>
                  ) : (
                    <>
                      <Wrench />
                      一键准备
                    </>
                  )}
                </button>
              </div>
            </div>

            <div className="ctl-pills prep-pills">
              <div className={'ctl-pill ' + pillTone(f?.contest?.state === 'bad' ? 'bad' : 'ok')}>
                <span className="ctl-dot" />
                <b>赛事编号</b>
                <span className="ctl-chip">自动生成</span>
                <span className="ctl-detail">{f?.contest?.value || contest.id}</span>
              </div>
              <div className={'ctl-pill ' + pillTone(handoffState)}>
                <span className="ctl-dot" />
                <b>交接目录</b>
                <span className="ctl-chip">{handoff.configured ? (handoffState === 'ok' ? '已就绪' : '缺失') : '未配置'}</span>
                <span className="ctl-detail" title={handoffPath}>
                  {handoffPath || handoff.summary || '尚未创建'}
                </span>
              </div>
              <div className={'ctl-pill ' + pillTone(platform.state)}>
                <span className="ctl-dot" />
                <b>平台复用</b>
                <span className="ctl-chip">{platform.gate_label || platform.summary || '未配置'}</span>
                <span className="ctl-detail" title={platform.summary}>
                  {platform.summary || platform.gate_label || '未配置'}
                </span>
              </div>
              <div className={'ctl-pill ' + pillTone(model.state)}>
                <span className="ctl-dot" />
                <b>模型接口</b>
                <span className="ctl-chip">{model.configured ? '已就绪' : '未配置'}</span>
                <span className="ctl-detail" title={model.summary}>
                  {model.summary || '未配置'}
                </span>
              </div>
            </div>
          </section>

          <section className="prep-section" aria-label="现在要处理的问题">
            <div className="ctl-head prep-sec-head">
              <div>
                <h2>现在要处理的问题</h2>
                <span className="ctl-updated">{issues.length ? `共 ${issues.length} 项 · 解决后自动消失` : '全部就绪'}</span>
              </div>
            </div>
            {issues.length === 0 ? (
              <div className="plat-card prep-allgood">
                <ShieldCheck />
                <span>全部就绪：没有需要处理的问题。</span>
              </div>
            ) : (
              <ul className="prep-issues">
                {issues.map((it, i) => {
                  const sev = it.severity === 'error' ? 'error' : 'warn'
                  const canAct = typeof it.action === 'string' && ACTIONS.includes(it.action)
                  const label =
                    busy === 'check' && it.action === 'retry-check'
                      ? '自检中…'
                      : busy === 'scaffold' && it.action === 'create-handoff'
                        ? '准备中…'
                        : it.action_label || '处理'
                  return (
                    <li key={(it.id || 'issue') + ':' + i} className={'prep-issue ' + sev}>
                      <span className={'prep-sev ' + sev}>{sev === 'error' ? '需处理' : '提醒'}</span>
                      <div className="prep-issue-body">
                        <b>{it.title || '待处理问题'}</b>
                        <p>{it.why || ''}</p>
                      </div>
                      {canAct && (
                        <button
                          type="button"
                          className={sev === 'error' ? 'primary' : undefined}
                          disabled={disabled || anyBusy}
                          onClick={() => void runIssueAction(it.action)}
                        >
                          {label}
                        </button>
                      )}
                    </li>
                  )
                })}
              </ul>
            )}
          </section>

          <section className="prep-section" aria-label="全场副本缺项">
            <div className="ctl-head prep-sec-head">
              <div>
                <h2>全场副本缺项</h2>
                <span className="ctl-updated">可展开查看每题具体缺项 · 「可导出」与「证据齐全」分开显示</span>
              </div>
            </div>
            {snapError && (
              <p className="plat-error" role="alert">
                无法读取题目快照：{snapError}
              </p>
            )}
            {!snapError && snapTasks === null && (
              <p className="plat-emptyline" role="status">
                正在读取题目快照…
              </p>
            )}
            {!snapError && snapTasks !== null && (
              <>
                <div className="dlv-grid">
                  <div className="dlv-card">
                    <small>全场副本导出前置</small>
                    <b className={taskChecks.length ? 'plat-ok' : 'plat-warn'}>
                      {taskChecks.length ? `可导出（${taskChecks.length} 题）` : '暂无可导出题目'}
                    </b>
                    <span className="hint">只表示可以生成全场副本包；导出是否成功以实际导出结果为准，与证据是否齐全分开判断。</span>
                  </div>
                  <div className="dlv-card">
                    <small>证据齐全（题面/附件 · 截图 · 回执 · 录像索引）</small>
                    <b className={taskChecks.length && evidenceOk === taskChecks.length ? 'plat-ok' : 'plat-warn'}>
                      {taskChecks.length ? `${evidenceOk} / ${taskChecks.length} 题` : '无数据'}
                    </b>
                    <span className="hint">
                      四类必需材料均已登记才算齐全
                      {evidenceUnknown ? `；另有 ${evidenceUnknown} 题快照字段缺失，按未知处理` : ''}。
                    </span>
                  </div>
                </div>
                {taskChecks.length === 0 ? (
                  <p className="hint">本场尚无题目，无法检查全场副本缺项。</p>
                ) : (
                  <details className="dlv-details" data-testid="contest-copy-missing">
                    <summary>
                      具体缺项（{taskChecks.filter((x) => x.check.evidence !== 'ok').length} 题缺项/未知，点击展开逐题查看）
                    </summary>
                    <ul className="dlv-tasklist">
                      {taskChecks.map(({task: t, check: c}) => (
                        <li key={c.id}>
                          <details className="dlv-task">
                            <summary>
                              <b>{c.id}</b>　{c.title}　
                              <span
                                className={
                                  'dlv-badge ' + (c.evidence === 'ok' ? 'ok' : c.evidence === 'unknown' ? 'unknown' : 'missing')
                                }
                              >
                                {c.evidence === 'ok'
                                  ? '证据齐全'
                                  : c.evidence === 'unknown'
                                    ? '未知'
                                    : `缺 ${c.requiredMissing.length} 类`}
                              </span>
                            </summary>
                            {c.evidence === 'ok' && c.requiredMissing.length === 0 ? (
                              <p className="dlv-ok">必需材料齐全：题面/附件、截图、回执、录像索引均已登记。</p>
                            ) : c.evidence === 'unknown' ? (
                              <p className="dlv-advisory">快照未提供未登记类别（unregistered）字段，按未知处理，不推断为齐全。</p>
                            ) : (
                              <ul className="dlv-list">
                                {c.requiredMissing.map((m) => (
                                  <li key={m} className="dlv-item">
                                    <span className="dlv-badge missing">缺</span>
                                    <span>缺{m}</span>
                                  </li>
                                ))}
                              </ul>
                            )}
                            {c.advisory.length > 0 && (
                              <p className="dlv-advisory">提醒（不计入必需缺项）：{c.advisory.join('；')}</p>
                            )}
                          </details>
                        </li>
                      ))}
                    </ul>
                  </details>
                )}
              </>
            )}
          </section>

          <section className="prep-section" aria-label="WP 分层检查">
            <div className="ctl-head prep-sec-head">
              <div>
                <h2>WP 分层检查</h2>
                <span className="ctl-updated">底稿 / 队员正式稿 / 已核验稿分开计数 · 不覆盖手写稿</span>
              </div>
            </div>
            {snapError ? (
              <p className="hint">题目快照读取失败，暂无法统计 WP 分层（不伪造计数）。</p>
            ) : snapTasks === null ? (
              <p className="plat-emptyline" role="status">
                正在读取题目快照…
              </p>
            ) : taskChecks.length === 0 ? (
              <p className="hint">本场尚无题目，无法统计 WP 分层。</p>
            ) : (
              <div className="dlv-grid">
                <div className="dlv-card">
                  <small>底稿（10-WP/WP材料底稿.md）</small>
                  <b>{wpKnown.length ? `可用 ${wpDraftOk} · 待核 ${wpDraftStale}` : '无数据'}</b>
                  <span className="hint">可用＝底稿与当前清单一致；待核＝底稿未同步或缺失。</span>
                </div>
                <div className="dlv-card">
                  <small>队员正式稿（10-WP/WP正式版.md）</small>
                  <b>{wpKnown.length ? `有 ${wpFormalCount} 题 · 无 ${wpKnown.length - wpFormalCount} 题` : '无数据'}</b>
                  <span className="hint">手写正式稿只读保留；AI 只在正式稿不存在时生成，底稿更新另存底稿历史，不覆盖手写稿。</span>
                </div>
                <div className="dlv-card">
                  <small>已核验稿</small>
                  <b className="dlv-muted">无数据</b>
                  <span className="hint">当前快照未提供已核验稿字段，不推测、不伪造计数；如需核对请人工检查正式稿内容。</span>
                </div>
              </div>
            )}
            {!snapError && snapTasks !== null && wpUnknown > 0 && (
              <p className="dlv-advisory">
                WP 标签未识别/缺失 {wpUnknown} 题（未计入底稿与正式稿计数）：
                {taskChecks
                  .filter((x) => !x.wp.known)
                  .map((x) => x.check.id)
                  .join('、')}
              </p>
            )}
            {!snapError && snapTasks !== null && (wpFormalTasks.length > 0 || wpStaleTasks.length > 0) && (
              <details className="dlv-details">
                <summary>
                  分层明细（有正式稿 {wpFormalTasks.length} 题 · 底稿待核 {wpStaleTasks.length} 题）
                </summary>
                <ul className="dlv-list">
                  {taskChecks
                    .filter((x) => x.wp.known)
                    .map(({task: t, check: c}) => (
                      <li key={c.id} className="dlv-item">
                        <b>{c.id}</b>
                        <span>{typeof t.wp === 'string' ? t.wp : '—'}</span>
                      </li>
                    ))}
                </ul>
              </details>
            )}
          </section>

          <details
            ref={advRef}
            className="prep-adv"
            open={advancedOpen}
            onToggle={(e) => setAdvancedOpen(e.currentTarget.open)}
          >
            <summary>
              <b>高级设置</b>
              <small>平台手动绑定 · 交接目录 · 手动登记入口 · 相关设置</small>
            </summary>
            <div className="prep-adv-body">
              <p className="plat-hint">
                日常办赛只需处理上方三项；以下为低频与手工入口，原有能力保持不变。
              </p>

              {!platform.configured && (
                <div className="prep-adv-block" data-testid="prep-adv-platform">
                  <div className="plat-card-head">
                    <h3>平台手动绑定</h3>
                    <span className="plat-tag muted">手工填写 · 自动识别平台类型</span>
                  </div>
                  <div className="prep-form-grid">
                    <label htmlFor="prep-platform-link" className="prep-span2">
                      平台地址或春秋比赛链接（自动识别平台类型）
                      <input
                        id="prep-platform-link"
                        type="text"
                        inputMode="url"
                        value={pLink}
                        disabled={disabled || busy === 'platform'}
                        placeholder="http://127.0.0.1:8099 或 https://match.ichunqiu.com/index?k=…"
                        maxLength={512}
                        autoComplete="off"
                        spellCheck={false}
                        onChange={(e) => setPLink(e.target.value)}
                      />
                    </label>
                    <label htmlFor="prep-platform-token" className="prep-span2">
                      {inputKind === 'chunqiu' ? '登录凭据（login:match_… 或整段 JSON）' : 'API Token（只写不回显）'}
                      <input
                        id="prep-platform-token"
                        type="password"
                        value={pToken}
                        disabled={disabled || busy === 'platform'}
                        placeholder={platform.token_saved ? '已保存，留空沿用' : '粘贴 Token / 登录凭据（只保存，不显示）'}
                        maxLength={2048}
                        autoComplete="new-password"
                        spellCheck={false}
                        onChange={(e) => setPToken(e.target.value)}
                      />
                    </label>
                  </div>
                  <div className="ctl-row">
                    <button type="button" className="primary" disabled={disabled || anyBusy} onClick={() => void savePlatform()}>
                      {busy === 'platform' ? (
                        <>
                          <RefreshCw className="ctl-spin" />
                          保存并自检…
                        </>
                      ) : (
                        <>
                          <KeyRound />
                          保存并自检
                        </>
                      )}
                    </button>
                  </div>
                  {platformError && (
                    <p className="plat-error" role="alert">
                      {platformError}
                    </p>
                  )}
                  <p className="plat-hint">
                    保存后自动执行连通性自检；自检通过前自动同步与提交保持暂停。令牌用 DPAPI 保存，界面只显示已保存/未保存。
                  </p>
                </div>
              )}

              <div className="prep-adv-block" data-testid="prep-adv-handoff">
                <div className="plat-card-head">
                  <h3>交接目录与重建</h3>
                  <span className={'plat-tag ' + (handoff.customized ? 'warn' : '')}>
                    {handoff.customized ? '自定义目录（保留原样）' : '默认目录 · 自动创建'}
                  </span>
                </div>
                <p className="plat-dir">{handoffPath || defaultHandoff || '—'}</p>
                <div className="prep-flags">
                  <span className={'prep-flag ' + (handoff.exists ? 'ok' : 'bad')}>目录{handoff.exists ? '存在' : '缺失'}</span>
                  <span className={'prep-flag ' + (handoff.inbox ? 'ok' : 'bad')}>inbox/{handoff.inbox ? '就绪' : '缺失'}</span>
                  <span className={'prep-flag ' + (handoff.outbox ? 'ok' : 'bad')}>outbox/{handoff.outbox ? '就绪' : '缺失'}</span>
                  <span className={'prep-flag ' + (handoff.configured ? 'ok' : 'warn')}>
                    交接配置{handoff.configured ? '已写入' : '未写入'}
                  </span>
                  <span className="prep-flag">自动值守：{handoff.auto ? '已开启' : '默认关'}</span>
                </div>
                {scaffoldInfo?.config_note && <p className="plat-hint">最近一次准备：{scaffoldInfo.config_note}</p>}
                <p className="plat-hint">
                  默认交接目录：<span className="prep-mono">{defaultHandoff || '—'}</span>
                  。旧赛事自定义交接目录保留原样、不移动已有文件；目录被删会在打开准备台或「创建交接目录」时自动补建。
                </p>
                <div className="ctl-row">
                  <button type="button" disabled={disabled || anyBusy || handoffState === 'ok'} onClick={() => void runScaffold()}>
                    <FolderPlus />
                    创建交接目录
                  </button>
                </div>
              </div>

              <div className="prep-adv-block" data-testid="prep-adv-manual">
                <div className="plat-card-head">
                  <h3>手动登记入口</h3>
                  <span className="plat-tag muted">低频 · 各页保留</span>
                </div>
                <p className="plat-hint">
                  手工录题/复核/回执/用量/工具自报在「题目档案」与题目详情；钱包/配额/接口档案在「用量与费用」；材料在「比赛工具」对应子栏。
                </p>
                <div className="plat-links">
                  <button type="button" onClick={() => emitGoto('archive', 'all')}>
                    题目档案 · 手工登记
                  </button>
                  <button type="button" onClick={() => emitGoto('usage', 'wallet')}>
                    用量与费用 · 钱包/接口档案
                  </button>
                  <button type="button" onClick={() => emitGoto('tools', 'materials')}>
                    比赛工具 · 材料与导出
                  </button>
                </div>
              </div>

              <div className="prep-adv-block">
                <div className="plat-card-head">
                  <h3>相关设置</h3>
                </div>
                <div className="plat-links">
                  <span>相关设置：</span>
                  <button type="button" onClick={() => emitGoto('tools', 'platform')}>
                    比赛工具 → 平台与派发
                  </button>
                  <button type="button" onClick={() => emitGoto('settings', 'models')}>
                    设置 → 模型中心
                  </button>
                  <button type="button" onClick={() => emitGoto('tools', 'handoff')}>
                    比赛工具 → 交接与提交网关
                  </button>
                </div>
              </div>
            </div>
          </details>
        </>
      )}
    </section>
  )
}

export default PreparePanel
