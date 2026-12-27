import {useCallback,useEffect,useRef,useState} from 'react'
import {Download,Globe,Pause,Play,Power,RefreshCw,RotateCcw} from 'lucide-react'
import {api,pathName,time,type Contest} from './archive'
import type {PlatformSyncResult} from './platform'
import './control.css'

// ---------- 总览 · 运行总控（中控台 / 蜂群 / BTFLy / 平台同步） ----------
export type ControlTone='ok'|'warn'|'idle'|'bad'
export type ControlConsoleState={running?:boolean; pid?:number|null; workspace?:string|null}
export type ControlSwarmProcess={pid?:number; name?:string}
export type ControlSwarmState={running?:boolean; processes?:ControlSwarmProcess[]; state?:string; detail?:string}
export type ControlBtflyTasks={total?:number; running?:number; paused?:number; done?:number}
export type ControlBtflyState={
 daemon?:boolean; desktop?:boolean; running?:boolean;
 tasks?:ControlBtflyTasks|null; state?:string; detail?:string; model?:string;
}
export type ControlPlatformState={
 configured?:boolean; auto_sync?:boolean; last_sync_ms?:number|null; last_error?:string|null; swarm_direct?:boolean;
 auto_ingest?:{ok?:boolean;error?:string|null;last_ok_ms?:number|null;created?:number;updated?:number;files_downloaded?:number;running?:boolean}|null;
 last_refresh?:{ok?:boolean;error?:string|null;fetched?:number;new?:number;at_ms?:number|null}|null;
}
export type ControlSystems={
 console?:ControlConsoleState|null;
 platform?:ControlPlatformState|null;
 swarm?:ControlSwarmState|null;
 btfly?:ControlBtflyState|null;
}
export type ControlStatus={
 ok?:boolean;
 at_ms?:number|null;
 systems?:ControlSystems;
 actions?:unknown[];
 notes?:string[];
 error?:string;
 message?:string;
}
export type ControlResultItem={ok?:boolean; detail?:string; error?:string}
export type ControlActionResponse={
 ok?:boolean;
 action?:string;
 results?:{swarm?:ControlResultItem; btfly?:ControlResultItem};
 status?:ControlStatus;
 error?:string;
 message?:string;
}
export type ControlAction='start-all'|'pause-all'|'resume-all'|'stop-all'|'start'|'pause'|'resume'|'stop'
export type ControlTarget='swarm'|'btfly'
export type ControlBarProps={
 contest?:Contest;
 disabled?:boolean;
 notify:(message:string)=>void;
 reload?:()=>Promise<void>|void;
}

type Pill={key:string; name:string; label:string; tone:ControlTone; detail:string; full?:string}
type Verb='start'|'pause'|'resume'|'stop'
const VERBS:Verb[]=['start','pause','resume','stop']
const VERB_LABEL:Record<Verb,string>={start:'拉起',pause:'暂停',resume:'恢复',stop:'停止'}
// 文案明确区分：蜂群无原生暂停，「暂停」等同停止进程；BTFLy 暂停只暂停任务，停止才是结束进程。
const TARGET_VERB_LABEL:Record<ControlTarget,Record<Verb,string>>={
 swarm:{start:'拉起进程',pause:'暂停即停进程',resume:'恢复（重新拉起）',stop:'停止进程'},
 btfly:{start:'拉起',pause:'暂停任务',resume:'恢复任务',stop:'停止进程（中止任务）'},
}
const TARGET_VERB_TITLE:Record<ControlTarget,Record<Verb,string>>={
 swarm:{
  start:'拉起蜂群进程；不启动 BTFLy',
  pause:'蜂群无原生暂停：此操作会停止蜂群进程，恢复需重新拉起',
  resume:'重新拉起蜂群进程',
  stop:'停止蜂群进程（保留中控台；不结束比赛、不停止日志读取）',
 },
 btfly:{
  start:'拉起 BTFLy 守护进程与桌面端',
  pause:'仅暂停 BTFLy 任务，不结束守护进程（与「停止进程」不同）',
  resume:'恢复 BTFLy 已暂停的任务',
  stop:'中止 BTFLy 非终态任务并停止守护进程与桌面端（结束进程）',
 },
}
const ALL_LABEL:Record<string,string>={
 'start-all':'拉起全部进程',
 'pause-all':'暂停全部（蜂群将停止进程）',
 'resume-all':'恢复全部',
 'stop-all':'停止全部进程（保留中控台）',
}
const TARGET_LABEL:Record<ControlTarget,string>={swarm:'蜂群',btfly:'BTFLy'}

