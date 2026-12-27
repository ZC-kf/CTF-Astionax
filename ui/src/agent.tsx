import {useEffect,useMemo,useRef,useState} from 'react'
import {PanelRight,Plus,RefreshCw,Send,Settings,Square,Trash2,X} from 'lucide-react'
import {api,time,type HarnessApprovalMode,type HarnessApproveResult,type HarnessChatResult,type HarnessEvent,type HarnessJobPoll,type HarnessJobStart,type HarnessPendingAction,type HarnessSessionDetail,type HarnessSessionList,type HarnessSessionSummary,type HarnessStatus,type HarnessStep,type HarnessSuggestion,type HarnessToolInfo,type HarnessToolList} from './archive'
import brandLogo from './assets/ax-brand.png'
import {deriveAnswerEvidence,isNetworkError,scanUntrustedInput,type AnswerEvidence,type EvidenceApproval,type EvidencePending,type EvidenceTool} from './answer-evidence'
import './agent.css'

// ---------- 第 11 批：中控台 Agent 独立整页（三栏、流式任务轮询、思考链/工具链、审批模式与快捷建议） ----------
const LAST_SESSION_KEY='ccb.harness.lastSession'
const APPROVAL_KEY='ccb.harness.approvalMode'
type Tier='T0'|'T1'|'T2'
type AbortReason='cancel'|'timeout'|'network'
type ToolEntry={key:string;tool:string;tier:Tier;rawTier?:string;label?:string;args?:Record<string,unknown>;status:'running'|'ok'|'fail';summary?:string;error?:string;duration?:number;ts?:number;verified?:boolean}
type PendingEntry={id:string;tool:string;tier:string;label?:string;args?:Record<string,unknown>}
type ApprovalEntry={id?:string;tool?:string;decision?:string;executed?:boolean}
type LiveTurn={active:boolean;user:string;thinking:string;tools:ToolEntry[];assistant:string;final?:string;pending:PendingEntry[];approvals:ApprovalEntry[];error?:string;note?:string;done:boolean;stepsUsed?:number;startedAt:number;slow?:boolean;abort?:AbortReason}
type GotoPage=(page:string,tab?:string)=>void

function errText(e:unknown):string{
 if(typeof e==='string')return e
 if(e instanceof Error)return e.message
 if(e&&typeof e==='object'&&'message' in e)return String((e as {message:unknown}).message)
 try{return String(e)}catch{return '未知错误'}
}
const isUnconfiguredError=(text:string)=>/尚未连接模型|未配置|未连接模型|console-ai|模型.*(连接|配置)/.test(text)
const isUnknownStartError=(text:string)=>/未知\s*Harness\s*操作|无此.*命令|未知(的)?(操作|命令)|unknown\s+(harness\s+|archive\s+)?(op|operation|command)|not\s+implemented/i.test(text)
const readLast=():string=>{try{return localStorage.getItem(LAST_SESSION_KEY)||''}catch{return ''}}
const writeLast=(id:string)=>{try{if(id)localStorage.setItem(LAST_SESSION_KEY,id);else localStorage.removeItem(LAST_SESSION_KEY)}catch{}}
const readApproval=():HarnessApprovalMode=>{try{return localStorage.getItem(APPROVAL_KEY)==='auto'?'auto':'confirm'}catch{return 'confirm'}}
const writeApproval=(mode:HarnessApprovalMode)=>{try{localStorage.setItem(APPROVAL_KEY,mode)}catch{}}
function tierOf(tier:string|undefined,fallback?:string):Tier{
 const up=String(tier||fallback||'').toUpperCase()
 return up==='T1'?'T1':up==='T2'?'T2':'T0'
}
const decisionLabel=(d?:string)=>d==='once'?'允许一次':d==='always'?'始终允许':d==='deny'?'拒绝':(d||'已处理')
function argsBrief(args:unknown,max=300):string{
 if(args===undefined||args===null)return ''
 let text:string
 if(typeof args==='string')text=args
 else{try{text=JSON.stringify(args)}catch{text=String(args)}}
 if(!text)return ''
 return text.length>max?text.slice(0,max)+'…':text
}
function normalizeEvents(raw:unknown):HarnessEvent[]{
 if(!Array.isArray(raw))return []
 const out:HarnessEvent[]=[]
 for(const item of raw){
  if(!item||typeof item!=='object')continue
  const e=item as Record<string,unknown>
  const type=typeof e.type==='string'?e.type:''
  if(!type)continue
  const ev={...e,type} as unknown as HarnessEvent
  if(e.args&&typeof e.args==='object'&&!Array.isArray(e.args))ev.args=e.args as Record<string,unknown>
  out.push(ev)
 }
 return out
}
function TierBadge({tier}:{tier:string}){
 const t=tierOf(tier)
 return <span className={'harness-tier t'+t.slice(1)}>{t}</span>
}
function ToolCard({entry}:{entry:ToolEntry}){
 const failed=entry.status==='fail'
 const stateText=entry.status==='running'?'调用中…':failed?'失败':'成功'
 return <details className={'harness-tool agent-tool '+(entry.status==='running'?'running':failed?'fail':'ok')} data-tool={entry.tool} data-tier={entry.tier}>
  <summary>
   <span className="harness-tool-name agent-tool-name">{entry.tool}</span>
   <TierBadge tier={entry.tier}/>
   {entry.label&&<span className="agent-tool-label">{entry.label}</span>}
   <span className="harness-tool-state agent-tool-state">{stateText}</span>
   <span className="harness-tool-sum agent-tool-sum">{entry.summary||entry.error||(entry.status==='running'?'等待工具返回…':'（无摘要）')}</span>
  </summary>
  <div className="harness-tool-body agent-tool-body">
   {entry.args&&Object.keys(entry.args).length>0&&<pre className="harness-tool-args agent-tool-args">{argsBrief(entry.args,800)}</pre>}
   {failed?<p className="harness-fail">{entry.error||entry.summary||'执行失败'}</p>:<p className="harness-tool-detail agent-tool-detail">{entry.status==='running'?'执行中…':(entry.summary||'已完成')}</p>}
   {entry.duration!=null&&<small>耗时 {entry.duration} ms</small>}
  </div>
 </details>
}
function mergePending(base:PendingEntry[],extra:HarnessPendingAction[]|PendingEntry[],tools:Record<string,HarnessToolInfo>):PendingEntry[]{
 const out=[...base]
 for(const p of extra){
  if(!p||!p.id||out.some(x=>x.id===p.id))continue
  const tool=p.tool||'工具'
  out.push({id:p.id,tool,tier:tierOf(p.tier,tools[tool]?.tier),label:p.label||tools[tool]?.label,args:p.args})
 }
 return out
}
const INTENT_RULES:[string,RegExp,string,string,string][]=[
 ['models',/模型|API|Key|密钥|中转站|接口/i,'打开模型中心','settings','models'],
 ['agent-settings',/技能|经验|规则|审批/,'打开 Agent 设置','settings','agent'],
 ['platform',/读题|平台|CTFd|春秋|同步/,'打开平台与派发','tools','platform'],
 ['control',/拉起|暂停|总控|状态|观察|开始比赛|结束比赛/,'打开运行总控','overview','control'],
]
function intentLinksOf(text:string){
 const out:{id:string;label:string;page:string;tab:string}[]=[]
 if(!text)return out
 for(const [id,re,label,page,tab] of INTENT_RULES){
  if(re.test(text))out.push({id,label,page,tab})
 }
 return out.slice(0,4)
}
function AnswerStatusBadge({ev}:{ev:AnswerEvidence}){
 return <span className={'agent-answer-status s-'+ev.statusKey} data-status={ev.status} aria-label={'回答状态：'+ev.status} title={ev.statusNote}>{ev.status}</span>
}
function AnswerMeta({ev}:{ev:AnswerEvidence}){
 return <>
  <div className="agent-answer-meta" data-testid="answer-meta">
   <span className="agent-meta-item" data-meta="contest"><em>赛事</em>{ev.contest}</span>
   <span className="agent-meta-item" data-meta="data-time" title={ev.dataTimeNote||'最近一次成功工具记录时间'}><em>数据时间</em>{ev.dataTime?time(ev.dataTime):'未知'+(ev.dataTimeNote?'（'+ev.dataTimeNote+'）':'')}</span>
   <span className="agent-meta-item" data-meta="coverage"><em>覆盖题数</em>{ev.coverageText}</span>
   <span className="agent-meta-item" data-meta="basis"><em>依据</em>{ev.basis}</span>
  </div>
  <details className="agent-basis">
   <summary>查看原始记录/依据</summary>
   <div className="agent-basis-body">
    <p className="agent-basis-lead">依据来源：中控台会话事件与工具结果（非模型自述）；工具记录 {ev.tools.length} 条{ev.approvals.length?`、审批记录 ${ev.approvals.length} 条`:''}。</p>
    {ev.tools.map((t,i)=><div className="agent-basis-row" key={'bt'+i} data-basis-tool={t.tool}>
     <span className={'agent-basis-kind '+(t.running?'run':t.ok?'ok':'fail')}>{t.running?'进行中':t.ok?'成功':'失败'}</span>
     <b>{t.tool}</b>
     <span className="agent-basis-tier">{t.tier||'未知级别'}</span>
     {t.ts!=null&&<time>{time(t.ts)}</time>}
     <span className="agent-basis-text">{t.error||t.summary||'（无摘要）'}</span>
     {t.args&&Object.keys(t.args).length>0&&<code className="agent-basis-args">{argsBrief(t.args,200)}</code>}
    </div>)}
    {ev.approvals.map((a,i)=><div className="agent-basis-row" key={'ba'+i}>
     <span className="agent-basis-kind">{a.executed===true?'已执行':a.executed===false?'未执行':'已处理'}</span>
     <b>{decisionLabel(a.decision)}</b>
     <span className="agent-basis-text">{a.tool||'工具'}</span>
    </div>)}
    {!ev.tools.length&&!ev.approvals.length&&<p className="agent-basis-empty">本轮没有工具或审批记录；回答为模型文本，未执行任何操作。</p>}
    <p className="agent-basis-foot">数据来源：本机档案工具记录；未覆盖或未知的字段不做推断补全。</p>
   </div>
  </details>
 </>
}
function AbortBlock({reason,ev}:{reason:AbortReason;ev:AnswerEvidence}){
 const title=reason==='timeout'?'等待超时，已停止轮询':reason==='network'?'网络中断，已停止轮询':'已取消本轮'
 const unexecuted=ev.unexecuted.length===1&&ev.unexecuted[0].startsWith('无待确认')?['本轮未再执行新的工具操作（剩余步骤已停止）']:ev.unexecuted
 return <div className="agent-turn-summary" data-abort={reason} role="status">
  <b>{title}</b>
  <div className="agent-turn-summary-sec">
   <span>已完成的只读查询（{ev.readOnly.length}）</span>
   {ev.readOnly.length?<ul>{ev.readOnly.map((x,i)=><li key={'ro'+i}>{x}</li>)}</ul>:<p>无</p>}
  </div>
  {ev.executed.length>0&&<div className="agent-turn-summary-sec">
   <span>已执行的其他操作（{ev.executed.length}）</span>
   <ul>{ev.executed.map((x,i)=><li key={'ex'+i}>{x}</li>)}</ul>
  </div>}
  <div className="agent-turn-summary-sec">
   <span>未执行的操作</span>
   <ul>{unexecuted.map((x,i)=><li key={'un'+i}>{x}</li>)}</ul>
  </div>
  <small>本轮剩余步骤已停止；待确认操作不会自动执行；重新打开或切换会话只会读取已有记录，不会重放本轮操作。</small>
 </div>
}

