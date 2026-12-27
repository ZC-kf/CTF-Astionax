// 解题协作（31 号文档 §4.12 / V-P0-14）。
//
// 独立组件，供主控后续接入顶级页面「解题协作」；本文件不改动现有页面。
// 约定的 archive ops：
//   collab-pool   <contest>                                  → CollabPool（候选池；active_task + entries + solved_recent）
//   collab-sync   <contest>                                  → CollabPool（先同步再返回候选池）
//   collab-human  <contest> <task_id> <'take'|'release'>     → 更新后的 pool/entry
//   collab-claim  <contest> <task_id> <flag> <'manual'>      → {result, message, flag_result?, receipt?, pool?}
//   collab-prompt <contest> <task_id>                        → {prompt, prompt_version, prompt_sha256, archive_dir, package_name, task}
//   collab-package<contest> <task_id> <dest>                 → {path, bytes, sha256, prompt_version, manifest?}
//
// 安全：flag 只在内存状态中，不写 console / localStorage；通过后清空输入。
import {useCallback, useEffect, useMemo, useRef, useState} from 'react'
import {CheckCircle2, Copy, Download, Paperclip, RefreshCw, RotateCcw, Send, UserCheck} from 'lucide-react'
import {api, time, type Contest} from './archive'
import {writeClipboard} from './clipboard'
import './control.css'
import './collab.css'

export type CollabEntry = {
  task_id: string
  title?: string
  difficulty?: string
  score?: number | string
  source?: string
  priority?: number
  status?: string
  attempts?: number
  enqueued_ms?: number | null
  started_ms?: number | null
  finished_ms?: number | null
  last_flag_result?: string | null
  prompt_version?: number | string
  archive_dir?: string
  assigned_to?: string
}

export type CollabPool = {
  ok?: boolean
  error?: string
  contest?: string
  updated_ms?: number
  active_task?: unknown
  active_tasks?: unknown[]
  capacity?: number
  entries?: CollabEntry[]
  solved_recent?: CollabEntry[]
}

export type CollabTask = {
  task_id?: string
  id?: string
  task?: string
  title?: string
  name?: string
  category?: string
  score?: number | string
  difficulty?: string
  description?: string
  desc?: string
  content?: string
  statement?: string
  body?: string
  text?: string
  summary?: string
  attachments?: unknown
  files?: unknown
  materials?: unknown
  attachment_names?: unknown
  [key: string]: unknown
}

export type CollabPromptReply = {
  ok?: boolean
  error?: string
  prompt?: string
  prompt_version?: number | string
  prompt_sha256?: string
  archive_dir?: string
  package_name?: string
  task?: CollabTask | null
}

export type CollabPackageReply = {
  ok?: boolean
  error?: string
  message?: string
  path?: string
  bytes?: number
  sha256?: string
  prompt_version?: number | string
  manifest?: unknown
}

export type CollabClaimReply = {
  ok?: boolean
  error?: string
  result?: string
  message?: string
  flag_result?: unknown
  receipt?: unknown
  pool?: CollabPool
}

export type CollabHumanReply = {
  ok?: boolean
  error?: string
  message?: string
  pool?: CollabPool
  entry?: CollabEntry
  entries?: CollabEntry[]
  solved_recent?: CollabEntry[]
}

export type CollabPageProps = {
  contest?: Contest
  disabled?: boolean
  notify?: (message: string) => void
  run?: (fn: () => Promise<void>) => Promise<void>
  reload?: () => Promise<void> | void
}

type PoolState = {contestId: string; data: CollabPool}
type ClaimFeedback = {tone: 'ok' | 'bad' | 'warn'; title: string; detail?: string}
type PageNotice = {title: string; detail?: string}
type PackageInfo = {path: string; bytes: number | null; sha256: string; prompt_version: number | string | null}
type AttachmentRow = {name: string; size: number | null}

const errText = (e: unknown) => (e instanceof Error ? e.message : String(e ?? '未知错误'))
const asStr = (v: unknown): string =>
  typeof v === 'string' ? v : typeof v === 'number' || typeof v === 'boolean' ? String(v) : ''
const asNum = (v: unknown): number | null => {
  if (typeof v === 'number' && Number.isFinite(v)) return v
  if (typeof v === 'string' && v.trim() !== '') {
    const n = Number(v)
    if (Number.isFinite(n)) return n
  }
  return null
}

const GROUP_ORDER: {key: string; label: string}[] = [
  {key: 'active', label: '进行中'},
  {key: 'human_working', label: '人工处理中'},
  {key: 'queued', label: '排队中'},
  {key: 'returned', label: '已返回'},
]

function statusLabel(s?: string): string {
  switch (s) {
    case 'queued':
      return '排队中'
    case 'active':
      return '进行中'
    case 'human_working':
      return '人工处理中'
    case 'returned':
      return '已返回'
    case 'solved':
      return '已解决'
    case 'removed':
      return '已移出'
    default:
      return s || '未知'
  }
}

function statusTone(s?: string): string {
  switch (s) {
    case 'active':
    case 'solved':
      return 'ok'
    case 'human_working':
      return 'accent'
    case 'returned':
      return 'warn'
    default:
      return ''
  }
}

function sourceLabel(s?: string): string {
  switch (s) {
    case 'hard_start':
      return '开局困难'
    case 'swarm_unsolved':
      return '蜂群未解'
    case 'medium_unsolved':
      return '中等未解'
    case 'manual':
      return '手动'
    default:
      return s || '未知来源'
  }
}

function diffTone(d?: string): string {
  switch (d) {
    case '简单':
      return 'easy'
    case '中等':
      return 'mid'
    case '困难':
      return 'hard'
    default:
      return ''
  }
}

function flagResultLabel(v?: string | null): string {
  if (!v) return '—'
  const s = String(v).trim()
  if (!s) return '—'
  switch (s.toLowerCase()) {
    case 'correct':
      return '通过'
    case 'incorrect':
    case 'wrong':
      return '不通过'
    case 'duplicate':
      return '重复提交'
    case 'already_solved':
      return '平台已解'
    case 'unknown':
      return '结果未知'
    case 'error':
      return '提交失败'
    case 'submitting':
      return '提交中'
    default:
      return s
  }
}

function flagResultText(v: unknown): string {
  if (typeof v === 'string') return v
  if (v && typeof v === 'object') {
    const o = v as Record<string, unknown>
    return asStr(o.message) || asStr(o.detail) || asStr(o.result) || asStr(o.status)
  }
  return ''
}

function activeTaskId(v: unknown): string {
  if (typeof v === 'string') return v
  if (v && typeof v === 'object') {
    const o = v as Record<string, unknown>
    return asStr(o.task_id) || asStr(o.taskId) || asStr(o.id)
  }
  return ''
}