const errText=(e:unknown)=>e instanceof Error?e.message:String(e??'未知错误')
const clip=(s:string,n:number)=>s.length>n?s.slice(0,n-1)+'…':s
function stamp(ms?:number|null){
 if(!ms)return '暂无同步'
 const d=new Date(ms),p=(n:number)=>String(n).padStart(2,'0')
 return `${p(d.getMonth()+1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`
}
function sizeText(n:number){
 if(!Number.isFinite(n)||n<=0)return '0 B'
 if(n<1024)return n+' B'
 if(n<1048576)return (n/1024).toFixed(1)+' KiB'
 if(n<1073741824)return (n/1048576).toFixed(2)+' MiB'
 return (n/1073741824).toFixed(2)+' GiB'
}
function emitGoto(page:'tools'|'settings',tab:string){
 window.dispatchEvent(new CustomEvent('ccb-goto',{detail:{page,tab}}))
}

function buildPills(status:ControlStatus|undefined):Pill[]{
 const sys=status?.systems??{}
 // 中控台
 const c=sys.console
 let consolePill:Pill
 if(!c){
  consolePill={key:'console',name:'中控台',label:'未知',tone:'bad',detail:'后台未返回中控台状态'}
 }else{
  const detail=[`PID ${c.pid??'—'}`,c.workspace?`工作区 ${clip(pathName(c.workspace),38)}`:''].filter(Boolean).join(' · ')
  consolePill=c.running===true
   ?{key:'console',name:'中控台',label:'运行中',tone:'ok',detail}
   :c.running===false
    ?{key:'console',name:'中控台',label:'已停止',tone:'idle',detail}
    :{key:'console',name:'中控台',label:'未知',tone:'bad',detail:['状态未知',detail].filter(Boolean).join(' · ')}
 }
 // 蜂群（无原生暂停：运行中 / 已停止 / 未知）
 const sw=sys.swarm
 let swarmPill:Pill
 if(!sw){
  swarmPill={key:'swarm',name:'蜂群',label:'未知',tone:'bad',detail:'后台未返回蜂群状态'}
 }else{
  const state=typeof sw.state==='string'&&sw.state?sw.state:(sw.running?'running':'unknown')
  const procs=Array.isArray(sw.processes)?sw.processes:[]
  const procText=`进程 ${procs.length}${procs.length?`（${clip(procs.map(p=>p.name||('PID '+(p.pid??'?'))).join('、'),42)}）`:''}`
  const extra=sw.detail?clip(sw.detail,56):''
  if(state==='running')swarmPill={key:'swarm',name:'蜂群',label:'运行中',tone:'ok',detail:[procText,extra].filter(Boolean).join(' · '),full:sw.detail}
  else if(state==='stopped')swarmPill={key:'swarm',name:'蜂群',label:'已停止',tone:'idle',detail:[procText,extra].filter(Boolean).join(' · '),full:sw.detail}
  else if(state==='paused')swarmPill={key:'swarm',name:'蜂群',label:'已暂停',tone:'warn',detail:[procText,extra].filter(Boolean).join(' · '),full:sw.detail}
  else swarmPill={key:'swarm',name:'蜂群',label:'未知',tone:'bad',detail:['状态未知',extra].filter(Boolean).join(' · '),full:sw.detail}
 }
 // BTFLy
 const bt=sys.btfly
 let btflyPill:Pill
 if(!bt){
  btflyPill={key:'btfly',name:'BTFLy',label:'未知',tone:'bad',detail:'后台未返回 BTFLy 状态'}
 }else{
  const state=typeof bt.state==='string'&&bt.state?bt.state:(bt.running?'running':'unknown')
  const t=bt.tasks
  const taskText=t?`任务 运行 ${t.running??0} / 暂停 ${t.paused??0} / 共 ${t.total??0}`:'任务 —'
  const extra=[
   t?`完成 ${t.done??0}`:'',
   bt.model?`模型 ${clip(bt.model,26)}`:'',
   bt.daemon===false?'守护进程离线':'',
   bt.desktop===false?'桌面端离线':'',
   bt.detail?clip(bt.detail,48):'',
  ].filter(Boolean).join(' · ')
  const detail=[taskText,extra].filter(Boolean).join(' · ')
  if(state==='running')btflyPill={key:'btfly',name:'BTFLy',label:'运行中',tone:'ok',detail,full:bt.detail}
  else if(state==='paused')btflyPill={key:'btfly',name:'BTFLy',label:'已暂停',tone:'warn',detail,full:bt.detail}
  else if(state==='idle')btflyPill={key:'btfly',name:'BTFLy',label:'空闲',tone:'ok',detail,full:bt.detail}
  else if(state==='stopped')btflyPill={key:'btfly',name:'BTFLy',label:'已停止',tone:'idle',detail,full:bt.detail}
  else btflyPill={key:'btfly',name:'BTFLy',label:state==='unknown'?'未知':`未知（${clip(state,12)}）`,tone:'bad',detail:['状态未知',extra].filter(Boolean).join(' · '),full:bt.detail}
 }
 // 平台同步
 const pl=sys.platform
 let platPill:Pill
 if(!pl){
  platPill={key:'platform',name:'平台同步',label:'未知',tone:'bad',detail:'后台未返回平台状态'}
 }else if(typeof pl.configured!=='boolean'){
  platPill={key:'platform',name:'平台同步',label:'未知',tone:'bad',detail:'状态未知 · 后台未返回平台配置状态'}
 }else{
  const bits:string[]=[]
  if(!pl.configured)bits.push('尚未配置（比赛工具 → 平台同步）')
  else{
   bits.push(`最近同步 ${stamp(pl.last_sync_ms)}`)
   bits.push(pl.auto_sync?'自动同步':'自动同步未开启')
  }
  bits.push(pl.swarm_direct?'蜂群直读已写入':'蜂群直读未写入')
  const ingestErr=pl.auto_ingest&&pl.auto_ingest.ok===false?(pl.auto_ingest.error||'自动拉题失败'):''
  const refreshErr=pl.last_refresh&&pl.last_refresh.ok===false?(pl.last_refresh.error||'平台刷新失败'):''
  const failure=String(pl.last_error||ingestErr||refreshErr||'')
  if(pl.auto_ingest?.ok===true)bits.push(`自动拉题 ${pl.auto_ingest.created??0} 题 / ${pl.auto_ingest.files_downloaded??0} 附件`)
  if(failure)bits.push(`错误：${clip(failure,48)}`)
  const detail=bits.join(' · ')
  if(!pl.configured)platPill={key:'platform',name:'平台同步',label:'未配置',tone:'idle',detail}
  else if(failure)platPill={key:'platform',name:'平台同步',label:'同步异常',tone:'bad',detail,full:failure}
  else if(pl.auto_sync&&(pl.last_sync_ms??0)>0)platPill={key:'platform',name:'平台同步',label:'自动同步',tone:'ok',detail}
  else if(pl.auto_sync)platPill={key:'platform',name:'平台同步',label:'待首次同步',tone:'warn',detail}
  else platPill={key:'platform',name:'平台同步',label:'待同步',tone:'warn',detail}
 }
 return [consolePill,swarmPill,btflyPill,platPill]
}

