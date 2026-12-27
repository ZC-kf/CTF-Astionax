import {useEffect,useState} from 'react'
import {RefreshCw} from 'lucide-react'
import {api,time,type Contest} from './archive'

// ---------- 第 05 批剩余 R03–R06：比赛计划 / 生命周期 / 启动恢复 ----------
export type PlanReminders={low_balance_cny:number|null;stale_minutes:number|null;review_todo:boolean;quota_low_percent:number|null}
export type ContestPlan={timezone:string;owner:string;planned_start_ms:number|null;planned_end_ms:number|null;materials:string[];devices:string[];reminders:PlanReminders;notes:string}
export type PlanHistoryEntry={at_ms:number;changed:string[];previous:ContestPlan|null}
export type PlanClock={start_ms:number|null;end_ms:number|null}
export type ContestPlanView={plan:ContestPlan|null;history:PlanHistoryEntry[];clock:PlanClock}
export type ObserveState={paused:boolean;since_ms:number|null;updated_ms:number|null;note:string}
export type RecoverySummary={computed_ms:number;workspace_id:string;index_ok:boolean;last_record_ms:number|null;last_record_task:string|null;pending_staging:number|null;inbox_pending:number|null;tasks_total:number;tasks_without_material:number;verify_bad:number|null}

const errText=(e:unknown)=>e instanceof Error?e.message:String(e)
const pad=(n:number)=>String(n).padStart(2,'0')
// 时间口径：本机时间（含日期与时区）、官方赛程时区、累计已运行时长（不是倒计时）
export function localZoneLabel(){
 const offset=-new Date().getTimezoneOffset()
 const sign=offset>=0?'+':'-',abs=Math.abs(offset)
 return `UTC${sign}${pad(Math.floor(abs/60))}:${pad(abs%60)}`
}
export function formatLocalTime(ms?:number|null){
 if(ms==null||!Number.isFinite(ms))return '暂无记录'
 const d=new Date(ms)
 return `${d.getFullYear()}-${pad(d.getMonth()+1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
}
export function localTimeWithZone(ms?:number|null){
 if(ms==null||!Number.isFinite(ms))return '暂无记录'
 return `${formatLocalTime(ms)}（${localZoneLabel()}）`
}
function zoneOffsetMinutes(zone?:string|null){
 if(!zone)return null
 const m=zone.trim().match(/^(?:UTC|GMT)?\s*([+-])(\d{1,2})(?::?(\d{2}))?$/i)
 if(!m)return null
 const sign=m[1]==='-'?-1:1
 return sign*(Number(m[2])*60+Number(m[3]??'0'))
}
export function zoneText(zone?:string|null){
 const raw=(zone??'').trim()
 if(!raw)return localZoneLabel()
 const off=zoneOffsetMinutes(raw)
 if(off!=null)return `UTC${off>=0?'+':'-'}${pad(Math.floor(Math.abs(off)/60))}:${pad(Math.abs(off)%60)}`
 return raw
}
export function formatInZone(ms:number|null|undefined,zone?:string|null){
 if(ms==null||!Number.isFinite(ms))return '—'
 const raw=(zone??'').trim()
 const off=zoneOffsetMinutes(raw)
 if(off!=null){
  const d=new Date(ms+off*60000)
  return `${d.getUTCFullYear()}-${pad(d.getUTCMonth()+1)}-${pad(d.getUTCDate())} ${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}:${pad(d.getUTCSeconds())}`
 }
 if(raw&&(/[A-Za-z]+\//.test(raw)||raw==='UTC')){
  try{
   const parts=new Intl.DateTimeFormat('en-CA',{timeZone:raw,year:'numeric',month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false}).formatToParts(new Date(ms))
   const get=(t:string)=>parts.find(p=>p.type===t)?.value??'00'
   const hour=get('hour')==='24'?'00':get('hour')
   return `${get('year')}-${get('month')}-${get('day')} ${hour}:${get('minute')}:${get('second')}`
  }catch{/* 无效时区名时退回本机时区 */}
 }
 return formatLocalTime(ms)
}
export function durationText(totalSeconds:number){
 const sec=Math.max(0,Math.floor(totalSeconds))
 const h=Math.floor(sec/3600),m=Math.floor(sec/60)%60,s=sec%60
 return `${pad(h)}:${pad(m)}:${pad(s)}`
}
function toLocalInput(ms:number|null|undefined){
 if(ms==null)return ''
 const d=new Date(ms)
 return `${d.getFullYear()}-${pad(d.getMonth()+1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`
}
function fromLocalInput(v:string):number|null{
 const s=v.trim()
 if(!s)return null
 const ms=new Date(s).getTime()
 if(!Number.isFinite(ms))throw Error('计划时间格式不正确')
 return ms
}
const linesOf=(v:string)=>v.split(/\r?\n/).map(s=>s.trim()).filter(Boolean)
const fieldLabels:Record<string,string>={timezone:'时区',owner:'负责人',planned_start_ms:'计划开始',planned_end_ms:'计划结束',materials:'材料要求',devices:'设备清单',reminders:'提醒规则',notes:'备注'}
type PlanForm={timezone:string;owner:string;plannedStart:string;plannedEnd:string;materials:string;devices:string;lowBalance:string;staleMinutes:string;reviewTodo:boolean;quotaLow:string;notes:string}
const emptyForm=():PlanForm=>({timezone:'+08:00',owner:'',plannedStart:'',plannedEnd:'',materials:'',devices:'',lowBalance:'',staleMinutes:'',reviewTodo:false,quotaLow:'',notes:''})
function formOf(plan:ContestPlan|null):PlanForm{
 if(!plan)return emptyForm()
 return {
  timezone:plan.timezone,
  owner:plan.owner,
  plannedStart:toLocalInput(plan.planned_start_ms),
  plannedEnd:toLocalInput(plan.planned_end_ms),
  materials:plan.materials.join('\n'),
  devices:plan.devices.join('\n'),
  lowBalance:plan.reminders.low_balance_cny==null?'':String(plan.reminders.low_balance_cny),
  staleMinutes:plan.reminders.stale_minutes==null?'':String(plan.reminders.stale_minutes),
  reviewTodo:plan.reminders.review_todo,
  quotaLow:plan.reminders.quota_low_percent==null?'':String(plan.reminders.quota_low_percent),
  notes:plan.notes,
 }
}
function numberOrNull(raw:string,label:string,integer=false):number|null{
 const s=raw.trim()
 if(!s)return null
 const n=Number(s)
 if(!Number.isFinite(n))throw Error(label+'须为数字')
 if(integer&&!Number.isInteger(n))throw Error(label+'须为整数')
 return n
}
function buildPlan(form:PlanForm):ContestPlan{
 const plannedStart=fromLocalInput(form.plannedStart)
 const plannedEnd=fromLocalInput(form.plannedEnd)
 if(plannedStart!=null&&plannedEnd!=null&&plannedEnd<plannedStart)throw Error('计划结束时间不能早于开始时间')
 if(!form.timezone.trim())throw Error('时区不能为空')
 return {
  timezone:form.timezone.trim(),
  owner:form.owner.trim(),
  planned_start_ms:plannedStart,
  planned_end_ms:plannedEnd,
  materials:linesOf(form.materials),
  devices:linesOf(form.devices),
  reminders:{
   low_balance_cny:numberOrNull(form.lowBalance,'低余额阈值'),
   stale_minutes:numberOrNull(form.staleMinutes,'过期提醒分钟',true),
   review_todo:form.reviewTodo,
   quota_low_percent:numberOrNull(form.quotaLow,'低配额百分比',true),
  },
  notes:form.notes,
 }
}
type Run=(fn:()=>Promise<void>)=>void

export function ContestPlanCard({contest,busy,run,notify}:{contest:Contest;busy:boolean;run:Run;notify:(text:string)=>void}){
 const [view,setView]=useState<ContestPlanView>()
 const [form,setForm]=useState<PlanForm>(emptyForm)
 const [problem,setProblem]=useState('')
 const [loaded,setLoaded]=useState(false)
 useEffect(()=>{
  let alive=true
  setLoaded(false)
  api<ContestPlanView>('contest-plan',contest.id).then(v=>{
   if(!alive)return
   setView(v);setForm(formOf(v.plan));setProblem('')
  }).catch(e=>{if(alive)setProblem(errText(e))}).finally(()=>{if(alive)setLoaded(true)})
  return ()=>{alive=false}
 },[contest.id,contest.event_revision])
 function set<K extends keyof PlanForm>(key:K,value:PlanForm[K]){setForm(f=>({...f,[key]:value}))}
 function save(){
  void run(async()=>{
    const payload=buildPlan(form)
    setProblem('')
    try{
      const v=await api<ContestPlanView>('contest-plan-set',contest.id,JSON.stringify(payload))
      setView(v);setForm(formOf(v.plan));setLoaded(true);notify('已保存比赛计划。')
    }catch(e){setProblem(errText(e));throw e}
  })
 }
 const plan=view?.plan??null
 const startMs=view?.clock.start_ms??null,endMs=view?.clock.end_ms??null
 return <section className="plan-card" aria-label="比赛计划">
  <header>
   <h2>比赛计划</h2>
   <div className="plan-clock">
    <span>实际开始 <b data-field="actual_start">{view?(startMs!=null?time(startMs):'尚未开始'):'读取中…'}</b></span>
    <span>实际结束 <b data-field="actual_end">{view?(endMs!=null?time(endMs):'尚未结束'):'读取中…'}</b></span>
   </div>
  </header>
  {problem&&<p className="plan-problem">无法读取比赛计划：{problem}</p>}
  {!loaded&&!view&&<p className="hint">正在读取比赛计划…</p>}
  {view&&<>
   {!plan&&<p className="hint">尚未填写比赛计划。保存后可在此工作区中随时查看与修改。</p>}
   <div className="plan-grid">
    <label>时区<input name="timezone" value={form.timezone} onChange={e=>set('timezone',e.target.value)} required maxLength={64} placeholder="+08:00 或 Asia/Shanghai" autoComplete="off"/></label>
    <label>负责人<input name="owner" value={form.owner} onChange={e=>set('owner',e.target.value)} maxLength={120} autoComplete="off"/></label>
    <label>计划开始<input name="planned_start" type="datetime-local" value={form.plannedStart} onChange={e=>set('plannedStart',e.target.value)}/></label>
    <label>计划结束<input name="planned_end" type="datetime-local" value={form.plannedEnd} onChange={e=>set('plannedEnd',e.target.value)}/></label>
    <label className="plan-wide">材料要求（每行一项）<textarea name="materials" value={form.materials} onChange={e=>set('materials',e.target.value)} rows={3} placeholder={'题面与附件\n提交说明'}/></label>
    <label className="plan-wide">设备清单（每行一项）<textarea name="devices" value={form.devices} onChange={e=>set('devices',e.target.value)} rows={3} placeholder={'显示器 A3\n摄像头 1 号'}/></label>
   </div>
   <div className="plan-reminders">
    <h3>提醒规则</h3>
    <div className="plan-grid">
     <label>低余额阈值（元）<input name="low_balance_cny" inputMode="decimal" value={form.lowBalance} onChange={e=>set('lowBalance',e.target.value)} placeholder="留空不提醒"/></label>
     <label>过期提醒（分钟）<input name="stale_minutes" inputMode="numeric" value={form.staleMinutes} onChange={e=>set('staleMinutes',e.target.value)} placeholder="1–1440，留空不提醒"/></label>
     <label>低配额提醒百分比<input name="quota_low_percent" inputMode="numeric" value={form.quotaLow} onChange={e=>set('quotaLow',e.target.value)} placeholder="1–100，留空不提醒"/></label>
     <label className="plan-check"><input type="checkbox" name="review_todo" checked={form.reviewTodo} onChange={e=>set('reviewTodo',e.target.checked)}/> 复核待办提醒</label>
    </div>
   </div>
   <label className="plan-notes">备注<textarea name="notes" value={form.notes} onChange={e=>set('notes',e.target.value)} rows={2} maxLength={2000}/></label>
   <div className="actions">
    <button type="button" className="primary" disabled={busy} onClick={save}>保存比赛计划</button>
    {plan&&view.history.length>0&&<small>最近保存于 {time(view.history.at(-1)?.at_ms??null)}</small>}
   </div>
   {view.history.length>0&&<details className="plan-history">
    <summary>修改历史（{view.history.length}）</summary>
    <ol>{[...view.history].reverse().map((h,i)=><li key={h.at_ms+'-'+i} data-at={h.at_ms}>
     <span className="plan-history-time">{time(h.at_ms)}</span>
     <span className="plan-history-changed">变更：{h.changed.map(k=>fieldLabels[k]??k).join('、')||'—'}</span>
     <span className="plan-history-prev">{h.previous?'上一版：负责人 '+(h.previous.owner||'—')+' · 时区 '+h.previous.timezone:'首次保存（无上一版）'}</span>
    </li>)}</ol>
   </details>}
  </>}
 </section>
}

export function LifecycleBar({contest,busy,offline,run,reload,notify,rec,onDisconnect}:{
 contest:Contest;busy:boolean;offline:boolean;run:Run;reload:()=>Promise<void>;notify:(text:string)=>void;
 rec:{open:()=>void;label:string;active:boolean};onDisconnect:()=>void;
}){
 const [observe,setObserve]=useState<ObserveState>()
 const [problem,setProblem]=useState('')
 const started=!!contest.started_ms,ended=!!contest.ended_ms
 const notYet=started&&!ended&&(contest.started_ms??0)>Date.now()
 const active=started&&!ended&&!notYet
 const paused=!!observe?.paused
 useEffect(()=>{
  let alive=true
  api<ObserveState>('observe-state',contest.id).then(v=>{if(alive){setObserve(v);setProblem('')}})
   .catch(e=>{if(alive)setProblem(errText(e))})
  return ()=>{alive=false}
 },[contest.id,contest.event_revision])
 function clock(action:'start'|'end'){
  void run(async()=>{
    await api('clock',contest.id,action,crypto.randomUUID(),String(contest.event_revision))
    await reload()
    notify(action==='start'?'已记录比赛开始时间。':'已记录比赛结束时间。')
  })
 }
 function pause(){
  void run(async()=>{
    const v=await api<ObserveState>('observe-pause',contest.id)
    setObserve(v);notify('观察已暂停，入档与录像不受影响。')
  })
 }
 function resume(){
  void run(async()=>{
    const v=await api<ObserveState>('observe-resume',contest.id)
    setObserve(v);notify('已继续观察。')
  })
 }
 function hide(){
  void run(async()=>{
    const v=await api<{ok:boolean}>('window-hide')
    if(v?.ok)notify('已隐藏到托盘。')
  })
 }
 const locked=busy||offline
 const stateLabel=!started||notYet?'未开始':!ended?'进行中':'已结束'
 return <section className="lifecycle-card" aria-label="比赛生命周期">
  <header>
   <h2>比赛生命周期</h2>
   <span className={'lifecycle-state state-'+(!started||notYet?'idle':ended?'ended':'active')}>{stateLabel}</span>
  </header>
  <div className="lifecycle-times">
   <span>实际开始 <b data-field="actual_start">{started?localTimeWithZone(contest.started_ms??null):'尚未开始'}</b></span>
   <span>实际结束 <b data-field="actual_end">{ended?localTimeWithZone(contest.ended_ms??null):'尚未结束'}</b></span>
   <span>本机时区 <b data-field="local_zone">{localZoneLabel()}</b></span>
   <span>观察 <b data-field="observe_state">{observe?(paused?'已暂停':'进行中'):'读取中…'}</b></span>
  </div>
  {problem&&<p className="lifecycle-problem">无法读取观察状态：{problem}</p>}
  {paused&&<p className="lifecycle-paused" data-field="paused_banner">{observe?.note||'观察已暂停（入档与录像不受影响）'}{observe?.since_ms!=null?`　自 ${time(observe.since_ms)}`:''}</p>}
  {observe&&!paused&&<p className="lifecycle-observe" data-field="observe_note">{observe.note||'观察中'}</p>}
  <div className="actions lifecycle-actions">
   <button type="button" className="primary" disabled={locked||started} onClick={()=>clock('start')} title={started?'比赛已开始记录':'写入实际开始时间（仅记录时间，不启动进程）'}>开始比赛记录</button>
   {paused?<button type="button" disabled={locked||!active} onClick={resume} title="继续本机观察提醒；不启动或停止任何进程">继续观察</button>:
    <button type="button" disabled={locked||!active||!observe} onClick={pause} title="只暂停本机观察提醒；不停止日志读取、入档、录像或任何进程">暂停观察</button>}
   <button type="button" disabled={locked||!active} onClick={()=>clock('end')} title="写入比赛结束时间；不停止进程、不停止日志读取、不关闭录制">结束比赛</button>
   <button type="button" disabled={busy} onClick={hide}>隐藏到托盘</button>
   <button type="button" disabled={busy} onClick={()=>rec.open()} title="打开独立录制窗口确认停止并封段；不结束比赛、不停止进程">停止录制</button>
   <button type="button" disabled={locked} onClick={onDisconnect} title="停止日志读取并断开归档后台；不结束比赛、不改比赛时间">断开后台</button>
  </div>
  <p className="hint">动作区别：<b>暂停观察</b>仅暂停本机提醒（不停止日志读取、入档与录像）；<b>停止读取</b>日志请在题目详情解除关联，或点「断开后台」；<b>停止进程</b>（蜂群/BTFLy）在「运行总控」操作；<b>结束比赛</b>只写入结束时间，不启动或停止任何进程。开始时间在创建赛事时写入，结束时间写入后不可重复；停止录制需在独立录制窗口确认并封段。</p>
 </section>
}

export function RecoveryCard({refreshKey}:{refreshKey?:string|number}){
 const [data,setData]=useState<RecoverySummary>()
 const [problem,setProblem]=useState('')
 const [loading,setLoading]=useState(false)
 const [loaded,setLoaded]=useState(false)
 async function load(){
  setLoading(true)
  try{const v=await api<RecoverySummary>('recovery-summary');setData(v);setProblem('')}
  catch(e){setProblem(errText(e))}
  finally{setLoading(false);setLoaded(true)}
 }
 useEffect(()=>{void load()},[refreshKey])
 return <section className="recovery-card" aria-label="启动恢复">
  <header>
   <h2>启动恢复</h2>
   <button type="button" disabled={loading} onClick={()=>void load()}><RefreshCw/>{loading?'检查中…':'重新检查'}</button>
  </header>
  <p className="hint">读取工作区索引、最近入档与待处理材料。读取不到的字段显示「无法读取」，不会以 0 代替。</p>
  {problem&&<p className="recovery-problem">无法读取启动恢复摘要：{problem}</p>}
  {!data&&!loaded&&<p className="hint">正在读取启动恢复摘要…</p>}
  {data&&<div className="recovery-grid">
   <div className="recovery-row"><span>摘要计算时间</span><b data-field="computed_ms">{time(data.computed_ms)}</b></div>
   <div className="recovery-row"><span>工作区编号</span><b data-field="workspace_id">{data.workspace_id}</b></div>
   <div className="recovery-row"><span>索引状态</span><b data-field="index_ok" className={data.index_ok?'recovery-ok':'recovery-bad'}>{data.index_ok?'正常':'异常'}</b></div>
   <div className="recovery-row"><span>最近入档时间</span><b data-field="last_record_ms">{data.last_record_ms==null?'无法读取':time(data.last_record_ms)}</b></div>
   <div className="recovery-row"><span>最近入档题号</span><b data-field="last_record_task">{data.last_record_task??'—'}</b></div>
   <div className="recovery-row"><span>待处理暂存</span><b data-field="pending_staging">{data.pending_staging==null?'无法读取':data.pending_staging}</b></div>
   <div className="recovery-row"><span>收件箱待归档</span><b data-field="inbox_pending">{data.inbox_pending==null?'无法读取':data.inbox_pending}</b></div>
   <div className="recovery-row"><span>题目总数</span><b data-field="tasks_total">{data.tasks_total}</b></div>
   <div className="recovery-row"><span>材料未登记题目</span><b data-field="tasks_without_material">{data.tasks_without_material}</b></div>
   <div className="recovery-row"><span>校验失败题目</span><b data-field="verify_bad">{data.verify_bad==null?'无法读取':data.verify_bad}</b></div>
  </div>}
 </section>
}