function fmtBytes(n: number | null | undefined): string {
  if (typeof n !== 'number' || !Number.isFinite(n) || n < 0) return '大小未知'
  if (n < 1024) return `${n} B`
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`
  return `${(n / 1024 / 1024).toFixed(2)} MB`
}

function normalizePool(v: CollabPool): CollabPool {
  const rawEntries = (v as {entries?: unknown}).entries
  const rawSolved = (v as {solved_recent?: unknown}).solved_recent
  const clean = (list: unknown): CollabEntry[] =>
    Array.isArray(list)
      ? list.filter((e): e is CollabEntry => !!e && typeof e === 'object' && typeof (e as {task_id?: unknown}).task_id === 'string')
      : []
  return {...v, entries: clean(rawEntries), solved_recent: clean(rawSolved)}
}

function poolFromHumanReply(res: unknown): CollabPool | null {
  if (!res || typeof res !== 'object') return null
  const r = res as Record<string, unknown>
  const p = r.pool
  if (p && typeof p === 'object') {
    const po = p as Record<string, unknown>
    if (Array.isArray(po.entries) || Array.isArray(po.solved_recent)) return p as CollabPool
  }
  if (Array.isArray(r.entries) || Array.isArray(r.solved_recent)) return res as CollabPool
  return null
}

function taskDescription(task: CollabTask | null | undefined): string {
  if (!task) return ''
  for (const key of ['description', 'desc', 'content', 'statement', 'body', 'text', 'problem', 'summary']) {
    const v = task[key]
    if (typeof v === 'string' && v.trim()) return v
  }
  return ''
}

function pickAttachments(task: CollabTask | null | undefined): AttachmentRow[] {
  if (!task) return []
  const raw = task.attachments ?? task.files ?? task.materials ?? task.attachment_names
  if (!Array.isArray(raw)) return []
  const out: AttachmentRow[] = []
  for (const item of raw) {
    if (typeof item === 'string') {
      if (item.trim()) out.push({name: item, size: null})
      continue
    }
    if (item && typeof item === 'object') {
      const o = item as Record<string, unknown>
      const name = asStr(o.name) || asStr(o.filename) || asStr(o.file) || asStr(o.path) || asStr(o.title)
      if (!name) continue
      out.push({name, size: asNum(o.size ?? o.bytes)})
    }
  }
  return out
}

function nextTaskId(pool: CollabPool | null, excludeId: string): string | null {
  const rows = pool?.entries ?? []
  const hit = rows.find(e => e.task_id !== excludeId && e.status !== 'solved' && e.status !== 'removed')
  return hit?.task_id ?? null
}

function scoreText(score: number | string | undefined): string {
  if (typeof score === 'number' && Number.isFinite(score)) return `${score} 分`
  if (typeof score === 'string' && score.trim()) return `${score} 分`
  return '分值未知'
}

function versionText(v: number | string | null | undefined): string {
  if (v === null || v === undefined) return ''
  const s = String(v).trim()
  return s ? `v${s}` : ''
}

// ---------- C23 多人编辑基础：本机负责人 / 协作备注（仅本机 localStorage，按工作区 + 赛事区分；只提示不覆盖） ----------
type CollabOwnerRecord={name:string;note?:string;updated_ms:number}
type CollabOwnerStore={schema:string;workspaces:Record<string,Record<string,CollabOwnerRecord>>}
const OWNER_STORE_KEY='ccb.collab.owner.v1'
const OWNER_SCHEMA='ccb-collab-owner/1'
function readOwnerStore():CollabOwnerStore{
 try{
  const raw=window.localStorage.getItem(OWNER_STORE_KEY)
  if(!raw)return {schema:OWNER_SCHEMA,workspaces:{}}
  const v=JSON.parse(raw) as {workspaces?:unknown}
  const ws=v&&typeof v==='object'&&v.workspaces&&typeof v.workspaces==='object'?v.workspaces as Record<string,Record<string,CollabOwnerRecord>>:{}
  return {schema:OWNER_SCHEMA,workspaces:ws}
 }catch{return {schema:OWNER_SCHEMA,workspaces:{}}}
}
const ownerScopeKey=(ws:string)=>ws.trim()?ws.trim():'default'
function readOwnerRecord(ws:string,contest:string):CollabOwnerRecord|null{
 if(!contest)return null
 const map=readOwnerStore().workspaces[ownerScopeKey(ws)]
 const rec=map&&typeof map==='object'?map[contest]:undefined
 if(!rec||typeof rec!=='object')return null
 const name=typeof rec.name==='string'?rec.name.trim():''
 if(!name)return null
 return {name,note:typeof rec.note==='string'?rec.note:'',updated_ms:typeof rec.updated_ms==='number'?rec.updated_ms:0}
}
function writeOwnerRecord(ws:string,contest:string,rec:CollabOwnerRecord|null):boolean{
 if(!contest)return false
 try{
  const store=readOwnerStore()
  const key=ownerScopeKey(ws)
  const map:Record<string,CollabOwnerRecord>={...(store.workspaces[key]||{})}
  if(rec)map[contest]=rec
  else delete map[contest]
  const next:CollabOwnerStore={schema:OWNER_SCHEMA,workspaces:{...store.workspaces,[key]:map}}
  window.localStorage.setItem(OWNER_STORE_KEY,JSON.stringify(next))
  return true
 }catch{return false}
}

export function CollabPage({contest, disabled = false, notify, run, reload}: CollabPageProps) {
  const contestId = contest?.id ?? ''
  const say = useCallback(
    (message: string) => {
      if (notify) notify(message)
    },
    [notify],
  )

  const alive = useRef(true)
  const poolSeq = useRef(0)
  const pollBusy = useRef(false)
  const detailReq = useRef(0)
  const submittingRef = useRef(false)
  const selectedIdRef = useRef<string | null>(null)

  const [poolState, setPoolState] = useState<PoolState | null>(null)
  const [loading, setLoading] = useState(false)
  const [syncing, setSyncing] = useState(false)
  const [error, setError] = useState('')
  const [selectedId, setSelectedId] = useState<string | null>(null)

  const [detail, setDetail] = useState<CollabPromptReply | null>(null)
  const [detailLoading, setDetailLoading] = useState(false)
  const [detailError, setDetailError] = useState('')
  const [detailNonce, setDetailNonce] = useState(0)
  const [promptOpen, setPromptOpen] = useState(false)
  const [copying, setCopying] = useState(false)
  const [copyMsg, setCopyMsg] = useState('')

  const [humanBusy, setHumanBusy] = useState(false)
  const [humanError, setHumanError] = useState('')
  const [packageBusy, setPackageBusy] = useState(false)
  const [pkg, setPkg] = useState<PackageInfo | null>(null)
  const [pkgError, setPkgError] = useState('')

  const [flag, setFlag] = useState('')
  const [submitting, setSubmitting] = useState(false)
  const [claim, setClaim] = useState<ClaimFeedback | null>(null)
  const [notice, setNotice] = useState<PageNotice | null>(null)
  // C23：本机负责人（当前操作者别名）与协作备注，只保存在本机 localStorage（工作区 + 赛事维度）。
  const [wsId, setWsId] = useState('')
  const [owner, setOwner] = useState<CollabOwnerRecord | null>(null)
  const [ownerDraft, setOwnerDraft] = useState('')
  const [ownerNote, setOwnerNote] = useState('')
  const [ownerMsg, setOwnerMsg] = useState('')
  const [changeNote, setChangeNote] = useState('')
  const ownerTouched = useRef(false)
  const poolSigRef = useRef('')

  const pool = useMemo(
    () => (poolState && poolState.contestId === contestId ? poolState.data : null),
    [poolState, contestId],
  )
  const entries = pool?.entries ?? []
  const solvedRecent = pool?.solved_recent ?? []

  const selectedEntry = useMemo(() => {
    if (!pool || !selectedId) return null
    const rows = [...(pool.entries ?? []), ...(pool.solved_recent ?? [])]
    return rows.find(e => e.task_id === selectedId) ?? null
  }, [pool, selectedId])
  const selectedTaskId = selectedEntry?.task_id ?? ''

  const selectTask = useCallback((id: string | null) => {
    selectedIdRef.current = id
    setSelectedId(id)
  }, [])

  useEffect(() => {
    alive.current = true
    return () => {
      alive.current = false
    }
  }, [])

  const readPool = useCallback(
    async (sync: boolean): Promise<CollabPool> => {
      if (!contestId) throw new Error('未选择赛事')
      const v = await api<CollabPool>(sync ? 'collab-sync' : 'collab-pool', contestId)
      if (!v || typeof v !== 'object') throw new Error('后台未返回候选池')
      if (v.ok === false) throw new Error(v.error || '候选池读取失败')
      return normalizePool(v)
    },
    [contestId],
  )

  const refreshPoolSilent = useCallback(async (): Promise<CollabPool | null> => {
    if (!contestId) return null
    const seq = poolSeq.current
    try {
      const v = await readPool(false)
      if (!alive.current) return v
      if (seq === poolSeq.current) {
        poolSeq.current += 1
        setPoolState({contestId, data: v})
      }
      return v
    } catch {
      return null
    }
  }, [contestId, readPool])

  const refreshHost = useCallback(() => {
    if (!reload) return
    const fn = async () => {
      try {
        await reload()
      } catch {
        /* 忽略主控快照刷新失败 */
      }
    }
    if (run) void run(fn)
    else void fn()
  }, [reload, run])

  // 赛事切换：重置并首次读取候选池（只调 collab-pool；同步由按钮显式触发）。
  useEffect(() => {
    poolSeq.current += 1
    setPoolState(null)
    selectedIdRef.current = null
    setSelectedId(null)
    setError('')
    setNotice(null)
    setDetail(null)
    setDetailError('')
    setFlag('')
    setClaim(null)
    setPkg(null)
    setPkgError('')
    setHumanError('')
    setLoading(false)
    if (!contestId) return
    let cancelled = false
    const seq = poolSeq.current
    setLoading(true)
    api<CollabPool>('collab-pool', contestId)
      .then(v => {
        if (cancelled || !alive.current) return
        if (!v || typeof v !== 'object') throw new Error('后台未返回候选池')
        if (v.ok === false) throw new Error(v.error || '候选池读取失败')
        if (seq !== poolSeq.current) return
        setPoolState({contestId, data: normalizePool(v)})
        setError('')
      })
      .catch(e => {
        if (!cancelled && alive.current && seq === poolSeq.current) setError(errText(e))
      })
      .finally(() => {
        if (!cancelled && alive.current) setLoading(false)
      })
    return () => {
      cancelled = true
    }
  }, [contestId])

  // C23：读取当前赛事已保存的本机负责人（工作区来自 ping 的 workspace_id；取不到时退化为 default 维度）。
  useEffect(() => {
    ownerTouched.current = false
    poolSigRef.current = ''
    setOwner(null)
    setOwnerMsg('')
    setChangeNote('')
    if (!contestId) {
      setWsId('')
      setOwnerDraft('')
      setOwnerNote('')
      return
    }
    let dead = false
    const apply = (ws: string) => {
      if (dead) return
      setWsId(ws)
      const rec = readOwnerRecord(ws, contestId)
      setOwner(rec)
      if (!ownerTouched.current) {
        setOwnerDraft(rec?.name ?? '')
        setOwnerNote(rec?.note ?? '')
      }
    }
    api<{workspace_id?: string}>('ping')
      .then(v => apply(typeof v?.workspace_id === 'string' ? v.workspace_id : ''))
      .catch(() => apply(''))
    return () => {
      dead = true
    }
  }, [contestId])

  // C23：候选池变化只做提示，不覆盖本机负责人、备注与已输入的 flag。
  const poolSig = useMemo(() => {
    if (!pool) return ''
    const rows = [
      ...(pool.entries ?? []).map(e => `${e.task_id}=${e.status ?? ''}:${typeof e.attempts === 'number' ? e.attempts : 0}`),
      ...(pool.solved_recent ?? []).map(e => `+${e.task_id}`),
    ]
    return rows.sort().join('|')
  }, [pool])

  useEffect(() => {
    if (!contestId) {
      poolSigRef.current = ''
      return
    }
    if (!poolSig) return
    const prev = poolSigRef.current
    poolSigRef.current = poolSig
    if (!prev || prev === poolSig) return
    const parse = (s: string) => {
      const m = new Map<string, string>()
      for (const item of s.split('|')) {
        if (!item) continue
        if (item.startsWith('+')) {
          m.set('solved:' + item.slice(1), 'solved')
          continue
        }
        const i = item.indexOf('=')
        if (i < 0) continue
        m.set(item.slice(0, i), item.slice(i + 1))
      }
      return m
    }
    const a = parse(prev)
    const b = parse(poolSig)
    let added = 0
    let removed = 0
    let changed = 0
    for (const [k, v] of b) {
      if (!a.has(k)) added += 1
      else if (a.get(k) !== v) changed += 1
    }
    for (const k of a.keys()) if (!b.has(k)) removed += 1
    if (added || removed || changed) {
      setChangeNote(
        `候选池已变化：新增 ${added} 题 · 移出 ${removed} 题 · 状态变化 ${changed} 题（仅提示，不覆盖本机负责人、备注与正在输入的 flag）。`,
      )
    }
  }, [poolSig, contestId])

  function saveOwner() {
    if (!contestId || disabled) return
    const name = ownerDraft.trim().slice(0, 40)
    const note = ownerNote.trim().slice(0, 120)
    if (!name) {
      setOwnerMsg('请填写本机负责人别名（例如：张工）。')
      return
    }
    const rec: CollabOwnerRecord = {name, note, updated_ms: Date.now()}
    if (!writeOwnerRecord(wsId, contestId, rec)) {
      setOwnerMsg('保存失败：本机浏览器存储不可用（可能被策略禁用）。')
      return
    }
    ownerTouched.current = false
    setOwner(rec)
    setOwnerDraft(name)
    setOwnerNote(note)
    setOwnerMsg(note ? `已保存本机负责人：${name}（含协作备注）。` : `已保存本机负责人：${name}。`)
    say(`本机负责人已保存：${name}。`)
  }

  function clearOwner() {
    if (!contestId || disabled) return
    writeOwnerRecord(wsId, contestId, null)
    ownerTouched.current = false
    setOwner(null)
    setOwnerDraft('')
    setOwnerNote('')
    setOwnerMsg('已清除当前赛事的本机负责人（不影响候选池与档案数据）。')
  }

  // 候选池刷新后若当前选中题已不在池中（被解出/移出），清除选中状态。
  useEffect(() => {
    if (!pool) return
    if (selectedId && !selectedEntry) selectTask(null)
  }, [pool, selectedId, selectedEntry, selectTask])

  // 切换选中题或赛事：清空该题的临时输入与反馈（flag 只留在内存）。
  useEffect(() => {
    setFlag('')
    setClaim(null)
    setPromptOpen(false)
    setCopyMsg('')
    setPkg(null)
    setPkgError('')
    setHumanError('')
    setDetail(null)
    setDetailError('')
  }, [contestId, selectedTaskId])

  // 选中题目后读取 collab-prompt：题面/附件摘要、提示词、留档目录与包名。
  useEffect(() => {
    if (!contestId || !selectedTaskId) {
      detailReq.current += 1
      setDetailLoading(false)
      return
    }
    const req = ++detailReq.current
    setDetailLoading(true)
    setDetailError('')
    api<CollabPromptReply>('collab-prompt', contestId, selectedTaskId)
      .then(v => {
        if (!alive.current || req !== detailReq.current) return
        if (!v || typeof v !== 'object') throw new Error('后台未返回提示词')
        if (v.ok === false) throw new Error(v.error || '提示词读取失败')
        setDetail(v)
        setDetailError('')
      })
      .catch(e => {
        if (alive.current && req === detailReq.current) setDetailError(errText(e))
      })
      .finally(() => {
        if (alive.current && req === detailReq.current) setDetailLoading(false)
      })
  }, [contestId, selectedTaskId, detailNonce])

  // 5 秒轻量轮询候选池（保留；页面隐藏或提交/人工操作期间跳过）。
  useEffect(() => {
    if (!contestId || disabled) return
    const iv = window.setInterval(() => {
      if (!alive.current) return
      if (typeof document !== 'undefined' && document.hidden) return
      if (pollBusy.current || submittingRef.current || syncing || humanBusy || loading) return
      pollBusy.current = true
      const seq = poolSeq.current
      api<CollabPool>('collab-pool', contestId)
        .then(v => {
          if (!alive.current || seq !== poolSeq.current) return
          if (v && typeof v === 'object' && v.ok !== false) {
            poolSeq.current += 1
            setPoolState({contestId, data: normalizePool(v)})
          }
        })
        .catch(() => {
          /* 轮询失败保持现状 */
        })
        .finally(() => {
          pollBusy.current = false
        })
    }, 5000)
    return () => window.clearInterval(iv)
  }, [contestId, disabled, syncing, humanBusy, loading])

  async function doSync() {
    if (!contestId || disabled || syncing) return
    setSyncing(true)
    setError('')
    try {
      const v = await readPool(true)
      if (!alive.current) return
      poolSeq.current += 1
      setPoolState({contestId, data: v})
      say('候选池已同步。')
    } catch (e) {
      if (alive.current) setError('同步候选池失败：' + errText(e))
    } finally {
      if (alive.current) setSyncing(false)
    }
  }

  async function retryPool() {
    if (!contestId || loading) return
    setLoading(true)
    setError('')
    const seq = ++poolSeq.current
    try {
      const v = await readPool(false)
      if (!alive.current) return
      if (seq === poolSeq.current) setPoolState({contestId, data: v})
    } catch (e) {
      if (alive.current) setError(errText(e))
    } finally {
      if (alive.current) setLoading(false)
    }
  }

  async function copyPrompt() {
    if (copying) return
    const text = detail?.prompt ?? ''
    if (!text) {
      setCopyMsg('提示词尚未生成，无法复制')
      say('提示词尚未就绪，无法复制。')
      return
    }
    setCopying(true)
    try {
      let ok = await writeClipboard(text)
      if (!ok && typeof navigator !== 'undefined' && navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
        try {
          await navigator.clipboard.writeText(text)
          ok = true
        } catch {
          ok = false
        }
      }
      if (!alive.current) return
      setCopyMsg(ok ? '已复制到剪贴板' : '复制失败，请展开预览后手动复制')
      say(ok ? '已复制中枢 AI 提示词。' : '复制失败，请展开提示词后手动复制。')
    } catch {
      if (alive.current) {
        setCopyMsg('复制失败，请展开预览后手动复制')
        say('复制失败，请展开提示词后手动复制。')
      }
    } finally {
      if (alive.current) setCopying(false)
    }
  }

  async function copyPath() {
    if (!pkg?.path) return
    const ok = await writeClipboard(pkg.path)
    say(ok ? '已复制解题包保存路径。' : '复制路径失败，请手动选择路径复制。')
  }

  async function downloadPackage() {
    const sel = selectedEntry
    if (!contestId || !sel || packageBusy || disabled) return
    setPackageBusy(true)
    setPkgError('')
    try {
      // dest 传空字符串：由后端选择默认下载目录。
      const r = await api<CollabPackageReply>('collab-package', contestId, sel.task_id, '')
      if (!alive.current) return
      if (!r || typeof r !== 'object') throw new Error('后台未返回解题包结果')
      if (r.ok === false) throw new Error(r.error || r.message || '解题包生成失败')
      if (typeof r.path !== 'string' || !r.path.trim()) throw new Error('后台未返回解题包保存路径')
      setPkg({
        path: r.path,
        bytes: asNum(r.bytes),
        sha256: asStr(r.sha256),
        prompt_version: r.prompt_version ?? null,
      })
      say('解题包已生成：' + r.path)
    } catch (e) {
      if (alive.current) {
        const msg = errText(e)
        setPkgError(msg)
        say('下载解题包失败：' + msg)
      }
    } finally {
      if (alive.current) setPackageBusy(false)
    }
  }

  async function humanAction(action: 'take' | 'release') {
    const sel = selectedEntry
    if (!contestId || !sel || humanBusy || disabled) return
    const taskId = sel.task_id
    setHumanBusy(true)
    setHumanError('')
    try {
      const res = await api<CollabHumanReply>('collab-human', contestId, taskId, action)
      if (!alive.current) return
      if (res && typeof res === 'object' && res.ok === false) throw new Error(res.error || res.message || '操作失败')
      const p = poolFromHumanReply(res)
      if (p) {
        poolSeq.current += 1
        setPoolState({contestId, data: normalizePool(p)})
      } else {
        await refreshPoolSilent()
      }
      const btflyOnIt = sel.status === 'active' || activeTaskId(pool?.active_task) === taskId || (pool?.active_tasks ?? []).map(activeTaskId).includes(taskId)
      const msg =
        action === 'take'
          ? btflyOnIt
            ? '已标记「我来解」：自动队列暂停派发；BTFLy 仍在做本题，转为同题协同，谁先提交正确 flag 谁走仲裁。'
            : '已标记「我来解」：自动队列暂停派发本题。'
          : '已交回自动队列。'
      say(msg)
      refreshHost()
    } catch (e) {
      if (alive.current) {
        const msg = errText(e)
        setHumanError(msg)
        say('操作失败：' + msg)
      }
    } finally {
      if (alive.current) setHumanBusy(false)
    }
  }

  async function submitFlag() {
    const sel = selectedEntry
    if (!contestId || !sel || submitting || disabled) return
    const value = flag.trim()
    if (!value) {
      setClaim({tone: 'warn', title: '请先输入 flag'})
      return
    }
    const taskId = sel.task_id
    setSubmitting(true)
    submittingRef.current = true
    setClaim(null)
    setNotice(null)
    try {
      const res = await api<CollabClaimReply>('collab-claim', contestId, taskId, value, 'manual')
      if (!alive.current) return
      if (!res || typeof res !== 'object') {
        setClaim({tone: 'warn', title: '提交失败/结果未知，可重试', detail: '后台未返回提交结果'})
        return
      }
      if (res.ok === false && !res.result) {
        setClaim({tone: 'warn', title: '提交失败/结果未知，可重试', detail: res.error || res.message || ''})
        return
      }
      const result = typeof res.result === 'string' ? res.result : 'unknown'
      const detailText = asStr(res.message) || asStr(res.error)
      const sameTask = selectedIdRef.current === taskId
      const replyPool = res.pool && typeof res.pool === 'object' ? normalizePool(res.pool) : null

      if (result === 'correct') {
        setFlag('')
        setNotice({title: '通过，已移出候选池', detail: detailText && detailText !== '通过，已移出候选池' ? detailText : undefined})
        say('通过，已移出候选池')
        let nextPool = replyPool
        if (replyPool) {
          poolSeq.current += 1
          setPoolState({contestId, data: replyPool})
        } else {
          const seq = poolSeq.current
          try {
            const v = await readPool(false)
            if (alive.current && seq === poolSeq.current) {
              nextPool = v
              poolSeq.current += 1
              setPoolState({contestId, data: nextPool})
            }
          } catch {
            /* 池刷新失败不掩盖通过结果 */
          }
        }
        const nextId = nextTaskId(nextPool ?? pool, taskId)
        if (alive.current) selectTask(nextId)
        refreshHost()
        return
      }

      if (result === 'incorrect') {
        const platform = flagResultText(res.flag_result) || detailText
        if (sameTask) setClaim({tone: 'bad', title: 'flag 不通过', detail: platform || undefined})
        if (replyPool) {
          poolSeq.current += 1
          setPoolState({contestId, data: replyPool})
        } else {
          void refreshPoolSilent()
        }
        return
      }

      if (result === 'duplicate') {
        if (sameTask) setClaim({tone: 'warn', title: '该 flag 已提交过', detail: detailText || '未重复提交。'})
        if (replyPool) {
          poolSeq.current += 1
          setPoolState({contestId, data: replyPool})
        } else {
          void refreshPoolSilent()
        }
        return
      }

      if (result === 'already_solved') {
        if (sameTask) setClaim({tone: 'ok', title: '平台显示本题已解决', detail: detailText || undefined})
        say('平台显示本题已解决。')
        if (replyPool) {
          poolSeq.current += 1
          setPoolState({contestId, data: replyPool})
        } else {
          void refreshPoolSilent()
        }
        refreshHost()
        return
      }

      if (result === 'submitting') {
        if (sameTask) {
          setClaim({
            tone: 'warn',
            title: '结果未知，可重试',
            detail: detailText || '平台仍在处理该 flag，请稍后重试，不会误判为不通过。',
          })
        }
        return
      }

      // unknown / error / 未识别结果：不误报为不通过
      if (sameTask) setClaim({tone: 'warn', title: '提交失败/结果未知，可重试', detail: detailText || undefined})
    } catch (e) {
      if (alive.current) setClaim({tone: 'warn', title: '提交失败/结果未知，可重试', detail: errText(e)})
    } finally {
      submittingRef.current = false
      if (alive.current) setSubmitting(false)
    }
  }

  const detailTask = detail?.task ?? null
  const selTitle =
    selectedEntry?.title || asStr(detailTask?.title) || asStr(detailTask?.name) || selectedEntry?.task_id || ''
  const selCategory = asStr(detailTask?.category) || '—'
  const selScore = asNum(detailTask?.score) ?? asNum(selectedEntry?.score)
  const selDifficulty = selectedEntry?.difficulty || asStr(detailTask?.difficulty) || '—'
  const selDesc = taskDescription(detailTask)
  const selAttachments = pickAttachments(detailTask)
  const promptText = typeof detail?.prompt === 'string' ? detail.prompt : ''
  const promptVersion = detail?.prompt_version ?? selectedEntry?.prompt_version ?? null
  const pv = versionText(promptVersion)
  const promptSha = asStr(detail?.prompt_sha256)
  const archiveDir = asStr(detail?.archive_dir) || asStr(selectedEntry?.archive_dir)
  const activeId = activeTaskId(pool?.active_task)
  const activeIds = Array.from(new Set([
    ...entries.filter(e => e.status === 'active' && !e.finished_ms).map(e => e.task_id),
    ...(pool?.active_tasks ?? []).map(activeTaskId).filter(Boolean),
    ...(activeId ? [activeId] : []),
  ]))
  const btflyCapacity = typeof pool?.capacity === 'number' && pool.capacity > 0 ? pool.capacity : 5
  const isHumanWorking = selectedEntry?.status === 'human_working'
  const ownerDirty = !!contestId && (ownerDraft.trim() !== (owner?.name ?? '') || ownerNote.trim() !== (owner?.note ?? ''))

  const queuedPos = useMemo(() => {
    const map = new Map<string, number>()
    let n = 0
    for (const e of entries) {
      if (e.status === 'queued') {
        n += 1
        map.set(e.task_id, n)
      }
    }
    return map
  }, [entries])

  const knownStatuses = new Set(GROUP_ORDER.map(g => g.key))
  const otherRows = entries.filter(e => !knownStatuses.has(e.status || ''))

  function queueText(e: CollabEntry, queuedNo: number | null): string {
    if (typeof e.priority === 'number' && Number.isFinite(e.priority)) return `#${e.priority}`
    if (queuedNo !== null) return `#${queuedNo}`
    return '—'
  }

  function renderRow(e: CollabEntry, queuedNo: number | null) {
    const selected = e.task_id === selectedId
    return (
      <button
        type="button"
        key={e.task_id}
        className={'collab-item' + (selected ? ' is-selected' : '')}
        aria-pressed={selected}
        disabled={disabled}
        onClick={() => {
          if (!selected) selectTask(e.task_id)
        }}
      >
        <span className="collab-item-top">
          <span className="collab-tid">{e.task_id}</span>
          <span className="collab-item-title" title={e.title || e.task_id}>
            {e.title || '未命名题目'}
          </span>
          <span className={'collab-status ' + statusTone(e.status)}>{statusLabel(e.status)}</span>
        </span>
        <span className="collab-item-meta">
          <span className={'collab-diff ' + diffTone(e.difficulty)}>{e.difficulty || '难度未知'}</span>
          <span>{scoreText(e.score)}</span>
          <span>{sourceLabel(e.source)}</span>
          <span title="队列顺序">{`队列 ${queueText(e, queuedNo)}`}</span>
          <span>{`尝试 ${typeof e.attempts === 'number' ? e.attempts : 0} 次`}</span>
          {e.assigned_to&&<span>{`解题方 ${({swarm:'蜂群',btfly:'BTFLy',human:'人工',paused:'暂停'} as Record<string,string>)[e.assigned_to]||e.assigned_to}`}</span>}
        </span>
      </button>
    )
  }

  if (!contest) {
    return (
      <section className="plat-panel collab-panel" aria-label="解题协作">
        <header className="plat-head">
          <div>
            <h2>解题协作</h2>
            <small>候选池、中枢 AI 提示词、解题包与人工 flag 提交集中在此。</small>
          </div>
        </header>
        <div className="plat-card">
          <p className="plat-hint">未选择赛事：请先在上方选择或新建赛事，再查看候选池与解题协作操作。</p>
        </div>
      </section>
    )
  }

  return (
    <section className="plat-panel collab-panel" aria-label="解题协作" aria-busy={loading || syncing || submitting}>
      <header className="plat-head">
        <div>
          <h2>解题协作</h2>
          <small>{`${contest.name} · ${contest.id}　候选池、提示词与解题包集中在此；人工接管后可直接提交 flag`}</small>
        </div>
        <div className="ctl-row">
          {pool && typeof pool.updated_ms === 'number' && (
            <span className="collab-updated">候选池更新：{time(pool.updated_ms)}</span>
          )}
        </div>
      </header>

      <div className="collab-owner" data-testid="collab-owner" role="group" aria-label="本机负责人与草稿保护">
        <div className="collab-owner-row">
          <label htmlFor="collab-owner-input">本机负责人（当前操作者别名）
            <input
              id="collab-owner-input"
              type="text"
              value={ownerDraft}
              maxLength={40}
              placeholder="例如：张工"
              autoComplete="off"
              spellCheck={false}
              disabled={disabled || !contestId}
              onChange={e => {
                ownerTouched.current = true
                setOwnerDraft(e.target.value)
                if (ownerMsg) setOwnerMsg('')
              }}
            />
          </label>
          <label htmlFor="collab-owner-note">协作备注（可选）
            <input
              id="collab-owner-note"
              type="text"
              value={ownerNote}
              maxLength={120}
              placeholder="例如：我在处理 hard-1，提交前先同步"
              autoComplete="off"
              spellCheck={false}
              disabled={disabled || !contestId}
              onChange={e => {
                ownerTouched.current = true
                setOwnerNote(e.target.value)
                if (ownerMsg) setOwnerMsg('')
              }}
            />
          </label>
          <button type="button" className="primary collab-owner-save" disabled={disabled || !contestId || !ownerDraft.trim()} onClick={saveOwner}>
            保存负责人
          </button>
          {owner && (
            <button type="button" className="collab-owner-clear" disabled={disabled || !contestId} onClick={clearOwner}>
              清除
            </button>
          )}
        </div>
        <p className="collab-owner-line" role="status">
          {owner ? (
            <>
              本机负责人：<b>{owner.name}</b>
              {owner.note ? ` · 协作备注：${owner.note}` : ''}
              {owner.updated_ms ? ` · 保存于 ${time(owner.updated_ms)}` : ''}
            </>
          ) : (
            '尚未设置本机负责人。'
          )}
          {ownerDirty && <span className="collab-owner-dirty">（有未保存的负责人/备注改动：候选池自动刷新不会清空你正在输入的内容。）</span>}
        </p>
        {ownerMsg && <p className="collab-owner-msg" role="status">{ownerMsg}</p>}
        {changeNote && <p className="collab-change-note" role="status">{changeNote}</p>}
        <p className="plat-hint">草稿保护：本机负责人与协作备注只保存在本机浏览器存储（按工作区与赛事区分），用于提示当前操作者分工；不写入档案，也不会覆盖他人的候选池、提示词、题面或 flag 提交。候选池刷新或他人变更只做提示。</p>
      </div>

      <div className="collab-layout">
        <div className="plat-card collab-pool" aria-label="候选池">
          <div className="collab-pool-head">
            <div className="collab-pool-title">
              <h3>候选池</h3>
              <span className="collab-count">
                {entries.length} 活跃 · {solvedRecent.length} 已解决
              </span>
            </div>
            <button
              type="button"
              className="collab-sync"
              disabled={disabled || syncing || loading}
              onClick={() => void doSync()}
            >
              <RefreshCw className={syncing ? 'ctl-spin' : ''} />
              {syncing ? '同步中…' : '同步候选池'}
            </button>
          </div>
          <div className="collab-pool-sub" role="status" aria-label="BTFLy 并行槽位">
            {activeIds.length ? (
              <>
                <span>BTFLy 正在进行（{activeIds.length}/{btflyCapacity}）：</span>
                {activeIds.map(id => <span className="collab-tid" key={id}>{id}</span>)}
              </>
            ) : (
              <span>当前无自动派发中的题目（BTFLy 并行容量 {btflyCapacity} 题；完成一题后自动补位）</span>
            )}
          </div>

          {error && (
            <div className="plat-banner" role="alert">
              <span>{error}</span>
              <button type="button" disabled={disabled || loading || syncing} onClick={() => void retryPool()}>
                重试
              </button>
            </div>
          )}

          {loading && !pool && <p className="collab-empty">正在读取候选池…</p>}

          {pool && entries.length === 0 && solvedRecent.length === 0 && (
            <div className="collab-empty">
              <p>候选池为空。</p>
              <p>开局困难题、蜂群未解或中等未解题会自动进入候选池；若刚开局，可点上方「同步候选池」。</p>
            </div>
          )}

          {GROUP_ORDER.map(g => {
            const rows = entries.filter(e => e.status === g.key)
            if (!rows.length) return null
            return (
              <div className="collab-group" key={g.key}>
                <div className="collab-group-head">
                  <span>{g.label}</span>
                  <span>{rows.length}</span>
                </div>
                <div className="collab-list">{rows.map(e => renderRow(e, g.key === 'queued' ? queuedPos.get(e.task_id) ?? null : null))}</div>
              </div>
            )
          })}

          {otherRows.length > 0 && (
            <div className="collab-group">
              <div className="collab-group-head">
                <span>其他状态</span>
                <span>{otherRows.length}</span>
              </div>
              <div className="collab-list">{otherRows.map(e => renderRow(e, null))}</div>
            </div>
          )}

          {solvedRecent.length > 0 && (
            <details className="collab-solved">
              <summary>最近已解决（{solvedRecent.length}）</summary>
              <div className="collab-list">
                {solvedRecent.map(e => (
                  <div key={'solved-' + e.task_id} className="collab-item is-solved">
                    <span className="collab-item-top">
                      <span className="collab-tid">{e.task_id}</span>
                      <span className="collab-item-title" title={e.title || e.task_id}>
                        {e.title || '未命名题目'}
                      </span>
                      <span className="collab-status ok">已解决</span>
                    </span>
                    <span className="collab-item-meta">
                      <span>{e.difficulty || '难度未知'}</span>
                      <span>{scoreText(e.score)}</span>
                      <span>{sourceLabel(e.source)}</span>
                      {versionText(e.prompt_version) && <span>{`提示词 ${versionText(e.prompt_version)}`}</span>}
                      {typeof e.finished_ms === 'number' && <span>{time(e.finished_ms)}</span>}
                    </span>
                  </div>
                ))}
              </div>
            </details>
          )}
        </div>

        <section className="plat-card collab-detail" aria-label="选中题目">
          {notice && (
            <p className="collab-banner ok" role="status">
              <CheckCircle2 aria-hidden="true" />
              <b>{notice.title}</b>
              {notice.detail && <span className="collab-banner-detail">{notice.detail}</span>}
            </p>
          )}

          {!selectedEntry ? (
            <div className="collab-detail-empty">
              <p>从左侧候选池选择一道题，查看题面摘要、中枢 AI 提示词与解题包。</p>
              <p className="plat-hint">选中后可一键复制提示词、生成解题包，或点「我来解这道题」并直接提交 flag。</p>
            </div>
          ) : (
            <>
              <div className="collab-detail-head">
                <div className="collab-detail-title">
                  <span className="collab-tid">{selectedEntry.task_id}</span>
                  <h3>{selTitle}</h3>
                </div>
                <div className="collab-detail-tags">
                  <span className={'collab-status ' + statusTone(selectedEntry.status)}>
                    {statusLabel(selectedEntry.status)}
                  </span>
                  <span className={'collab-diff ' + diffTone(selDifficulty)}>{selDifficulty}</span>
                  <span className="collab-score">{selScore !== null ? `${selScore} 分` : '分值未知'}</span>
                </div>
              </div>

              {detailError && (
                <div className="collab-inline-warn" role="alert">
                  <span>题目详情/提示词读取失败：{detailError}（以下仅显示候选池已知信息）</span>
                  <button
                    type="button"
                    disabled={disabled || detailLoading}
                    onClick={() => setDetailNonce(n => n + 1)}
                  >
                    重试读取
                  </button>
                </div>
              )}
              {detailLoading && (
                <p className="plat-hint" role="status">
                  正在读取题目详情与中枢 AI 提示词…
                </p>
              )}

              <dl className="collab-kv">
                <div>
                  <dt>分类</dt>
                  <dd>{selCategory}</dd>
                </div>
                <div>
                  <dt>分值</dt>
                  <dd>{selScore !== null ? `${selScore} 分` : '—'}</dd>
                </div>
                <div>
                  <dt>难度</dt>
                  <dd>{selDifficulty}</dd>
                </div>
                <div>
                  <dt>状态</dt>
                  <dd>{statusLabel(selectedEntry.status)}</dd>
                </div>
                <div>
                  <dt>来源</dt>
                  <dd>{sourceLabel(selectedEntry.source)}</dd>
                </div>
                <div>
                  <dt>队列顺序</dt>
                  <dd>{`#${queueText(selectedEntry, queuedPos.get(selectedEntry.task_id) ?? null)}`}</dd>
                </div>
                <div>
                  <dt>尝试次数</dt>
                  <dd>{typeof selectedEntry.attempts === 'number' ? selectedEntry.attempts : 0}</dd>
                </div>
                <div>
                  <dt>最近 flag 结果</dt>
                  <dd>{flagResultLabel(selectedEntry.last_flag_result)}</dd>
                </div>
                {typeof selectedEntry.enqueued_ms === 'number' && (
                  <div>
                    <dt>入池时间</dt>
                    <dd>{time(selectedEntry.enqueued_ms)}</dd>
                  </div>
                )}
                {typeof selectedEntry.finished_ms === 'number' && (
                  <div>
                    <dt>完成时间</dt>
                    <dd>{time(selectedEntry.finished_ms)}</dd>
                  </div>
                )}
                <div>
                  <dt>提示词版本</dt>
                  <dd>
                    {pv || '—'}
                    {promptSha ? ` · 摘要 ${promptSha.slice(0, 12)}` : ''}
                  </dd>
                </div>
                {archiveDir && (
                  <div className="collab-kv-wide">
                    <dt>留档目录</dt>
                    <dd className="collab-mono">{archiveDir}</dd>
                  </div>
                )}
              </dl>

              <div className="collab-section">
                <div className="collab-sec-head">
                  <h4>题面摘要</h4>
                  <span className="collab-sub">只读</span>
                </div>
                {selDesc ? (
                  <div className="collab-statement" tabIndex={0}>
                    {selDesc}
                  </div>
                ) : (
                  <p className="plat-hint">
                    {detailLoading ? '题面读取中…' : '暂无题面摘要（后台未返回题面内容）。'}
                  </p>
                )}
              </div>

              <div className="collab-section">
                <div className="collab-sec-head">
                  <h4>附件列表</h4>
                  <span className="collab-sub">{selAttachments.length ? `${selAttachments.length} 个` : '只读'}</span>
                </div>
                {selAttachments.length > 0 ? (
                  <ul className="collab-attach">
                    {selAttachments.map((a, i) => (
                      <li key={`${a.name}:${i}`}>
                        <Paperclip aria-hidden="true" />
                        <span className="collab-attach-name">{a.name}</span>
                        {a.size !== null && <span className="collab-sub">{fmtBytes(a.size)}</span>}
                      </li>
                    ))}
                  </ul>
                ) : (
                  <p className="plat-hint">
                    {detailLoading ? '附件读取中…' : '未返回附件（本题可能无附件，或详情尚未读取）。'}
                  </p>
                )}
              </div>

              <div className="collab-section">
                <div className="collab-sec-head">
                  <div className="collab-sec-title">
                    <h4>中枢 AI 提示词</h4>
                    <span className="collab-sub">
                      {pv || '版本未知'}
                      {promptSha ? ` · 摘要 ${promptSha.slice(0, 12)}` : ''}
                    </span>
                  </div>
                  <div className="collab-btn-row">
                    <button
                      type="button"
                      disabled={!promptText && !detailLoading}
                      onClick={() => setPromptOpen(o => !o)}
                    >
                      {promptOpen ? '收起预览' : '展开预览'}
                    </button>
                    <button
                      type="button"
                      className="primary"
                      disabled={disabled || copying || detailLoading || !promptText}
                      onClick={() => void copyPrompt()}
                    >
                      {copying ? (
                        <>
                          <RefreshCw className="ctl-spin" />
                          复制中…
                        </>
                      ) : (
                        <>
                          <Copy />
                          一键复制提示词
                        </>
                      )}
                    </button>
                  </div>
                </div>
                {copyMsg && (
                  <p className={'collab-copy-msg ' + (copyMsg.includes('失败') ? 'fail' : 'ok')} role="status">
                    {copyMsg}
                  </p>
                )}
                {promptOpen &&
                  (promptText ? (
                    <pre className="collab-prompt" tabIndex={0}>
                      {promptText}
                    </pre>
                  ) : (
                    <p className="plat-hint">{detailLoading ? '提示词读取中…' : '提示词尚未生成（后台未返回提示词内容）。'}</p>
                  ))}
                {!promptOpen && !promptText && !detailLoading && !detailError && (
                  <p className="plat-hint">提示词尚未生成；可稍后点「同步候选池」或重试读取。</p>
                )}
              </div>

              <div className="collab-section">
                <div className="collab-btn-row collab-actions">
                  <button type="button" disabled={disabled || packageBusy} onClick={() => void downloadPackage()}>
                    {packageBusy ? (
                      <>
                        <RefreshCw className="ctl-spin" />
                        正在生成解题包…
                      </>
                    ) : (
                      <>
                        <Download />
                        一键下载解题包
                      </>
                    )}
                  </button>
                  {isHumanWorking ? (
                    <button type="button" disabled={disabled || humanBusy} onClick={() => void humanAction('release')}>
                      {humanBusy ? (
                        <>
                          <RefreshCw className="ctl-spin" />
                          处理中…
                        </>
                      ) : (
                        <>
                          <RotateCcw />
                          交回自动队列
                        </>
                      )}
                    </button>
                  ) : (
                    <button type="button" disabled={disabled || humanBusy} onClick={() => void humanAction('take')}>
                      {humanBusy ? (
                        <>
                          <RefreshCw className="ctl-spin" />
                          处理中…
                        </>
                      ) : (
                        <>
                          <UserCheck />
                          我来解这道题
                        </>
                      )}
                    </button>
                  )}
                </div>
                {(selectedEntry.status === 'active' || activeIds.includes(selectedEntry.task_id)) && !isHumanWorking && (
                  <p className="collab-note">
                    BTFLy 正在处理本题：点「我来解这道题」后转为同题协同竞争，谁先提交正确 flag 谁走仲裁；也可直接在下方提交你解出的 flag。
                  </p>
                )}
                {isHumanWorking && (
                  <p className="collab-note">
                    本题已由你接管：自动队列不会再派发给 BTFLy；如需恢复自动排队，点「交回自动队列」。
                  </p>
                )}
                {humanError && (
                  <p className="collab-banner bad" role="alert">
                    <b>操作失败：{humanError}</b>
                  </p>
                )}
                {pkgError && (
                  <p className="collab-banner warn" role="alert">
                    <b>下载解题包失败：{pkgError}</b>
                  </p>
                )}
                {pkg && (
                  <div className="collab-pkg" role="status">
                    <div className="collab-pkg-head">
                      <b>解题包已保存</b>
                      <span className="collab-sub">{fmtBytes(pkg.bytes)}</span>
                      {versionText(pkg.prompt_version) && (
                        <span className="collab-sub">{`提示词 ${versionText(pkg.prompt_version)}`}</span>
                      )}
                      {pkg.sha256 && (
                        <span className="collab-sub" title={pkg.sha256}>
                          {`摘要 ${pkg.sha256.slice(0, 12)}`}
                        </span>
                      )}
                    </div>
                    <div className="collab-pkg-path">
                      <code>{pkg.path}</code>
                      <button type="button" className="collab-mini" onClick={() => void copyPath()}>
                        复制路径
                      </button>
                    </div>
                  </div>
                )}
              </div>

              <form
                className="collab-section collab-claim"
                onSubmit={e => {
                  e.preventDefault()
                  void submitFlag()
                }}
              >
                <div className="collab-sec-head">
                  <h4>输入 flag</h4>
                  <span className="collab-sub">由中枢提交到平台</span>
                </div>
                <div className="collab-claim-row">
                  <input
                    id="collab-flag-input"
                    type="text"
                    aria-label="flag"
                    value={flag}
                    disabled={disabled || submitting}
                    onChange={e => setFlag(e.target.value)}
                    placeholder="输入或粘贴 flag，按 Enter 提交"
                    autoComplete="off"
                    autoCorrect="off"
                    autoCapitalize="off"
                    spellCheck={false}
                  />
                  <button type="submit" className="primary" disabled={disabled || submitting || !flag.trim()}>
                    {submitting ? (
                      <>
                        <RefreshCw className="ctl-spin" />
                        提交中…
                      </>
                    ) : (
                      <>
                        <Send />
                        提交 flag
                      </>
                    )}
                  </button>
                </div>
                <p className="plat-hint">
                  flag 仅用于本次提交，不写入日志或本地存储。通过后题目移出候选池并停止两端；不通过会保留输入方便修改。
                </p>
                {submitting && (
                  <p className="collab-banner warn" role="status">
                    <b>提交中…</b>
                    <span className="collab-banner-detail">正在由中枢提交到平台，请稍候。</span>
                  </p>
                )}
                {claim && !submitting && (
                  <p
                    className={'collab-banner ' + claim.tone}
                    role={claim.tone === 'bad' ? 'alert' : 'status'}
                  >
                    <b>{claim.title}</b>
                    {claim.detail && <span className="collab-banner-detail">{claim.detail}</span>}
                  </p>
                )}
              </form>
            </>
          )}
        </section>
      </div>
    </section>
  )
}

export default CollabPage