function resultParts(res:ControlActionResponse|undefined){
 const r=res?.results
 if(!r)return ''
 const out:string[]=[]
 for(const [key,label] of [['swarm','蜂群'],['btfly','BTFLy']] as const){
  const item=r[key]
  if(!item)continue
  const ok=item.ok!==false
  const d=item.detail||item.error||''
  out.push(`${label}${ok?'成功':'失败'}${d?`（${d}）`:''}`)
 }
 return out.join('；')
}

export function ControlBar({contest,disabled=false,notify,reload}:ControlBarProps){
 const [status,setStatus]=useState<ControlStatus>()
 const [loadError,setLoadError]=useState('')
 const [loading,setLoading]=useState(false)
 const [busy,setBusy]=useState('')
 const [elapsed,setElapsed]=useState(0)
 const alive=useRef(true)
 const inflight=useRef(false)
 const lock=useRef('')

 const load=useCallback(async(silent=false)=>{
  if(inflight.current)return
  inflight.current=true
  if(!silent)setLoading(true)
  try{
   const v=await api<ControlStatus>('control-status','{}')
   if(!alive.current)return
   if(!v||typeof v!=='object')throw new Error('后台未返回运行状态')
   if(v.ok===false&&!v.systems)throw new Error(v.error||v.message||'运行状态读取失败')
   setStatus(v)
   setLoadError(v.ok===false?(v.error||v.message||'后台返回异常状态'):'')
  }catch(e){
   if(alive.current)setLoadError(errText(e))
  }finally{
   inflight.current=false
   if(alive.current)setLoading(false)
  }
 },[])

 useEffect(()=>{
  alive.current=true
  void load()
  return()=>{alive.current=false}
 },[load])

 // 每 5 秒自动刷新；操作进行中或禁用时暂停轮询
 useEffect(()=>{
  if(disabled||busy)return
  const timer=setInterval(()=>{void load(true)},5000)
  return()=>clearInterval(timer)
 },[disabled,busy,load])

 // 合并刷新入口：页面右上角「刷新」派发 ccb-refresh，本卡随之立即重读运行状态（不再单独占一个刷新按钮）
 useEffect(()=>{
  const onRefresh=()=>{if(!disabled&&!lock.current)void load(true)}
  window.addEventListener('ccb-refresh',onRefresh)
  return()=>window.removeEventListener('ccb-refresh',onRefresh)
 },[disabled,load])

 useEffect(()=>{
  if(busy!=='platform-sync')return
  const timer=setInterval(()=>setElapsed(v=>v+1),1000)
  return()=>clearInterval(timer)
 },[busy])

 const syncReload=async():Promise<string|null>=>{
  try{await reload?.();return null}catch(e){return errText(e)}
 }

 const pills=buildPills(status)
 const locked=disabled||!!busy
 const pendingKey=(action:ControlAction,target?:ControlTarget)=>target?`${action}:${target}`:action
 const labelFor=(action:ControlAction,target?:ControlTarget)=>target?`${TARGET_LABEL[target]} ${TARGET_VERB_LABEL[target][action as Verb]??action}`:ALL_LABEL[action]??action

 function confirmAction(action:ControlAction,target?:ControlTarget){
  if(disabled)return false
  if(action==='stop-all')return window.confirm('将停止蜂群与 BTFLy 进程（保留中控台运行）：不会结束比赛、不会停止日志读取、不会停止录制。蜂群不会保留内存中的运行状态。继续？')
  if(action==='pause-all')return window.confirm('暂停全部：蜂群无原生暂停，将停止蜂群进程；BTFLy 仅暂停任务（不停止进程）。不会结束比赛，也不会停止日志读取。继续？')
  if(action==='pause'&&target==='swarm')return window.confirm('蜂群无原生暂停：「暂停即停进程」会停止蜂群进程，恢复需重新拉起。继续？')
  if(action==='stop'&&target==='swarm')return window.confirm('将停止蜂群进程（中控台保留；不结束比赛、不停止日志读取）。继续？')
  if(action==='stop'&&target==='btfly')return window.confirm('将中止 BTFLy 非终态任务并停止守护进程与桌面端（结束进程；不影响中控台与比赛记录）。继续？')
  return true
 }

 async function runAction(action:ControlAction,target?:ControlTarget){
  if(lock.current||disabled)return
  if(!confirmAction(action,target))return
  const label=labelFor(action,target)
  const key=pendingKey(action,target)
  lock.current=key;setBusy(key)
  let message=''
  try{
   const payload:Record<string,unknown>={action}
   if(target)payload.target=target
   const res=await api<ControlActionResponse>('control-action',JSON.stringify(payload))
   if(!res||typeof res!=='object')throw new Error('后台未返回执行结果')
   const parts=resultParts(res)
   message=res.ok===false
    ?`「${label}」未完全成功：${parts||res.error||res.message||'后台返回失败'}`
    :`「${label}」已执行${parts?`：${parts}`:'。'}`
   if(res.status&&res.status.systems)setStatus(res.status)
   const reloadErr=await syncReload()
   if(reloadErr)message+=`（档案刷新失败：${reloadErr}）`
  }catch(e){
   message=`「${label}」失败：${errText(e)}`
  }finally{
   lock.current='';setBusy('')
  }
  notify(message)
  void load(true)
 }

 async function syncPlatform(){
  if(lock.current||disabled)return
  const pl=status?.systems?.platform
  if(pl&&pl.configured===false){notify('尚未配置平台同步，请先在「比赛工具 → 平台同步」保存 CTFd 配置。');return}
  if(!window.confirm('将读取平台全部题目，并把全部附件下载到本机档案（可能耗时较久）。继续？'))return
  lock.current='platform-sync';setBusy('platform-sync');setElapsed(0)
  let message=''
  try{
   const res=await api<PlatformSyncResult>('platform-sync',JSON.stringify({include_files:true,mark_solved:true}))
   if(!res||typeof res!=='object')throw new Error('后台未返回同步结果')
   const errCount=Array.isArray(res.errors)?res.errors.length:0
   const summary=`平台同步${res.ok===false?'未完全成功':'完成'}：读取 ${res.fetched??0} 题 · 新增 ${res.created??0} · 更新 ${res.updated??0} · 下载附件 ${res.files_downloaded??0}（跳过 ${res.files_skipped??0}，共 ${sizeText(res.bytes??0)}） · 已解 ${res.solved??0}${errCount?` · 错误 ${errCount} 项`:''}`
   const reloadErr=await syncReload()
   message=`${summary}${reloadErr?`（档案刷新失败：${reloadErr}）`:''}。`
  }catch(e){
   message=`平台同步失败：${errText(e)}`
  }finally{
   lock.current='';setBusy('')
  }
  notify(message)
  void load(true)
 }

 return <section className="ctl-card" aria-label={contest?`运行总控 · ${contest.name}`:'运行总控'} aria-busy={!!busy||loading}>
  <header className="ctl-head">
   <div>
    <h2>运行总控</h2>
    <span className="ctl-updated">状态更新：{status?.at_ms?time(status.at_ms):'—'} · 每 5 秒自动刷新 · 随页面右上角「刷新」立即更新{disabled?' · 已暂停刷新':''}</span>
   </div>
  </header>

  {loadError&&<p className="ctl-error" role="alert">无法读取运行状态：{loadError}{status?'（显示上次读取结果）':''}</p>}

  {status
   ?<div className="ctl-pills" role="group" aria-label="各系统运行状态">
     {pills.map(p=><div className={`ctl-pill ${p.tone}`} key={p.key} title={p.full||p.detail}>
      <span className="ctl-dot" aria-hidden="true"/>
      <b>{p.name}</b>
      <span className="ctl-chip">{p.label}</span>
      <small className="ctl-detail">{p.detail}</small>
     </div>)}
    </div>
   :!loadError&&<p className="ctl-muted-line" role="status">正在读取运行状态…</p>}

  <div className="ctl-row" role="group" aria-label="总控操作">
   <button type="button" className="primary" disabled={locked} aria-busy={busy==='start-all'} title="拉起蜂群与 BTFLy 进程；不改变比赛计时" onClick={()=>void runAction('start-all')}>
    {busy==='start-all'?<><RefreshCw className="ctl-spin"/>正在拉起…</>:<><Play/>拉起全部进程</>}
   </button>
   <button type="button" disabled={locked} aria-busy={busy==='pause-all'} title="蜂群无原生暂停：会停止蜂群进程；BTFLy 仅暂停任务（不停止进程）" onClick={()=>void runAction('pause-all')}>
    {busy==='pause-all'?<><RefreshCw className="ctl-spin"/>正在暂停…</>:<><Pause/>暂停全部（蜂群停止进程）</>}
   </button>
   <button type="button" disabled={locked} aria-busy={busy==='resume-all'} title="恢复 BTFLy 已暂停任务，并重新拉起蜂群进程" onClick={()=>void runAction('resume-all')}>
    {busy==='resume-all'?<><RefreshCw className="ctl-spin"/>正在恢复…</>:<><RotateCcw/>恢复全部</>}
   </button>
   <button type="button" className="ctl-danger" disabled={locked} aria-busy={busy==='stop-all'} title="停止蜂群与 BTFLy 进程，保留中控台；不结束比赛、不停止日志读取与录制" onClick={()=>void runAction('stop-all')}>
    {busy==='stop-all'?<><RefreshCw className="ctl-spin"/>正在停止进程…</>:<><Power/>停止全部进程（保留中控台）</>}
   </button>
   <button type="button" disabled={locked} aria-busy={busy==='platform-sync'} onClick={()=>void syncPlatform()}>
    {busy==='platform-sync'?<><RefreshCw className="ctl-spin"/>同步中 {elapsed}s…</>:<><Download/>同步平台题目</>}
   </button>
   <button type="button" disabled={disabled} onClick={()=>emitGoto('tools','platform')} title="跳转到平台同步面板">
    <Globe/>平台同步设置
   </button>
  </div>

  <div className="ctl-row ctl-row-sub">
   {(['swarm','btfly'] as const).map(target=><div className="ctl-group" role="group" aria-label={`${TARGET_LABEL[target]}控制`} key={target}>
    <span className="ctl-group-label">{TARGET_LABEL[target]}</span>
    {VERBS.map(verb=>{
     const key=`${verb}:${target}`
     const isBusy=busy===key
     const text=TARGET_VERB_LABEL[target][verb]
     return <button type="button" key={verb} className={verb==='stop'?'ctl-mini ctl-danger':'ctl-mini'} disabled={locked} aria-busy={isBusy} aria-label={`${TARGET_LABEL[target]} ${text}`} title={TARGET_VERB_TITLE[target][verb]} onClick={()=>void runAction(verb,target)}>
      {isBusy?text+'中…':text}
     </button>
    })}
   </div>)}
  </div>

  <p className="ctl-note">动作语义：<b>暂停观察</b>（下方「比赛生命周期」）仅暂停本机提醒，不停止日志读取、入档、录像或任何进程；<b>停止读取</b>日志请在题目详情解除关联，或点「断开后台」；<b>停止进程</b>指本区蜂群/BTFLy 控制——蜂群无原生暂停，「暂停即停进程」，恢复需重新拉起；BTFLy「暂停任务」仅暂停任务，「停止进程」才中止任务并结束守护进程与桌面端；<b>结束比赛</b>只写入结束时间，不结束任何进程。中控台自身始终保留；「同步平台题目」会读取平台全部题目并下载全部附件。</p>

  {status?.notes&&Array.isArray(status.notes)&&status.notes.length>0&&<p className="ctl-backend-notes">后台提示：{status.notes.filter((n):n is string=>typeof n==='string').slice(-3).join('；')}</p>}
 </section>
}