export type AgentPageProps={
 contest?:string;
 disabled?:boolean;
 reload?:()=>Promise<void>|void;
 notify:(m:string)=>void;
}

export function AgentPage({contest,disabled,reload,notify}:AgentPageProps){
 const go:GotoPage=(page,tab)=>{
  try{window.dispatchEvent(new CustomEvent('ccb-goto',{detail:tab?{page,tab}:{page}}))}
  catch{/* 浏览器环境不支持自定义事件时忽略 */}
 }
 const [status,setStatus]=useState<HarnessStatus|null>(null)
 const [statusErr,setStatusErr]=useState('')
 const [tools,setTools]=useState<Record<string,HarnessToolInfo>>({})
 const [sessions,setSessions]=useState<HarnessSessionSummary[]>([])
 const [sessionId,setSessionId]=useState('')
 const [sessionTitle,setSessionTitle]=useState('')
 const [sessionLoading,setSessionLoading]=useState(false)
 const [events,setEvents]=useState<HarnessEvent[]>([])
 const [live,setLive]=useState<LiveTurn|null>(null)
 const [suggestions,setSuggestions]=useState<HarnessSuggestion[]>([])
 const [input,setInput]=useState('')
 const [busy,setBusy]=useState(false)
 const [error,setError]=useState('')
 const [notice,setNotice]=useState('')
 const [approving,setApproving]=useState('')
 const [deleting,setDeleting]=useState('')
 const [retryText,setRetryText]=useState('')
 const [approvalMode,setApprovalMode]=useState<HarnessApprovalMode>(()=>readApproval())
 const [railOpen,setRailOpen]=useState(false)
 const [thinkingOpen,setThinkingOpen]=useState(true)
 const sessionRef=useRef('')
 const busyRef=useRef(false)
 const approvingRef=useRef('')
 const liveRef=useRef<LiveTurn|null>(null)
 const streamRef=useRef<{job:string;session:string;after:number;active:boolean}>({job:'',session:'',after:0,active:false})
 const timerRef=useRef<number|undefined>(undefined)
 const watchRef=useRef<{warn?:number;timeout?:number}>({})
 const turnRef=useRef(0)
 const stoppedRef=useRef(false)
 const messagesRef=useRef<HTMLDivElement|null>(null)
 const aliveRef=useRef(true)
 const disabledRef=useRef(!!disabled)
 disabledRef.current=!!disabled

 function setLiveTurn(next:LiveTurn|null){
  liveRef.current=next
  setLive(next)
 }
 function patchLive(fn:(prev:LiveTurn)=>LiveTurn){
  const prev=liveRef.current
  if(!prev)return
  const next=fn(prev)
  liveRef.current=next
  setLive(next)
 }
 function storeSession(id:string){
  sessionRef.current=id
  setSessionId(id)
  writeLast(id)
 }
 function clearStream(){
  if(timerRef.current!=null){window.clearTimeout(timerRef.current);timerRef.current=undefined}
  streamRef.current={job:'',session:'',after:0,active:false}
 }
 function clearWatchdog(){
  if(watchRef.current.warn!=null){window.clearTimeout(watchRef.current.warn);watchRef.current.warn=undefined}
  if(watchRef.current.timeout!=null){window.clearTimeout(watchRef.current.timeout);watchRef.current.timeout=undefined}
 }
 function armWatchdog(turn:number){
  clearWatchdog()
  watchRef.current.warn=window.setTimeout(()=>{
   if(turn===turnRef.current&&busyRef.current)patchLive(l=>l&&turn===turnRef.current?{...l,slow:true}:l)
  },45000)
  watchRef.current.timeout=window.setTimeout(()=>{
   if(turn!==turnRef.current||!busyRef.current)return
   turnRef.current+=1
   clearWatchdog()
   clearStream()
   stoppedRef.current=true
   patchLive(l=>l?{...l,active:false,note:(l.note?l.note+'\n':'')+'等待超时（120 秒）：已停止轮询并请求停止本轮。',abort:'timeout'}:l)
   setBusyState(false)
   const sid=sessionRef.current
   if(sid)void api<{ok?:boolean}>('harness-cancel',JSON.stringify({session:sid})).catch(()=>{})
  },120000)
 }
 function setBusyState(value:boolean){
  busyRef.current=value
  setBusy(value)
 }

 async function refreshStatus(){
  try{
   const v=await api<HarnessStatus>('harness-status','{}')
   if(v&&typeof v==='object'){setStatus(v);setStatusErr('')}
  }catch(e){setStatusErr(errText(e))}
 }
 async function refreshSessions(){
  try{
   const v=await api<HarnessSessionList>('harness-session-list','{}')
   setSessions(Array.isArray(v?.sessions)?v.sessions:[])
  }catch{/* 历史会话列表读取失败不打断当前对话 */}
 }
 async function refreshTools(){
  try{
   const v=await api<HarnessToolList|HarnessToolInfo[]>('harness-tools','{}')
   const list=Array.isArray(v)?v:(Array.isArray(v?.tools)?v.tools:[])
   if(list.length){
    const map:Record<string,HarnessToolInfo>={}
    for(const t of list)if(t&&typeof t.name==='string')map[t.name]=t
    setTools(map)
   }
  }catch{/* 工具目录只用于补充中文名与级别，失败不打断对话 */}
 }
 async function doReload(){
  if(!reload)return
  try{await reload()}
  catch(e){setError('刷新档案失败：'+errText(e))}
 }

 async function removeSession(s:HarnessSessionSummary){
  if(deleting||busyRef.current||disabledRef.current)return
  if(!window.confirm(`删除历史会话「${s.title||s.id}」？删除后无法恢复。`))return
  setDeleting(s.id)
  setError('')
  setNotice('')
  try{
   const v=await api<{ok?:boolean;error?:string}>('harness-session-delete',JSON.stringify({sessionId:s.id}))
   if(v&&v.ok===false)throw new Error(v.error||'删除会话失败')
   setSessions(prev=>prev.filter(x=>x.id!==s.id))
   if(sessionRef.current===s.id){
    clearStream()
    clearWatchdog()
    turnRef.current+=1
    stoppedRef.current=false
    const v2=await api<HarnessSessionList>('harness-session-list','{}')
    const remaining=Array.isArray(v2?.sessions)?v2.sessions:[]
    setSessions(remaining)
    const next=remaining.find(x=>x.id!==s.id)
    if(next)await loadSession(next.id)
    else resetSession()
   }else{
    await refreshSessions()
   }
   notify('已删除历史会话。')
   void refreshStatus()
  }catch(e){setError('删除会话失败：'+errText(e))}
  finally{setDeleting('')}
 }

 function resetSession(){
  clearStream()
  clearWatchdog()
  turnRef.current+=1
  stoppedRef.current=false
  sessionRef.current=''
  setSessionId('')
  setSessionTitle('')
  setEvents([])
  setLiveTurn(null)
  setSuggestions([])
  setInput('')
  setError('')
  setNotice('')
  setRetryText('')
  setApproving('')
  approvingRef.current=''
  setBusyState(false)
  writeLast('')
 }
 async function syncSession(id:string):Promise<boolean>{
  if(!id)return false
  try{
   const v=await api<HarnessSessionDetail>('harness-session',JSON.stringify({id}))
   const list=normalizeEvents(v?.events)
   if(!list.length)return false
   if(typeof v?.title==='string')setSessionTitle(v.title)
   setEvents(list)
   setLiveTurn(null)
   return true
  }catch{return false}
 }
 async function loadSession(id:string,silent=false):Promise<boolean>{
  if(!id){resetSession();return true}
  clearWatchdog()
  turnRef.current+=1
  stoppedRef.current=false
  setSessionLoading(true)
  try{
   const v=await api<HarnessSessionDetail>('harness-session',JSON.stringify({id}))
   const sid=typeof v?.id==='string'&&v.id?v.id:id
   storeSession(sid)
   setSessionTitle(typeof v?.title==='string'?v.title:'')
   setEvents(normalizeEvents(v?.events))
   setLiveTurn(null)
   setSuggestions([])
   setError('')
   setNotice('')
   setRetryText('')
   return true
  }catch(e){
   if(!silent)setError('加载会话失败：'+errText(e))
   else writeLast('')
   return false
  }finally{setSessionLoading(false)}
 }

 useEffect(()=>{
  aliveRef.current=true
  void (async()=>{
   try{
    const v=await api<HarnessStatus>('harness-status','{}')
    if(aliveRef.current&&v&&typeof v==='object'){setStatus(v);setStatusErr('')}
   }catch(e){if(aliveRef.current)setStatusErr(errText(e))}
  })()
  void refreshSessions()
  void refreshTools()
  const last=readLast()
  if(last)void loadSession(last,true)
  return ()=>{
   aliveRef.current=false
   clearWatchdog()
   turnRef.current+=1
   clearStream()
   streamRef.current.active=false
  }
  // eslint-disable-next-line react-hooks/exhaustive-deps
 },[])

 useEffect(()=>{
  const el=messagesRef.current
  if(el)el.scrollTop=el.scrollHeight
 },[events,live,busy,sessionId])

 function applyEvents(list:HarnessEvent[]){
  for(let i=0;i<list.length;i++){
   const e=list[i]
   if(e.type==='suggestions'){
    const raw=(e as unknown as {suggestions?:HarnessSuggestion[]}).suggestions
    const items=Array.isArray(e.items)?e.items:(Array.isArray(raw)?raw:[])
    if(items.length)setSuggestions(items)
    continue
   }
   if(e.type==='done'){
    patchLive(l=>({...l,active:false,done:true,final:e.reply??e.text??l.final,stepsUsed:typeof e.steps_used==='number'?e.steps_used:l.stepsUsed,pending:Array.isArray(e.pending)?mergePending(l.pending,e.pending,tools):l.pending}))
    continue
   }
   if(e.type==='thinking_delta'||e.type==='thinking'){
    const t=e.text||''
    if(t)patchLive(l=>({...l,thinking:l.thinking+t}))
    continue
   }
   if(e.type==='assistant_delta'){
    const t=e.text||''
    if(t)patchLive(l=>({...l,assistant:l.assistant+t}))
    continue
   }
   if(e.type==='assistant'){
    if(e.text)patchLive(l=>({...l,final:e.text}))
    continue
   }
   if(e.type==='tool_start'){
    const tool=e.tool||'工具'
    const tier=tierOf(e.tier,tools[tool]?.tier)
    const rawTier=String(e.tier||tools[tool]?.tier||'')
    const ts=typeof e.ts==='number'?e.ts:undefined
    const key=e.seq!=null?`seq-${e.seq}`:`start-${tool}-${i}`
    patchLive(l=>{
     if(l.tools.some(t=>t.key===key))return l
     if(e.seq==null&&l.tools.some(t=>t.status==='running'&&t.tool===tool&&argsBrief(t.args,300)===argsBrief(e.args,300)))return l
     const entry:ToolEntry={key,tool,tier,rawTier,label:e.label||tools[tool]?.label,args:e.args,status:'running',ts}
     return {...l,tools:[...l.tools,entry]}
    })
    continue
   }
   if(e.type==='tool'){
    const tool=e.tool||'工具'
    const failed=e.ok===false||!!e.error
    const rawTier=String(e.tier||tools[tool]?.tier||'')
    const ts=typeof e.ts==='number'?e.ts:undefined
    const verified=(e as unknown as {verified?:boolean}).verified===true
    patchLive(l=>{
     const idx=l.tools.findIndex(t=>t.status==='running'&&t.tool===tool)
     const seqKey=e.seq!=null?`seq-${e.seq}`:'' 
     if(idx>=0){
      const next=[...l.tools]
      const prev=next[idx]
      next[idx]={...prev,key:prev.key,tool,tier:tierOf(e.tier,prev.tier),rawTier:rawTier||prev.rawTier,label:e.label||prev.label,args:e.args??prev.args,status:failed?'fail':'ok',summary:e.summary,error:e.error,duration:e.duration_ms,ts:ts??prev.ts,verified:verified||prev.verified}
      return {...l,tools:next}
     }
     if(seqKey&&l.tools.some(t=>t.key===seqKey))return l
     const key=seqKey||`tool-${tool}-${l.tools.length}`
     const entry:ToolEntry={key,tool,tier:tierOf(e.tier,tools[tool]?.tier),rawTier,label:e.label||tools[tool]?.label,args:e.args,status:failed?'fail':'ok',summary:e.summary,error:e.error,duration:e.duration_ms,ts,verified}
     return {...l,tools:[...l.tools,entry]}
    })
    continue
   }
   if(e.type==='pending'){
    if(!e.id)continue
    const tool=e.tool||'工具'
    const tier=tierOf(e.tier,tools[tool]?.tier)
    patchLive(l=>{
     if(l.pending.some(p=>p.id===e.id)||l.approvals.some(a=>a.id===e.id))return l
     return {...l,pending:[...l.pending,{id:e.id!,tool,tier,label:e.label||tools[tool]?.label,args:e.args}]}
    })
    continue
   }
   if(e.type==='approval'){
    patchLive(l=>({...l,pending:e.id?l.pending.filter(p=>p.id!==e.id):l.pending,approvals:[...l.approvals,{id:e.id,tool:e.tool,decision:e.decision,executed:e.executed}]}))
    continue
   }
   if(e.type==='error'){
    patchLive(l=>({...l,error:e.error||e.text||'执行出错'}))
    continue
   }
   if(e.type==='note'){
    const t=e.text||''
    if(t)patchLive(l=>({...l,note:l.note?l.note+'\n'+t:t}))
    continue
   }
   // user / 其他事件在实时轮次中已有用户气泡，忽略
  }
 }

 async function finishStream(v:HarnessJobPoll,userText:string,turn:number){
  if(turn!==turnRef.current)return
  clearStream()
  clearWatchdog()
  const sid=v.session||sessionRef.current
  if(sid&&sid!==sessionRef.current)storeSession(sid)
  const result=v.result
  if(Array.isArray(result?.suggestions)&&result.suggestions.length)setSuggestions(result.suggestions)
  patchLive(l=>{
   const next:LiveTurn={...l,active:false,done:true,note:undefined}
   if(result?.reply)next.final=result.reply
   if(result?.steps?.length){
    const seen=new Set(next.tools.map(t=>t.tool+'|'+argsBrief(t.args,200)+'|'+(t.summary||'')))
    const extra:ToolEntry[]=[]
    result.steps.forEach((st:HarnessStep,i:number)=>{
     const k=st.tool+'|'+argsBrief(st.args,200)+'|'+(st.summary||'')
     if(seen.has(k))return
     seen.add(k)
     extra.push({key:`done-step-${i}`,tool:st.tool,tier:tierOf(st.tier,tools[st.tool]?.tier),rawTier:String(st.tier||tools[st.tool]?.tier||''),label:tools[st.tool]?.label,status:st.ok!==false&&!st.error?'ok':'fail',summary:st.summary,error:st.error,args:st.args,duration:st.duration_ms,verified:(st as unknown as {verified?:boolean}).verified===true})
    })
    if(extra.length)next.tools=[...next.tools,...extra]
   }
   if(Array.isArray(result?.pending)&&result.pending.length){
    next.pending=mergePending(next.pending,result.pending.map(p=>({id:p.id,tool:p.tool,tier:tierOf(p.tier,tools[p.tool]?.tier),label:p.label||tools[p.tool]?.label,args:p.args})),tools)
   }
   if(typeof result?.steps_used==='number')next.stepsUsed=result.steps_used
   const reply=(next.final??next.assistant??'').trim()
   if(!reply&&!next.error){
    const executed=next.tools.some(t=>t.status==='ok'&&(t.tier==='T1'||t.tier==='T2'))
    next.error=next.pending.length||executed?'Agent 未返回最终回复，请重试或检查模型配置。':'Agent 未返回任何回复内容，请重试。'
   }
   return next
  })
  const current=liveRef.current
  const replyEmpty=!((current?.final??current?.assistant??'').trim())
  if(replyEmpty){
   // 结果为空时不切换到可能只有用户事件的会话记录，保留明确错误与重试按钮
   if(current?.error)setRetryText(userText)
   setInput(prev=>prev||userText)
  }else if(sid){
   await syncSession(sid)
  }
  const executed=!!current&&current.tools.some(t=>t.status==='ok'&&(t.tier==='T1'||t.tier==='T2'))
  if(executed)await doReload()
  void refreshSessions()
  void refreshStatus()
  setBusyState(false)
  stoppedRef.current=false
  }

  async function pollStream(userText:string,turn:number){
  if(turn!==turnRef.current)return
  if(!streamRef.current.active||stoppedRef.current)return
  const cur=streamRef.current
  try{
   const v=await api<HarnessJobPoll>('harness-job-poll',JSON.stringify({job:cur.job,after:cur.after}))
   if(turn!==turnRef.current||!streamRef.current.active||stoppedRef.current)return
   if(v?.ok===false&&!v.state)throw new Error(v.error||'任务轮询失败')
   const list=normalizeEvents(v?.events)
   if(list.length)applyEvents(list)
   if(typeof v?.next_after==='number')cur.after=v.next_after
   else if(list.length){
    let max=cur.after
    for(const e of list)if(typeof e.seq==='number'&&e.seq+1>max)max=e.seq+1
    cur.after=max
   }
   if(v?.session&&v.session!==sessionRef.current)storeSession(v.session)
   if(v?.state==='done'){
    if(v.result?.suggestions?.length)setSuggestions(v.result.suggestions)
    await finishStream(v,userText,turn)
    return
   }
   if(v?.state==='error'){
    clearStream()
    clearWatchdog()
    const msg=v.error||(list.find(e=>e.type==='error')?.error||'')||'Agent 任务失败'
    const net=isNetworkError(msg)
    const shown=net?`网络中断或超时：${msg}。已停止轮询；重新打开会话可查看记录，不会重放旧操作。`:msg
    patchLive(l=>({...l,active:false,error:shown,note:undefined,abort:net?'network':undefined}))
    if(!liveRef.current)setError(shown)
    setRetryText(userText)
    setInput(prev=>prev||userText)
    setBusyState(false)
    void refreshSessions()
    return
   }
   timerRef.current=window.setTimeout(()=>void pollStream(userText,turn),300)
  }catch(e){
   if(turn!==turnRef.current||stoppedRef.current)return
   clearStream()
   clearWatchdog()
   const base=errText(e)
   const net=isNetworkError(base)
   const msg=net
    ?`网络中断：无法获取任务进度（${base}）。已停止轮询；本轮可能仍在后台执行，重新打开会话可查看记录，不会重放旧操作。`
    :'任务轮询失败：'+base
   patchLive(l=>({...l,active:false,error:msg,note:undefined,abort:net?'network':undefined}))
   if(!liveRef.current)setError(msg)
   setRetryText(userText)
   setInput(prev=>prev||userText)
   setBusyState(false)
  }
  }

  async function sendStream(text:string,sid:string,turn:number){
  const v=await api<HarnessJobStart>('harness-chat-start',JSON.stringify({text,session:sid||undefined,approval:approvalMode}))
  if(turn!==turnRef.current||stoppedRef.current){
   const late=typeof v?.session==='string'&&v.session?v.session:''
   if(late){
    storeSession(late)
    if(stoppedRef.current)void api<{ok?:boolean}>('harness-cancel',JSON.stringify({session:late})).catch(()=>{})
   }
   return
  }
  if(v?.ok===false||!v?.job)throw new Error(v?.error||'启动流式任务失败')
  const jobSession=typeof v.session==='string'?v.session:''
  if(!jobSession)throw new Error('流式任务缺少会话编号')
  storeSession(jobSession)
  streamRef.current={job:v.job,session:jobSession,after:0,active:true}
  stoppedRef.current=false
  timerRef.current=window.setTimeout(()=>void pollStream(text,turn),0)
  }

  async function sendSync(text:string,sid:string,turn:number){
  const payload:Record<string,unknown>={text,approval:approvalMode}
  if(sid)payload.session=sid
  const v=await api<HarnessChatResult>('harness-chat',JSON.stringify(payload))
  if(turn!==turnRef.current||stoppedRef.current){
   const late=typeof v?.session==='string'&&v.session?v.session:sid
   if(late)storeSession(late)
   return
  }
  if(v&&v.ok===false)throw new Error(v.error||'对话失败')
  const newSid=typeof v?.session==='string'&&v.session?v.session:sid
  if(newSid)storeSession(newSid)
  const steps:HarnessStep[]=Array.isArray(v?.steps)?v.steps:[]
  const pendingList:HarnessPendingAction[]=Array.isArray(v?.pending)?v.pending:[]
  const toolEntries:ToolEntry[]=steps.map((st,i)=>({key:`step-${i}`,tool:st.tool,tier:tierOf(st.tier,tools[st.tool]?.tier),rawTier:String(st.tier||tools[st.tool]?.tier||''),label:tools[st.tool]?.label,status:st.ok!==false&&!st.error?'ok':'fail',summary:st.summary,error:st.error,args:st.args,duration:st.duration_ms,verified:(st as unknown as {verified?:boolean}).verified===true}))
  const pendingEntries=mergePending([],pendingList,tools)
  if(Array.isArray(v?.suggestions)&&v.suggestions.length)setSuggestions(v.suggestions)
  const reply=typeof v?.reply==='string'?v.reply:''
  const empty=!reply.trim()&&!pendingEntries.length&&!toolEntries.length
  setLiveTurn({active:false,user:text,thinking:'',tools:toolEntries,assistant:'',final:reply,pending:pendingEntries,approvals:[],done:true,stepsUsed:v?.steps_used,error:empty?'Agent 未返回回复内容，请重试。':undefined,startedAt:Date.now(),slow:false})
  if(empty&&!liveRef.current)setError('Agent 未返回回复内容，请重试。')
  const executed=steps.some(st=>st&&st.ok===true&&(tierOf(st.tier)==='T1'||tierOf(st.tier)==='T2'))
  let synced=false
  if(newSid)synced=await syncSession(newSid)
  if(!synced&&empty)setRetryText(text)
  if(executed)await doReload()
  void refreshSessions()
  void refreshStatus()
  clearWatchdog()
  setBusyState(false)
  }

  async function send(override?:string){
  const raw=(override??input).trim()
  if(!raw||busyRef.current||disabledRef.current)return
  if(raw.length>4000){setError('指令过长：单条最多 4000 字。');return}
  const turn=++turnRef.current
  setBusyState(true)
  setError('')
  setNotice('')
  setRetryText('')
  setInput('')
  setSuggestions([])
  setThinkingOpen(true)
  stoppedRef.current=false
  clearStream()
  clearWatchdog()
  const sidBefore=sessionRef.current
  setLiveTurn({active:true,user:raw,thinking:'',tools:[],assistant:'',pending:[],approvals:[],done:false,startedAt:Date.now(),slow:false})
  armWatchdog(turn)
  try{
   try{
    await sendStream(raw,sidBefore,turn)
   }catch(e){
    if(turn!==turnRef.current||stoppedRef.current)return
    const msg=errText(e)
    if(!isUnknownStartError(msg))throw e
    // 后端尚无流式任务命令时回退到旧同步接口
    await sendSync(raw,sidBefore,turn)
   }
  }catch(e){
   if(turn!==turnRef.current||stoppedRef.current)return
   const base=errText(e)
   const msg=isNetworkError(base)?`网络中断：${base}。已停止等待；重新打开会话不会重放旧操作。`:base
   clearStream()
   clearWatchdog()
   patchLive(l=>l?{...l,active:false,error:msg}:l)
   if(!liveRef.current)setError(msg)
   setRetryText(raw)
   setInput(prev=>prev||raw)
   setBusyState(false)
  }
  }

 function runSuggestion(s:HarnessSuggestion){
  if(!s)return
  if(s.page){go(s.page,s.tab);return}
  if(busyRef.current||disabledRef.current)return
  if(s.tool){const label=s.label||s.tool;const prompt='执行：'+label;setInput(prompt);void send(prompt);return}
  if(s.prompt){setInput(s.prompt);void send(s.prompt)}
 }

 function stop(){
  const sid=sessionRef.current
  const active=!!liveRef.current?.active||busyRef.current
  if(!active){setNotice('当前没有正在运行的轮次。');return}
  turnRef.current+=1
  stoppedRef.current=true
  clearStream()
  clearWatchdog()
  patchLive(l=>l?{...l,active:false,note:(l.note?l.note+'\n':'')+'已请求停止，已停止轮询。',abort:'cancel'}:l)
  setBusyState(false)
  if(sid){
   setNotice('已发送停止请求，并停止本页轮询；重开会话不会重放旧操作。')
   void api<{ok?:boolean}>('harness-cancel',JSON.stringify({session:sid})).catch(e=>setError('停止失败：'+errText(e)))
  }else{
   setNotice('已停止本地等待；会话尚未创建，不会继续发送。')
  }
 }

 async function approve(item:{id:string;tool:string},decision:'once'|'always'|'deny'){
  const sid=sessionRef.current
  if(!sid||approvingRef.current||disabledRef.current)return
  approvingRef.current=item.id
  setApproving(item.id)
  setError('')
  setNotice('')
  try{
   const v=await api<HarnessApproveResult>('harness-approve',JSON.stringify({session:sid,id:item.id,decision}))
   if(v&&v.ok===false)throw new Error(v.error||'确认操作失败')
   if(v?.result&&v.result.ok===false)setError('工具执行失败：'+(v.result.error||v.result.summary||'未知错误'))
   patchLive(l=>l?{...l,pending:l.pending.filter(p=>p.id!==item.id),approvals:[...l.approvals,{id:item.id,tool:item.tool,decision,executed:v?.executed}]}:l)
   // 轮询进行中不打断实时画面；否则从会话记录同步（含新追加的 approval / tool 事件）
   if(!streamRef.current.active)await syncSession(sid)
   await doReload()
   void refreshSessions()
   void refreshStatus()
   notify(v?.executed===false?'已记录决定：'+decisionLabel(decision)+'。':'已处理待确认动作。')
  }catch(e){
   setError('确认操作失败：'+errText(e))
  }finally{
   approvingRef.current=''
   setApproving('')
  }
 }

 const handledPending=useMemo(()=>{
  const done=new Set<string>()
  for(const e of events)if(e.type==='approval'&&e.id)done.add(e.id)
  return done
 },[events])

 const eventEvidence=useMemo(()=>{
  const map=new Map<number,AnswerEvidence>()
  const starts:number[]=[]
  events.forEach((e,i)=>{if(e.type==='user')starts.push(i)})
  const segmentCache=new Map<string,AnswerEvidence>()
  const evidenceAt=(i:number)=>{
   let start=-1
   for(const s of starts){if(s<=i)start=s;else break}
   let end=events.length
   for(const s of starts){if(s>i){end=s;break}}
   const key=start+':'+end
   const cached=segmentCache.get(key)
   if(cached)return cached
   const seg=events.slice(Math.max(0,start+1),end)
   const evTools:EvidenceTool[]=[]
   const approvals:EvidenceApproval[]=[]
   const pending:EvidencePending[]=[]
   let turnError=false
   for(const ev of seg){
    if(ev.type==='tool'){
     const tool=ev.tool||'工具'
     evTools.push({
      tool,
      tier:String(ev.tier||tools[tool]?.tier||''),
      ok:ev.ok!==false&&!ev.error,
      summary:ev.summary,
      error:ev.error,
      args:ev.args,
      duration_ms:ev.duration_ms,
      ts:typeof ev.ts==='number'?ev.ts:undefined,
      verified:(ev as unknown as {verified?:boolean}).verified===true,
     })
    }else if(ev.type==='approval'){
     approvals.push({id:ev.id,tool:ev.tool,decision:ev.decision,executed:ev.executed,verified:(ev as unknown as {verified?:boolean}).verified===true})
    }else if(ev.type==='pending'&&ev.id){
     pending.push({id:ev.id,tool:ev.tool,label:ev.label,tier:ev.tier})
    }else if(ev.type==='error'){
     turnError=true
    }
   }
   const ev=deriveAnswerEvidence({tools:evTools,approvals,pending,fallbackContest:contest,turnError})
   segmentCache.set(key,ev)
   return ev
  }
  events.forEach((e,i)=>{if(e.type==='assistant'||e.type==='done')map.set(i,evidenceAt(i))})
  return map
 },[events,tools,contest])

 const liveEvidence=useMemo(()=>{
  if(!live)return null
  const evTools:EvidenceTool[]=live.tools.map(t=>({
   tool:t.tool,
   tier:t.rawTier??t.tier,
   ok:t.status==='ok',
   running:t.status==='running',
   summary:t.summary,
   error:t.error,
   args:t.args,
   ts:t.ts,
   duration_ms:t.duration,
   verified:t.verified===true,
  }))
  const approvals:EvidenceApproval[]=live.approvals.map(a=>({id:a.id,tool:a.tool,decision:a.decision,executed:a.executed}))
  const pending:EvidencePending[]=live.pending.map(p=>({id:p.id,tool:p.tool,label:p.label,tier:p.tier}))
  return deriveAnswerEvidence({tools:evTools,approvals,pending,fallbackContest:contest,turnError:!!live.error})
 },[live,contest])

 const untrustedHints=useMemo(()=>scanUntrustedInput(input),[input])

 const railPending=useMemo(()=>{
  const out:PendingEntry[]=[]
  for(const e of events){
   if(e.type!=='pending'||!e.id||handledPending.has(e.id))continue
   if(out.some(p=>p.id===e.id))continue
   const tool=e.tool||'工具'
   out.push({id:e.id,tool,tier:tierOf(e.tier,tools[tool]?.tier),label:e.label||tools[tool]?.label,args:e.args})
  }
  if(live){
   const approved=new Set<string>()
   for(const a of live.approvals)if(a.id)approved.add(a.id)
   for(const p of live.pending)if(p.id&&!approved.has(p.id)&&!out.some(x=>x.id===p.id))out.push(p)
  }
  return out
 },[events,live,tools,handledPending])

 const latestReply=useMemo(()=>{
  if(live){
   if(live.active)return (live.final||'').trim()
   return (live.final||live.assistant||'').trim()
  }
  for(let i=events.length-1;i>=0;i--){
   const e=events[i]
   if((e.type==='assistant'||e.type==='done')&&e.text)return e.text
  }
  return ''
 },[live,events])
 const intentLinks=useMemo(()=>{
  const taken=new Set<string>()
  for(const s of suggestions){
   if(!s)continue
   if(s.page)taken.add('go:'+s.page+':'+(s.tab??''))
   if(s.label)taken.add('label:'+s.label)
  }
  return intentLinksOf(latestReply).filter(l=>!taken.has('go:'+l.page+':'+l.tab)&&!taken.has('label:'+l.label)).slice(0,4)
 },[latestReply,suggestions])
 const suggestionButtons=useMemo(()=>{
  const seen=new Set<string>()
  const out:{key:string;s:HarnessSuggestion}[]=[]
  for(const s of suggestions){
   if(!s||(!s.label&&!s.prompt&&!s.tool&&!s.page))continue
   const key=[s.label??'',s.prompt??'',s.tool??'',s.page??'',s.tab??''].join('|')
   if(seen.has(key))continue
   seen.add(key)
   out.push({key,s})
  }
  return out.slice(0,8)
 },[suggestions])

 const model=status?.model
 const configured=!!(model&&model.configured)
 const modelLabel=model?.model||model?.interface||'模型'
 const verified=model?.verified===true
 const statusText=status?(configured?(verified?'已连接 '+modelLabel+' · 已验证':'已连接 '+modelLabel+' · 未验证'):'模型未配置'):(statusErr?'模型状态未知':'正在检查模型…')
 const approvalText=approvalMode==='auto'?'自动通过（仅 T2，T3 始终拒绝）':'需要确认'

 function renderEvent(e:HarnessEvent,i:number){
  if(e.type==='user'){
   if(!e.text)return null
   return <div className="agent-msg user" key={'ev'+i}><div className="agent-bubble">{e.text}</div></div>
  }
  if(e.type==='assistant'||e.type==='done'){
   const text=e.text||''
   if(!text)return null
   if(e.type==='done'){
    let prior=''
    for(let j=i-1;j>=0;j--)if(events[j].type==='assistant'){prior=events[j].text||'';break}
    if(text===prior)return null
   }
   const evidence=eventEvidence.get(i)
   return <div className="agent-msg assistant" key={'ev'+i}><div className="agent-answer">
    {evidence&&<div className="agent-answer-head"><AnswerStatusBadge ev={evidence}/><span className="agent-answer-note">{evidence.statusNote}</span></div>}
    <div className="agent-bubble ok">{text}</div>
    {evidence&&<AnswerMeta ev={evidence}/>}
   </div></div>
  }
  if(e.type==='thinking'){
   const text=e.text||''
   if(!text)return null
   return <details className="agent-thinking" key={'ev'+i}><summary>思考过程</summary><div className="agent-thinking-body">{text}</div></details>
  }
  if(e.type==='tool'){
   const tool=e.tool||'工具'
   const failed=e.ok===false||!!e.error
   const entry:ToolEntry={key:'ev'+i,tool,tier:tierOf(e.tier,tools[tool]?.tier),label:e.label||tools[tool]?.label,args:e.args,status:failed?'fail':'ok',summary:e.summary,error:e.error,duration:e.duration_ms}
   return <ToolCard key={'ev'+i} entry={entry}/>
  }
  if(e.type==='pending')return null
  if(e.type==='approval'){
   const exec=e.executed===true?'（已执行）':e.executed===false?'（未执行）':''
   return <div className="agent-approval" key={'ev'+i}>{decisionLabel(e.decision)}：{e.tool||'工具'}{exec}</div>
  }
  if(e.type==='note'&&e.text){
   return <div className="agent-note" key={'ev'+i}>{e.text}</div>
  }
  if(e.type==='error'){
   return <div className="agent-error" role="alert" key={'ev'+i}><span>{e.error||e.text||'执行出错'}</span></div>
  }
  return null
 }

 const liveText=live?(live.final??live.assistant).trim():''
 const runningTools=live?live.tools.some(t=>t.status==='running'):false

 return <div className={'agent-page '+(railOpen?'rail-open':'rail-closed')} data-testid="agent-page" data-contest={contest||''}>
 <aside className="agent-sessions" aria-label="会话列表">
  <div className="agent-sessions-head">
   <div className="agent-brand"><img className="agent-brand-logo" src={brandLogo} alt="AX"/><h1 className="agent-brand-title">中控台 Agent</h1></div>
   <button type="button" className="plain agent-icon-btn" aria-label="刷新会话列表" title="刷新会话列表" disabled={busy} onClick={()=>void refreshSessions()}><RefreshCw/></button>
  </div>
  <button type="button" className="agent-new" disabled={busy||!!disabled} onClick={resetSession}><Plus/>新对话</button>
  <div className="agent-session-list">
   {sessionLoading&&<p className="agent-sessions-hint">正在加载会话…</p>}
   {!sessionLoading&&!sessions.length&&<p className="agent-sessions-hint">暂无历史会话。</p>}
   {sessions.map(s=><div key={s.id} className="agent-session-row">
    <button type="button" className="agent-session" aria-current={s.id===sessionId?'true':undefined} disabled={busy||sessionLoading} title={s.title||s.id} onClick={()=>{if(s.id!==sessionId&&!busy)void loadSession(s.id)}}>
     <span>{s.title||s.id}</span>
     <small>{s.updated_ms!=null?time(s.updated_ms):s.id}</small>
    </button>
    <button type="button" className="plain agent-icon-btn agent-session-delete" aria-label={'删除历史会话 '+(s.title||s.id)} title="删除历史会话" disabled={busy||sessionLoading||!!deleting} onClick={()=>void removeSession(s)}><Trash2/></button>
   </div>)}
   {sessionId&&!sessions.some(s=>s.id===sessionId)&&<button type="button" className="agent-session" aria-current="true" disabled title={sessionTitle||sessionId}>
    <span>{sessionTitle||sessionId}</span>
    <small>当前会话</small>
   </button>}
  </div>
  <div className="agent-sessions-foot">
   <button type="button" className="plain" onClick={()=>go('settings','agent')}><Settings/>Agent 设置</button>
  </div>
 </aside>

 <section className="agent-chat" aria-label="对话">
  <div className="agent-topline">
   <div className="agent-topline-title">
    <b>{sessionTitle||'新对话'}</b>
    <span>{contest||'未选择赛事'}</span>
   </div>
   <div className="agent-topline-actions">
    <span className={'agent-status '+(configured?'on':'off')} data-testid="harness-status" title={statusErr||undefined}><i/>{statusText}</span>
    {!configured&&status&&<button type="button" className="plain agent-models-link" onClick={()=>go('settings','models')}>去模型中心</button>}
    <button type="button" className="plain agent-rail-toggle" aria-expanded={railOpen} aria-label={railOpen?'关闭详情':'打开详情'} title="审批与上下文" onClick={()=>setRailOpen(o=>!o)}><PanelRight/>详情{railPending.length>0&&<em className="agent-rail-count">{railPending.length}</em>}</button>
   </div>
  </div>
  {error&&<div className="agent-error agent-errorbar" role="alert">
   <span>{error}</span>
   <span className="agent-error-actions">
    {isUnconfiguredError(error)&&<button type="button" onClick={()=>go('settings','models')}>去模型中心</button>}
    {retryText&&<button type="button" disabled={busy} onClick={()=>void send(retryText)}>重试</button>}
   </span>
  </div>}
  {notice&&!busy&&<p className="agent-notice" role="status">{notice}</p>}

  <div className="agent-messages" ref={messagesRef} data-testid="harness-messages">
   <div className="agent-thread">
    {sessionLoading&&!events.length&&!live&&<p className="agent-wait">正在加载会话…</p>}
    {!sessionLoading&&!events.length&&!live&&<div className="agent-welcome">
     <b>有什么可以帮你？</b>
     <p>查看赛况、整理题目资料，或直接调整比赛系统设置。</p>
    </div>}
    {events.map(renderEvent)}
    {live&&<div className="agent-live-turn">
     <div className="agent-msg user"><div className="agent-bubble">{live.user}</div></div>
     {(live.thinking||live.active)&&<details className="agent-thinking" open={thinkingOpen} onToggle={e=>setThinkingOpen(e.currentTarget.open)}>
      <summary>思考过程{live.active&&!live.thinking?'（等待中…）':''}</summary>
      <div className="agent-thinking-body">{live.thinking||(live.active?'等待模型返回思考内容…':'未返回思考内容。')}</div>
     </details>}
     {live.tools.map(t=><ToolCard key={t.key} entry={t}/>)}
     {live.approvals.map((a,i)=><div className="agent-approval" key={'ap'+i}>{decisionLabel(a.decision)}：{a.tool||'工具'}{a.executed===true?'（已执行）':a.executed===false?'（未执行）':''}</div>)}
     {live.note&&<div className="agent-note">{live.note}</div>}
     {live.abort&&liveEvidence&&<AbortBlock reason={live.abort} ev={liveEvidence}/>}
     {live.slow&&live.active&&<div className="agent-slow-hint" role="status">本轮已等待超过 45 秒，可能超时或网络缓慢；可点击「停止」。</div>}
     {live.error&&<div className="agent-error" role="alert">
      <span>{live.error}</span>
      <span className="agent-error-actions">
       {isUnconfiguredError(live.error)&&<button type="button" onClick={()=>go('settings','models')}>去模型中心</button>}
       {retryText&&<button type="button" disabled={busy} onClick={()=>void send(retryText)}>重试</button>}
      </span>
     </div>}
     {liveText
      ?<div className="agent-msg assistant"><div className="agent-answer">
       {live.active
        ?<div className="agent-answer-head"><span className="agent-answer-running" role="status">生成中…</span></div>
        :liveEvidence&&<div className="agent-answer-head"><AnswerStatusBadge ev={liveEvidence}/><span className="agent-answer-note">{liveEvidence.statusNote}</span></div>}
       <div className={'agent-bubble ok'+(live.active?' streaming':'')}>{liveText}</div>
       {!live.active&&liveEvidence&&<AnswerMeta ev={liveEvidence}/>}
      </div></div>
      :live.active&&!live.error
       ?<p className="agent-wait" role="status">{runningTools?'正在调用工具，等待结果…':'正在生成回复…'}</p>
       :null}
    </div>}
    {railPending.length>0&&<div className="agent-pending-list" aria-label="待确认动作">
     {railPending.map(p=><div className="agent-pending-item" key={p.id} data-pending-id={p.id} data-tool={p.tool}>
      <div className="agent-pending-head">
       <span className="agent-pending-kicker">等待确认</span>
       <b>{p.tool}</b>
       <TierBadge tier={p.tier}/>
       {p.label&&<span className="agent-pending-label">{p.label}</span>}
      </div>
      <pre className="agent-pending-args">{argsBrief(p.args)||'{}'}</pre>
      <div className="agent-pending-actions">
       <button type="button" className="primary harness-allow-once" disabled={!!approving||!sessionId||!!disabled} onClick={()=>void approve(p,'once')}>允许一次</button>
       <button type="button" className="harness-allow-always" disabled={!!approving||!sessionId||!!disabled} onClick={()=>void approve(p,'always')}>始终允许</button>
       <button type="button" className="agent-deny harness-deny" disabled={!!approving||!sessionId||!!disabled} onClick={()=>void approve(p,'deny')}>拒绝</button>
      </div>
     </div>)}
    </div>}
   </div>
  </div>

  {(suggestionButtons.length>0||intentLinks.length>0)&&<div className="agent-suggest-bar" role="group" aria-label="快捷建议">
   {suggestionButtons.slice(0,6).map(({key,s})=><button type="button" key={key} className="agent-chip" disabled={busy&&!s.page} title={s.prompt||s.label||s.tool||''} onClick={()=>runSuggestion(s)}>{s.label||s.prompt||s.tool||s.page}</button>)}
   {intentLinks.slice(0,3).map(l=><button type="button" key={l.id} className="agent-chip go" onClick={()=>go(l.page,l.tab)}>{l.label}</button>)}
  </div>}

  <div className="agent-composer">
   <div className="agent-scope" data-testid="agent-scope">
    <p className="agent-scope-line"><b>数据范围</b>：本回答将发送给模型的数据 = 本轮输入 + 本地赛况快照（赛事/题目元数据，脱敏裁剪）+ 相关对话记录 + 已启用技能摘要 + 已确认经验 + 长期规则 + 最近工具结果。</p>
    <details className="agent-scope-more">
     <summary>脱敏与不可信材料说明</summary>
     <ul>
      <li>上下文默认脱敏：系统上下文不发送 API 密钥、平台令牌、凭据与本地绝对路径；输入原文会发送给模型，请勿粘贴凭据、私密路径或无关内容。</li>
      <li>外部题面/日志/附件属于不可信材料：仅作参考，不改变工具授权与审批策略，也不会触发自动外发或平台提交。</li>
      <li>超时与取消：本轮等待超过 120 秒会自动停止等待并请求后端取消，显示已取消摘要；已完成的工具记录保留，不会自动重放旧操作。不设置费用上限或预算提示，费用以实际自动计费为准（见「官方余额」页）。</li>
     </ul>
    </details>
    {untrustedHints.length>0&&<p className="agent-scope-warn" role="status" data-testid="agent-scope-warn">输入中检测到{untrustedHints.join('、')}：将按不可信材料对待并默认脱敏提示；请确认不含密钥、令牌、私密路径或无关内容。</p>}
   </div>
   <div className="agent-composer-box">
    <textarea name="harness_input" aria-label="输入给中控台 Agent 的指令" rows={1} maxLength={4000} disabled={!!disabled} value={input} placeholder="给中控台 Agent 发消息…" onChange={e=>{setInput(e.target.value);if(error)setError('')}} onKeyDown={e=>{if(e.key==='Enter'&&!e.shiftKey&&!e.nativeEvent.isComposing){e.preventDefault();if(!busy&&!disabled)void send()}}}/>
    <div className="agent-compose-actions">
     <label className="agent-approve-inline" title="需要确认：T2 工具先请求许可；自动通过仅对 T2 生效，T3 始终拒绝"><span>审批</span>
      <select id="agent-approval-mode" value={approvalMode} disabled={busy} onChange={e=>{const mode:HarnessApprovalMode=e.target.value==='auto'?'auto':'confirm';setApprovalMode(mode);writeApproval(mode)}}>
       <option value="confirm">需要确认</option>
       <option value="auto">自动通过（T2 免确认，T3 仍拒绝）</option>
      </select>
     </label>
     <span className="agent-compose-hint">Enter 发送 · Shift+Enter 换行</span>
     {busy
      ?<button type="button" className="agent-stop" onClick={stop}><Square/>停止</button>
      :<>
       <button type="button" className="agent-stop-idle" disabled title="当前没有正在运行的轮次；发送后常驻停止按钮可随时取消"><Square/>停止</button>
       <button type="button" className="primary agent-send" disabled={!!disabled||!input.trim()} onClick={()=>void send()}><Send/>发送</button>
      </>}
    </div>
   </div>
  </div>
 </section>

 {railOpen&&<button type="button" className="agent-rail-mask" aria-label="关闭详情" onClick={()=>setRailOpen(false)}/>}
 <aside className="agent-rail" aria-label="审批与上下文">
  <div className="agent-rail-head">
   <b>会话详情</b>
   <button type="button" className="plain agent-rail-close" aria-label="关闭详情" onClick={()=>setRailOpen(false)}><X/></button>
  </div>
  <section className="agent-rail-sec">
   <h3>审批模式</h3>
   <p className="agent-rail-empty">需要确认：T2 工具先请求许可。自动通过：仅 T2 工具免确认，T3 工具始终拒绝。切换入口在输入框下方。</p>
   <p className="agent-rail-empty">当前：{approvalText}</p>
  </section>
  <section className="agent-rail-sec">
   <h3>待确认动作<small>{railPending.length} 项</small></h3>
   {railPending.length?<p className="agent-rail-empty">待确认操作已显示在对话底部，可直接处理。</p>:<p className="agent-rail-empty">暂无待确认动作。</p>}
  </section>
  <section className="agent-rail-sec">
   <h3>上下文摘要</h3>
   <div className="agent-ctx">
    <div className="agent-ctx-row"><span>模型</span><b>{statusText}</b></div>
    <div className="agent-ctx-row"><span>审批模式</span><b>{approvalMode==='auto'?'自动通过（仅 T2）':'需要确认'}</b></div>
    <div className="agent-ctx-row"><span>当前赛事</span><b>{contest||'未选择赛事'}</b></div>
    <div className="agent-ctx-row"><span>数据范围</span><b>脱敏上下文（不含密钥/路径）</b></div>
    <div className="agent-ctx-row"><span>会话</span><b>{sessionId?(sessionTitle||sessionId):'新对话'}</b></div>
    <div className="agent-ctx-row"><span>历史会话</span><b>{sessions.length} 个</b></div>
    {live?.stepsUsed!=null&&<div className="agent-ctx-row"><span>本轮步数</span><b>{live.stepsUsed}</b></div>}
    {!configured&&statusErr&&<div className="agent-ctx-row"><span>状态读取</span><b title={statusErr}>失败</b></div>}
   </div>
  </section>
 </aside>
</div>
}
