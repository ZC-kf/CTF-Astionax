import {useCallback, useEffect, useState} from 'react'
import {api} from './archive'

export type SolverWho = '' | 'swarm' | 'btfly' | 'human' | 'paused'

export const SOLVER_LABEL: Record<string, string> = {
  '': '自动',
  swarm: '蜂群',
  btfly: 'BTFLy',
  human: '人工',
  paused: '暂停',
}

type PoolEntry = {task_id?: string; assigned_to?: string}
type PoolReply = {entries?: PoolEntry[]; solved_recent?: PoolEntry[]}

/** 读取候选池中每道题被指定的解题方（屏幕墙用；15 秒轻量刷新）。 */
export function useWallAssignments(contestId: string | undefined, active: boolean) {
  const [map, setMap] = useState<Record<string, string>>({})
  const [epoch, setEpoch] = useState(0)
  const reload = useCallback(() => setEpoch(v => v + 1), [])
  useEffect(() => {
    if (!contestId || !active) return
    let alive = true
    const load = async () => {
      try {
        const r = await api<PoolReply>('collab-pool', contestId)
        if (!alive) return
        const next: Record<string, string> = {}
        for (const e of [...(r?.entries ?? []), ...(r?.solved_recent ?? [])]) {
          if (e?.task_id && e.assigned_to) next[e.task_id] = e.assigned_to
        }
        setMap(next)
      } catch {
        /* 读不到候选池时保留原显示，不阻塞屏幕墙 */
      }
    }
    void load()
    const timer = window.setInterval(load, 15000)
    return () => { alive = false; window.clearInterval(timer) }
  }, [contestId, active, epoch])
  return [map, reload] as const
}

/** 屏幕墙题目卡片上的「谁去解题」选择器。 */
export function WallAssign({contestId, taskId, value, onChanged}: {
  contestId: string
  taskId: string
  value: string
  onChanged?: () => void
}) {
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState('')
  const change = async (next: string) => {
    if (busy || !contestId) return
    setBusy(true); setErr('')
    try {
      const r = await api<{ok?: boolean; message?: string; error?: string}>('collab-assign', contestId, taskId, next)
      if (r && r.ok === false) throw new Error(r.error || r.message || '设置失败')
      onChanged?.()
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e))
    } finally {
      setBusy(false)
    }
  }
  return (
    <label className="wall-assign" title={err || '设置这道题由谁解题'} onClick={e => e.stopPropagation()}>
      <span>解题方</span>
      <select
        aria-label={`设置 ${taskId} 由谁解题`}
        value={value || ''}
        disabled={busy}
        onClick={e => e.stopPropagation()}
        onMouseDown={e => e.stopPropagation()}
        onChange={e => { e.stopPropagation(); void change(e.target.value) }}
      >
        <option value="">自动</option>
        <option value="swarm">蜂群</option>
        <option value="btfly">BTFLy</option>
        <option value="human">人工</option>
        <option value="paused">暂停</option>
      </select>
      {err && <em role="alert">{err}</em>}
    </label>
  )
}