// ---------- C41：总览运行总控 · 暂停自动值守 / 恢复（默认开启；暂停只跳过自动处理，不停止手动操作） ----------
export type AutomationConfig={paused?:boolean;auto_handoff_btfly?:boolean;tick_seconds?:number;max_steps?:number;updated_ms?:number}
export type AutomationRule={id?:string;label?:string;enabled?:boolean;state?:string;detail?:string;missing?:string[];last_ms?:number|null;actions_count?:number}
export type AutomationStatusView={
 ok?:boolean;at_ms?:number;tick_seconds?:number;last_auto_tick_ms?:number|null;
 rules?:AutomationRule[];
 background?:{last_auto_result?:{at_ms?:number;actions_count?:number;enabled?:boolean}|null;last_platform_refresh?:{ok?:boolean;at_ms?:number;fetched?:number;error?:string|null}|null}|null;
}
export function AutomationSwitch({disabled=false,notify}:{disabled?:boolean;notify:(m:string)=>void}){
 const [automation,setAutomation]=useState<AutomationConfig>()
 const [status,setStatus]=useState<AutomationStatusView>()
 const [problem,setProblem]=useState('')
 const [loading,setLoading]=useState(false)
 const [saving,setSaving]=useState(false)
 const alive=useRef(true)
 const load=useCallback(async(silent=false)=>{
  if(!silent)setLoading(true)
  try{
   const [a,s]=await Promise.all([
    api<{ok?:boolean;automation?:AutomationConfig;error?:string}>('automation-get','{}'),
    api<AutomationStatusView>('automation-status','{}').catch(()=>null),
   ])
   if(!alive.current)return
   if(a&&typeof a==='object'&&a.ok!==false&&a.automation)setAutomation(a.automation)
   else if(a&&a.ok===false)setProblem(a.error||'自动值守配置读取失败')
   else setProblem('')
   if(s&&typeof s==='object')setStatus(s)
  }catch(e){
   if(alive.current)setProblem(errText(e))
  }finally{
   if(alive.current)setLoading(false)
  }
 },[])
 useEffect(()=>{
  alive.current=true
  void load()
  const onRefresh=()=>{void load(true)}
  window.addEventListener('ccb-refresh',onRefresh)
  const timer=window.setInterval(()=>{if(!document.hidden)void load(true)},10000)
  return ()=>{alive.current=false;window.removeEventListener('ccb-refresh',onRefresh);window.clearInterval(timer)}
 },[load])

 const paused=automation?.paused===true
 const autoHandoff=automation?.auto_handoff_btfly!==false
 async function toggle(){
  if(disabled||saving)return
  const next=!paused
  setSaving(true);setProblem('')
  try{
   const r=await api<{ok?:boolean;automation?:AutomationConfig;error?:string}>('automation-set',JSON.stringify({patch:{paused:next}}))
   if(!r||typeof r!=='object'||r.ok===false){
    const msg=(r&&r.error)||'自动值守设置失败'
    setProblem(msg);notify('自动值守设置失败：'+msg);return
   }
   if(r.automation)setAutomation(r.automation)
   // 回读确认
   try{
    const fresh=await api<{ok?:boolean;automation?:AutomationConfig}>('automation-get','{}')
    if(fresh?.automation)setAutomation(fresh.automation)
   }catch{/* 回读失败沿用设置响应 */}
   notify(next?'已暂停自动值守：只跳过自动处理，手动操作不受影响。':'已恢复自动值守。')
   void load(true)
  }catch(e){
   const msg=errText(e)
   setProblem(msg);notify('自动值守设置失败：'+msg)
  }finally{
   if(alive.current)setSaving(false)
  }
 }

 const handoffRule=status?.rules?.find(r=>r.id==='auto_handoff_btfly')
 const lastAuto=status?.background?.last_auto_result
 const tickS=status?.tick_seconds??automation?.tick_seconds
 const lastTick=status?.last_auto_tick_ms?time(status.last_auto_tick_ms):'暂无'
 const progressBits=[
  handoffRule?.detail?handoffRule.detail:'',
  lastAuto?.at_ms?`最近自动轮次 ${time(lastAuto.at_ms)}${typeof lastAuto.actions_count==='number'?` · 执行 ${lastAuto.actions_count} 个动作`:''}`:'',
  status?.background?.last_platform_refresh?`最近平台刷新 ${status.background.last_platform_refresh.ok===false?'失败':'完成'}`:'',
 ].filter(Boolean).join('；')

 return <section className="automation-switch" aria-label="自动值守开关">
  <header>
   <h2>自动值守</h2>
   <span className={'auto-chip '+(paused?'paused':'running')} data-automation-paused={paused?'true':'false'}>{paused?'已暂停自动值守':'自动值守运行中'}</span>
  </header>
  <p className="hint">默认开启。暂停只跳过自动处理（自动交接与自动轮询），不停止蜂群/BTFLy 进程，也不影响手动操作、日志读取与入档；可随时恢复。</p>
  <div className="automation-state">
   <span>当前状态 <b>{loading&&!automation?'读取中…':paused?'已暂停（仅跳过自动处理）':'运行中（默认开启）'}</b></span>
   <span>自动交接 BTFLy <b>{autoHandoff?'开启':'关闭'}</b></span>
   {tickS!=null&&<span>巡检间隔 <b>{tickS} 秒</b></span>}
   <span>最近巡检 <b>{lastTick}</b></span>
   <span>更新于 <b>{automation?.updated_ms?time(automation.updated_ms):'暂无'}</b></span>
  </div>
  {progressBits&&<p className="automation-progress" role="status">当前进度：{progressBits}</p>}
  {problem&&<p className="automation-problem" role="alert">{problem}</p>}
  <div className="actions">
   <button type="button" className={paused?'primary':''} disabled={disabled||saving||loading&&!automation} onClick={()=>void toggle()}>{saving?'正在保存…':paused?'恢复自动值守':'暂停自动值守'}</button>
   <button type="button" className="plain" disabled={loading} onClick={()=>void load()}>{loading?'读取中…':'刷新值守状态'}</button>
  </div>
 </section>
}
