import {useEffect,useMemo,useRef,useState} from 'react'
import {BookOpen,CircleAlert,Lightbulb,Plus,RefreshCw,Save,Send,Square,Wrench,X} from 'lucide-react'
import {api,time,type HarnessApproveResult,type HarnessChatResult,type HarnessEvent,type HarnessExperience,type HarnessExperienceList,type HarnessPendingAction,type HarnessSessionDetail,type HarnessSessionSummary,type HarnessSettingItem,type HarnessSettingsList,type HarnessSettingsSetResult,type HarnessSkill,type HarnessSkillList,type HarnessSkillLoad,type HarnessStatus,type HarnessStep,type HarnessToolInfo,type HarnessToolList} from './archive'
import {deriveAnswerEvidence,isNetworkError,scanUntrustedInput,type AnswerEvidence,type EvidenceApproval,type EvidencePending,type EvidenceTool} from './answer-evidence'
import './harness.css'

// ---------- 第 10 批：中控台内置 Harness Agent（顶栏「AI 指令」右侧抽屉） ----------
const LAST_SESSION_KEY='ccb.harness.lastSession'
const TABS=[['chat','对话'],['skills','技能'],['experience','经验'],['rules','规则']] as const
type HarnessTab=typeof TABS[number][0]
type Decision='once'|'always'|'deny'
type HarnessAbort={reason:'cancel'|'timeout'|'network';ev:AnswerEvidence;note:string}
const CHIPS:[string,string][]=[
 ['看赛况','看一下当前赛况和进度'],
 ['蜂群状态','蜂群当前状态如何'],
 ['BTFLy 状态','BTFLy 当前状态如何'],
 ['暂停观察','暂停观察'],
 ['恢复观察','恢复观察'],
 ['体检','做一次体检'],
 ['资料整理','用资料整理技能清理收件箱并给出变更清单'],
 ['赛况汇报','用赛况汇报技能给我一份简报'],
 ['难题转 BTFLy','把当前难题转 BTFLy'],
 ['赛后导出','用赛后导出技能整理交付清单'],
 ['写 WP 草稿','给 t1 写一份 WP 草稿'],
]

export type HarnessPanelProps={
 contest?:string;
 reload?:()=>Promise<void>|void;
 notify?:(message:string)=>void;
 onOpenSettings?:()=>void;
 onClose?:()=>void;
}

function errText(e:unknown):string{
 if(typeof e==='string')return e
 if(e instanceof Error)return e.message
 if(e&&typeof e==='object'&&'message' in e)return String((e as {message:unknown}).message)
 try{return String(e)}catch{return '未知错误'}
}
const isUnconfiguredError=(text:string)=>/尚未连接模型|未配置|未连接模型|console-ai|模型.*(连接|配置)/.test(text)
const readLast=():string=>{try{return localStorage.getItem(LAST_SESSION_KEY)||''}catch{return ''}}
const writeLast=(id:string)=>{try{if(id)localStorage.setItem(LAST_SESSION_KEY,id);else localStorage.removeItem(LAST_SESSION_KEY)}catch{}}
const tierOf=(tier:string|undefined,fallback?:string):'T0'|'T1'|'T2'=>{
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
function settingItem(list:HarnessSettingsList|undefined,key:string):HarnessSettingItem|undefined{
 const root=list?.settings&&typeof list.settings==='object'?list.settings:list
 for(const group of root?.groups??[]){
  for(const item of group?.items??[]){
   if(item&&item.key===key)return item
  }
 }
 return undefined
}

function TierBadge({tier}:{tier:string}){
 const t=tierOf(tier)
 return <span className={'harness-tier t'+t.slice(1)}>{t}</span>
}

function ToolCard({tool,tier,ok,summary,error,args,duration}:{tool:string;tier:string;ok:boolean;summary?:string;error?:string;args?:Record<string,unknown>;duration?:number}){
 const failed=!ok||!!error
 return <details className={'harness-tool '+(failed?'fail':'ok')} data-tool={tool} data-tier={tierOf(tier)}>
  <summary>
   <span className="harness-tool-name">{tool}</span>
   <TierBadge tier={tier}/>
   <span className="harness-tool-state">{failed?'失败':'成功'}</span>
   <span className="harness-tool-sum">{summary||error||'（无摘要）'}</span>
  </summary>
  <div className="harness-tool-body">
   {args&&Object.keys(args).length>0&&<pre className="harness-tool-args">{argsBrief(args,800)}</pre>}
   {failed?<p className="harness-fail">{error||summary||'执行失败'}</p>:<p className="harness-tool-detail">{summary||'已完成'}</p>}
   {duration!=null&&<small>耗时 {duration} ms</small>}
  </div>
 </details>
}
function HarnessAnswerMeta({ev}:{ev:AnswerEvidence}){
 return <>
  <div className="harness-answer-meta" data-testid="harness-answer-meta">
   <span className="harness-meta-item" data-meta="contest"><em>赛事</em>{ev.contest}</span>
   <span className="harness-meta-item" data-meta="data-time" title={ev.dataTimeNote||'最近一次成功工具记录时间'}><em>数据时间</em>{ev.dataTime?time(ev.dataTime):'未知'+(ev.dataTimeNote?'（'+ev.dataTimeNote+'）':'')}</span>
   <span className="harness-meta-item" data-meta="coverage"><em>覆盖题数</em>{ev.coverageText}</span>
   <span className="harness-meta-item" data-meta="basis"><em>依据</em>{ev.basis}</span>
  </div>
  <details className="harness-basis">
   <summary>查看原始记录/依据</summary>
   <div className="harness-basis-body">
    <p className="harness-basis-lead">依据来源：中控台会话事件与工具结果（非模型自述）；工具记录 {ev.tools.length} 条{ev.approvals.length?`、审批记录 ${ev.approvals.length} 条`:''}。</p>
    {ev.tools.map((t,i)=><div className="harness-basis-row" key={'hbt'+i} data-basis-tool={t.tool}>
     <span className={'harness-basis-kind '+(t.running?'run':t.ok?'ok':'fail')}>{t.running?'进行中':t.ok?'成功':'失败'}</span>
     <b>{t.tool}</b>
     <span className="harness-basis-tier">{t.tier||'未知级别'}</span>
     {t.ts!=null&&<time>{time(t.ts)}</time>}
     <span className="harness-basis-text">{t.error||t.summary||'（无摘要）'}</span>
     {t.args&&Object.keys(t.args).length>0&&<code className="harness-basis-args">{argsBrief(t.args,200)}</code>}
    </div>)}
    {ev.approvals.map((a,i)=><div className="harness-basis-row" key={'hba'+i}>
     <span className="harness-basis-kind">{a.executed===true?'已执行':a.executed===false?'未执行':'已处理'}</span>
     <b>{decisionLabel(a.decision)}</b>
     <span className="harness-basis-text">{a.tool||'工具'}</span>
    </div>)}
    {!ev.tools.length&&!ev.approvals.length&&<p className="harness-basis-empty">本轮没有工具或审批记录；回答为模型文本，未执行任何操作。</p>}
    <p className="harness-basis-foot">数据来源：本机档案工具记录；未覆盖或未知的字段不做推断补全。</p>
   </div>
  </details>
 </>
}
function HarnessAbortBlock({abort}:{abort:HarnessAbort}){
 const title=abort.reason==='timeout'?'等待超时，已停止等待':abort.reason==='network'?'网络中断，已停止等待':'已取消本轮'
 const unexecuted=abort.ev.unexecuted.length===1&&abort.ev.unexecuted[0].startsWith('无待确认')?['本轮未再执行新的工具操作（剩余步骤已停止）']:abort.ev.unexecuted
 return <div className="harness-turn-summary" data-abort={abort.reason} role="status">
  <b>{title}</b>
  {abort.note&&<p className="harness-turn-summary-note">{abort.note}</p>}
  <div className="harness-turn-summary-sec">
   <span>已完成的只读查询（{abort.ev.readOnly.length}）</span>
   {abort.ev.readOnly.length?<ul>{abort.ev.readOnly.map((x,i)=><li key={'hro'+i}>{x}</li>)}</ul>:<p>无</p>}
  </div>
  {abort.ev.executed.length>0&&<div className="harness-turn-summary-sec">
   <span>已执行的其他操作（{abort.ev.executed.length}）</span>
   <ul>{abort.ev.executed.map((x,i)=><li key={'hex'+i}>{x}</li>)}</ul>
  </div>}
  <div className="harness-turn-summary-sec">
   <span>未执行的操作</span>
   <ul>{unexecuted.map((x,i)=><li key={'hun'+i}>{x}</li>)}</ul>
  </div>
  <small>重新打开或切换会话只会读取已有记录，不会重放本轮操作。</small>
 </div>
}

export function HarnessPanel({contest,reload,notify,onOpenSettings,onClose}:HarnessPanelProps){
 const [tab,setTab]=useState<HarnessTab>('chat')
 const [status,setStatus]=useState<HarnessStatus|null>(null)
 const [statusErr,setStatusErr]=useState('')
 const [tools,setTools]=useState<Record<string,HarnessToolInfo>>({})
 const [sessions,setSessions]=useState<HarnessSessionSummary[]>([])
 const [sessionId,setSessionId]=useState('')
 const [sessionTitle,setSessionTitle]=useState('')
 const [events,setEvents]=useState<HarnessEvent[]>([])
 const [pendingLabels,setPendingLabels]=useState<Record<string,string>>({})
 const [sessionLoading,setSessionLoading]=useState(false)
 const [input,setInput]=useState('')
 const [busy,setBusy]=useState(false)
 const [pendingUser,setPendingUser]=useState('')
 const [error,setError]=useState('')
 const [notice,setNotice]=useState('')
 const [approving,setApproving]=useState('')
 const [skills,setSkills]=useState<HarnessSkill[]>([])
 const [skillsLoading,setSkillsLoading]=useState(false)
 const [skillBusy,setSkillBusy]=useState('')
 const [skillView,setSkillView]=useState<{name:string;content:string;source?:string}|null>(null)
 const [experiences,setExperiences]=useState<HarnessExperience[]>([])
 const [expLoading,setExpLoading]=useState(false)
 const [expSaving,setExpSaving]=useState('')
 const [newScope,setNewScope]=useState('global')
 const [newTrigger,setNewTrigger]=useState('')
 const [newLesson,setNewLesson]=useState('')
 const [rulesText,setRulesText]=useState('')
 const [rulesReady,setRulesReady]=useState(false)
 const [rulesLoading,setRulesLoading]=useState(false)
 const [rulesSaving,setRulesSaving]=useState(false)
 const [rulesMsg,setRulesMsg]=useState<{ok:boolean;text:string}|null>(null)
 const [slow,setSlow]=useState(false)
 const [abort,setAbort]=useState<HarnessAbort|null>(null)
 const sessionRef=useRef('')
 const busyRef=useRef(false)
 const approvingRef=useRef('')
 const stoppedRef=useRef(false)
 const slowTimerRef=useRef<number|undefined>(undefined)
 const watchdogRef=useRef<number|undefined>(undefined)
 const reqRef=useRef(0)
 const messagesRef=useRef<HTMLDivElement|null>(null)
 function clearSlowTimer(){
  if(slowTimerRef.current!=null){window.clearTimeout(slowTimerRef.current);slowTimerRef.current=undefined}
 }
 function clearWatchdog(){
  if(watchdogRef.current!=null){window.clearTimeout(watchdogRef.current);watchdogRef.current=undefined}
 }

 async function refreshStatus(){
  try{
   const v=await api<HarnessStatus>('harness-status','{}')
   if(v&&typeof v==='object'){setStatus(v);setStatusErr('')}
  }catch(e){setStatusErr(errText(e))}
 }
 async function refreshSessions(){
  try{
   const v=await api<{ok?:boolean;sessions?:HarnessSessionSummary[]}>('harness-session-list','{}')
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
  }catch{/* 工具目录只用于补充中文名与级别，失败不打断 */}
 }
 function resetSession(){
  clearSlowTimer()
  clearWatchdog()
  reqRef.current+=1
  stoppedRef.current=false
  setSlow(false)
  setAbort(null)
  sessionRef.current=''
  setSessionId('')
  setSessionTitle('')
  setEvents([])
  setPendingLabels({})
  setPendingUser('')
  setInput('')
  setError('')
  setNotice('')
  writeLast('')
 }
 async function loadSession(id:string,silent=false):Promise<boolean>{
  if(!id){resetSession();return true}
  clearSlowTimer()
  clearWatchdog()
  reqRef.current+=1
  stoppedRef.current=false
  setSlow(false)
  setAbort(null)
  setSessionLoading(true)
  try{
   const v=await api<HarnessSessionDetail>('harness-session',JSON.stringify({id}))
   const sid=typeof v?.id==='string'&&v.id?v.id:id
   sessionRef.current=sid
   setSessionId(sid)
   setSessionTitle(typeof v?.title==='string'?v.title:'')
   setEvents(normalizeEvents(v?.events))
   writeLast(sid)
   setError('')
   return true
  }catch(e){
   if(!silent)setError('加载会话失败：'+errText(e))
   else writeLast('')
   return false
  }finally{setSessionLoading(false)}
 }
 async function doReload(){
  if(!reload)return
  try{await reload()}
  catch(e){setError('刷新档案失败：'+errText(e))}
 }

 useEffect(()=>{
  let alive=true
  void (async()=>{
   try{
    const v=await api<HarnessStatus>('harness-status','{}')
    if(alive&&v&&typeof v==='object'){setStatus(v);setStatusErr('')}
   }catch(e){if(alive)setStatusErr(errText(e))}
  })()
  void refreshSessions()
  void refreshTools()
  const last=readLast()
  if(last)void loadSession(last,true)
  return ()=>{alive=false;clearSlowTimer();clearWatchdog();reqRef.current+=1}
  // eslint-disable-next-line react-hooks/exhaustive-deps
 },[])

 function switchTab(next:HarnessTab){
  setTab(next)
  setError('')
  setNotice('')
 }
 useEffect(()=>{
  if(tab==='skills')void loadSkills()
  else if(tab==='experience')void loadExperiences()
  else if(tab==='rules')void loadRules()
  // eslint-disable-next-line react-hooks/exhaustive-deps
 },[tab])

 useEffect(()=>{
  const el=messagesRef.current
  if(el)el.scrollTop=el.scrollHeight
 },[events,pendingUser,busy,sessionId])

 useEffect(()=>{
  if(!onClose)return
  const onKey=(e:KeyboardEvent)=>{
   if(e.key==='Escape'){e.stopPropagation();onClose()}
  }
  window.addEventListener('keydown',onKey,true)
  return ()=>window.removeEventListener('keydown',onKey,true)
 },[onClose])

 async function approve(p:{id:string;tool:string},decision:Decision){
  const sid=sessionRef.current
  if(!sid||approvingRef.current)return
  approvingRef.current=p.id
  setApproving(p.id)
  setError('')
  setNotice('')
  try{
   const v=await api<HarnessApproveResult>('harness-approve',JSON.stringify({session:sid,id:p.id,decision}))
   if(v&&v.ok===false)throw new Error(v.error||'确认操作失败')
   if(v?.result&&v.result.ok===false)setError('工具执行失败：'+(v.result.error||v.result.summary||'未知错误'))
   try{
    const s=await api<HarnessSessionDetail>('harness-session',JSON.stringify({id:sid}))
    if(s&&typeof s.id==='string')setSessionId(s.id)
    if(typeof s?.title==='string')setSessionTitle(s.title)
    setEvents(normalizeEvents(s?.events))
   }catch(e){setError('刷新会话失败：'+errText(e))}
   await doReload()
   void refreshSessions()
   void refreshStatus()
  }catch(e){
   setError('确认操作失败：'+errText(e))
  }finally{
   approvingRef.current=''
   setApproving('')
  }
 }

 function stop(){
  const sid=sessionRef.current
  if(!sid){setNotice('正在创建会话，请稍候再试。');return}
  stoppedRef.current=true
  setNotice('已发送停止请求，等待当前轮次结束…')
  void api<{ok?:boolean}>('harness-cancel',JSON.stringify({session:sid}))
   .catch(e=>setError('停止失败：'+errText(e)))
 }

 async function send(override?:string){
  const raw=(override??input).trim()
  if(!raw||busyRef.current)return
  if(raw.length>4000){setError('指令过长：单条最多 4000 字。');return}
  busyRef.current=true
  stoppedRef.current=false
  const my=++reqRef.current
  setAbort(null)
  setSlow(false)
  clearSlowTimer()
  clearWatchdog()
  slowTimerRef.current=window.setTimeout(()=>{if(busyRef.current&&reqRef.current===my)setSlow(true)},45000)
  // C15：120 秒超时自动中止等待（不伪造成功）；不能真正取消后端时至少停止等待并明文状态，迟到的结果不再写回。
  watchdogRef.current=window.setTimeout(()=>{
   if(!busyRef.current||reqRef.current!==my)return
   reqRef.current+=1
   clearSlowTimer();clearWatchdog()
   stoppedRef.current=true
   busyRef.current=false
   const evid=deriveAnswerEvidence({tools:[],pending:[],fallbackContest:contest})
   setAbort({reason:'timeout',ev:evid,note:'等待超过 120 秒：已停止等待并请求后端取消本轮。后端可能仍在执行；已完成的记录会保留在本机，迟到的结果不会自动补写，也不会重放旧操作。'})
   setNotice('等待超过 120 秒：已停止等待并发送取消请求。')
   setSlow(false)
   setPendingUser('')
   setBusy(false)
   const sid=sessionRef.current
   if(sid)void api<{ok?:boolean}>('harness-cancel',JSON.stringify({session:sid})).catch(()=>{})
  },120000)
  setBusy(true)
  setError('')
  setNotice('')
  setPendingUser(raw)
  setInput('')
  const payload:{text:string;session?:string}={text:raw}
  const current=sessionRef.current
  if(current)payload.session=current
  try{
   const v=await api<HarnessChatResult>('harness-chat',JSON.stringify(payload))
   if(reqRef.current!==my)return
   if(v&&v.ok===false)throw new Error(v.error||'对话失败')
   const sid=typeof v?.session==='string'&&v.session?v.session:current
   if(sid&&sid!==sessionRef.current){
    sessionRef.current=sid
    setSessionId(sid)
    writeLast(sid)
   }
   if(Array.isArray(v?.pending)&&v.pending.length){
    setPendingLabels(prev=>{
     const next={...prev}
     for(const p of v.pending??[])if(p&&p.id&&p.label)next[p.id]=p.label
     return next
    })
   }
   let loaded=false
   if(sid){
    try{
     const s=await api<HarnessSessionDetail>('harness-session',JSON.stringify({id:sid}))
     setEvents(normalizeEvents(s?.events))
     setSessionTitle(typeof s?.title==='string'?s.title:'')
     loaded=true
    }catch{loaded=false}
   }
   if(!loaded){
    const steps:HarnessStep[]=Array.isArray(v?.steps)?v.steps:[]
    const pending:HarnessPendingAction[]=Array.isArray(v?.pending)?v.pending:[]
    setEvents(prev=>{
     const next=[...prev]
     next.push({type:'user',text:raw,ts:Date.now()})
     for(const st of steps){
      next.push({type:'tool',tool:st.tool,tier:st.tier,ok:st.ok,summary:st.summary,error:st.error,duration_ms:st.duration_ms,args:st.args,ts:Date.now()})
     }
     if(v?.reply)next.push({type:'assistant',text:v.reply,ts:Date.now()})
     for(const p of pending)next.push({type:'pending',id:p.id,tool:p.tool,args:p.args,tier:p.tier,label:p.label,ts:Date.now()})
     return next
    })
   }
   const steps:HarnessStep[]=Array.isArray(v?.steps)?v.steps:[]
   if(stoppedRef.current){
    const pendingList:HarnessPendingAction[]=Array.isArray(v?.pending)?v.pending:[]
    const evid=deriveAnswerEvidence({
     tools:steps.map((st,i)=>({tool:st.tool,tier:String(st.tier||tools[st.tool]?.tier||''),ok:st.ok!==false&&!st.error,summary:st.summary,error:st.error,args:st.args,duration_ms:st.duration_ms})),
     pending:pendingList.map(p=>({id:p.id,tool:p.tool,label:p.label,tier:p.tier})),
     fallbackContest:contest,
    })
    setAbort({reason:'cancel',ev:evid,note:'已请求停止：本轮已返回的执行记录如下；未执行操作不会自动重放。'})
   }
   const executed=steps.some(st=>st&&st.ok===true&&(tierOf(st.tier)==='T1'||tierOf(st.tier)==='T2'))
   if(executed)await doReload()
   void refreshSessions()
   void refreshStatus()
  }catch(e){
   if(reqRef.current!==my)return
   const base=errText(e)
   setError(isNetworkError(base)?`网络中断或超时：${base}。已停止等待；重新打开会话不会重放旧操作。`:base)
   setInput(raw)
  }finally{
   if(reqRef.current===my){
    clearSlowTimer()
    clearWatchdog()
    setSlow(false)
    stoppedRef.current=false
    setPendingUser('')
    setNotice('')
    setBusy(false)
    busyRef.current=false
   }
  }
 }

 function runChip(text:string){
  if(busyRef.current)return
  setInput(text)
  void send(text)
 }

 function applySkill(s:HarnessSkill){
  if(busyRef.current)return
  const text='使用技能 '+s.name+'：'+(s.description||'')
  setTab('chat')
  setInput(text)
  void send(text)
 }

 async function loadSkills(){
  setSkillsLoading(true)
  try{
   const v=await api<HarnessSkillList>('skill-list','{}')
   setSkills(Array.isArray(v?.skills)?v.skills:[])
  }catch(e){setError('读取技能失败：'+errText(e))}
  finally{setSkillsLoading(false)}
 }
 async function toggleSkill(s:HarnessSkill,enabled:boolean){
  if(skillBusy)return
  setSkillBusy(s.name)
  setError('')
  try{
   await api<{ok?:boolean;error?:string}>('skill-save',JSON.stringify({name:s.name,enabled}))
   setSkills(list=>list.map(x=>x.name===s.name?{...x,enabled}:x))
  }catch(e){setError('保存技能启用状态失败：'+errText(e))}
  finally{setSkillBusy('')}
 }
 async function viewSkill(name:string){
  setError('')
  try{
   const v=await api<HarnessSkillLoad>('skill-load',JSON.stringify({name}))
   setSkillView({name:typeof v?.name==='string'&&v.name?v.name:name,content:typeof v?.content==='string'?v.content:'',source:v?.source})
  }catch(e){setError('读取技能内容失败：'+errText(e))}
 }

 async function loadExperiences(){
  setExpLoading(true)
  try{
   const v=await api<HarnessExperienceList>('experience-list','{}')
   setExperiences(Array.isArray(v?.experiences)?v.experiences:[])
  }catch(e){setError('读取经验失败：'+errText(e))}
  finally{setExpLoading(false)}
 }
 async function saveExperience(payload:Record<string,unknown>,key:string){
  if(expSaving)return
  setExpSaving(key)
  setError('')
  try{
   const v=await api<{ok?:boolean;error?:string}>('experience-save',JSON.stringify(payload))
   if(v&&v.ok===false)throw new Error(v.error||'保存经验失败')
   await loadExperiences()
   void refreshStatus()
  }catch(e){setError('保存经验失败：'+errText(e))}
  finally{setExpSaving('')}
 }
 async function addExperience(){
  const scope=newScope.trim()||'global'
  const trigger=newTrigger.trim()
  const lesson=newLesson.trim()
  if(!trigger||!lesson){setError('请填写触发条件与经验内容。');return}
  if(expSaving)return
  setExpSaving('new')
  setError('')
  try{
   const v=await api<{ok?:boolean;error?:string}>('experience-save',JSON.stringify({scope,trigger,lesson,confidence:'confirmed'}))
   if(v&&v.ok===false)throw new Error(v.error||'保存经验失败')
   setNewTrigger('')
   setNewLesson('')
   await loadExperiences()
   void refreshStatus()
  }catch(e){setError('保存经验失败：'+errText(e))}
  finally{setExpSaving('')}
 }

 async function loadRules(){
  setRulesLoading(true)
  setRulesMsg(null)
  try{
   const v=await api<HarnessSettingsList>('settings-list','{}')
   const item=settingItem(v,'agent.rules')
   setRulesText(typeof item?.value==='string'?item.value:item?.value==null?'':String(item.value))
   setRulesReady(true)
   if(!item)setRulesMsg({ok:false,text:'设置中未找到 agent.rules 项。'})
  }catch(e){
   setRulesReady(false)
   setRulesMsg({ok:false,text:'读取规则失败：'+errText(e)})
  }finally{setRulesLoading(false)}
 }
 async function saveRules(){
  if(rulesSaving)return
  setRulesSaving(true)
  setRulesMsg(null)
  try{
   const v=await api<HarnessSettingsSetResult>('settings-set',JSON.stringify({key:'agent.rules',value:rulesText}))
   const results=Array.isArray(v?.results)?v.results:[]
   const bad=results.find(r=>r&&r.key==='agent.rules'&&r.ok===false)||results.find(r=>r&&r.ok===false)
   if(v?.ok===false||bad){
    const msg=bad?.error||v?.error||'保存规则失败'
    setRulesMsg({ok:false,text:'保存失败：'+msg})
   }else{
    setRulesMsg({ok:true,text:'规则已保存。'})
   }
  }catch(e){
   setRulesMsg({ok:false,text:'保存失败：'+errText(e)})
  }finally{setRulesSaving(false)}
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
  const cache=new Map<string,AnswerEvidence>()
  const evidenceAt=(i:number)=>{
   let start=-1
   for(const s of starts){if(s<=i)start=s;else break}
   let end=events.length
   for(const s of starts){if(s>i){end=s;break}}
   const key=start+':'+end
   const cached=cache.get(key)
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
   cache.set(key,ev)
   return ev
  }
  events.forEach((e,i)=>{if(e.type==='assistant'||e.type==='done')map.set(i,evidenceAt(i))})
  return map
 },[events,tools,contest])

 const untrustedHints=useMemo(()=>scanUntrustedInput(input),[input])

 const model=status?.model
 const configured=!!(model&&model.configured)
 const modelLabel=model?.model||model?.interface||'模型'
 const verified=model?.verified===true
 const statusText=status?(configured?(verified?'已连接 '+modelLabel+' · 已验证':'已连接 '+modelLabel+' · 未验证'):'模型未连接'):(statusErr?'状态未知':'正在检查模型…')

 function priorAssistantText(index:number){
  for(let j=index-1;j>=0;j--)if(events[j].type==='assistant')return events[j].text||''
  return ''
 }

 function renderEvent(e:HarnessEvent,i:number){
  if(e.type==='user'){
   if(!e.text)return null
   return <div className="harness-msg harness-msg-user" key={'ev'+i}><div className="harness-bubble">{e.text}</div></div>
  }
  if(e.type==='assistant'){
   if(!e.text)return null
   {const evidence=eventEvidence.get(i);return <div className="harness-msg harness-msg-assistant" key={'ev'+i}><div className="harness-answer">
    {evidence&&<div className="harness-answer-head"><span className={'harness-answer-status s-'+evidence.statusKey} data-status={evidence.status} aria-label={'回答状态：'+evidence.status} title={evidence.statusNote}>{evidence.status}</span><span className="harness-answer-note">{evidence.statusNote}</span></div>}
    <div className="harness-bubble">{e.text}</div>
    {evidence&&<HarnessAnswerMeta ev={evidence}/>}
   </div></div>}
  }
  if(e.type==='done'){
   const text=e.text||''
   if(!text||text===priorAssistantText(i))return null
   const evidence=eventEvidence.get(i)
   return <div className="harness-msg harness-msg-assistant" key={'ev'+i}><div className="harness-answer">
    {evidence&&<div className="harness-answer-head"><span className={'harness-answer-status s-'+evidence.statusKey} data-status={evidence.status} aria-label={'回答状态：'+evidence.status} title={evidence.statusNote}>{evidence.status}</span><span className="harness-answer-note">{evidence.statusNote}</span></div>}
    <div className="harness-bubble">{text}</div>
    {evidence&&<HarnessAnswerMeta ev={evidence}/>}
   </div></div>
  }
  if(e.type==='tool'){
   const tool=e.tool||'工具'
   const tier=tierOf(e.tier,tools[tool]?.tier)
   return <ToolCard key={'ev'+i} tool={tool} tier={tier} ok={e.ok!==false} summary={e.summary||''} error={e.error} args={e.args} duration={e.duration_ms}/>
  }
  if(e.type==='pending'){
   if(!e.id)return null
   if(handledPending.has(e.id))return null
   const tool=e.tool||'工具'
   const label=e.label||pendingLabels[e.id]||tools[tool]?.label||''
   const tier=tierOf(e.tier,tools[tool]?.tier)
   const argsText=argsBrief(e.args)||'{}'
   return <div className="harness-pending" key={'ev'+i} data-pending-id={e.id} data-tool={tool}>
    <div className="harness-pending-head">
     <b>{tool}</b>
     <TierBadge tier={tier}/>
     {label&&<span className="harness-pending-label">{label}</span>}
    </div>
    <pre className="harness-pending-args">{argsText}</pre>
    <div className="harness-pending-actions">
     <button type="button" className="primary harness-allow-once" disabled={approving===e.id||!sessionId} onClick={()=>void approve({id:e.id!,tool},'once')}>允许一次</button>
     <button type="button" className="harness-allow-always" disabled={approving===e.id||!sessionId} onClick={()=>void approve({id:e.id!,tool},'always')}>始终允许</button>
     <button type="button" className="harness-deny" disabled={approving===e.id||!sessionId} onClick={()=>void approve({id:e.id!,tool},'deny')}>拒绝</button>
    </div>
   </div>
  }
  if(e.type==='approval'){
   const dec=decisionLabel(e.decision)
   const exec=e.executed===true?'（已执行）':e.executed===false?'（未执行）':''
   return <div className="harness-approval" key={'ev'+i}>{dec}：{e.tool||'工具'}{exec}</div>
  }
  if(e.type==='note'){
   if(!e.text)return null
   return <div className="harness-note" key={'ev'+i}>{e.text}</div>
  }
  return null
 }

 const extSession=!!sessionId&&!sessions.some(s=>s.id===sessionId)

 return <div className="harness-backdrop" onMouseDown={e=>{if(e.target===e.currentTarget)onClose?.()}}>
  <aside className="harness-drawer" role="dialog" aria-label="中控台 Agent" data-testid="harness-panel" data-contest={contest||''} onMouseDown={e=>e.stopPropagation()}>
   <header className="harness-head">
    <div className="harness-head-main">
     <h2 className="harness-title">中控台 Agent</h2>
     <span className={'harness-status '+(configured?'on':'off')} data-testid="harness-status" title={statusErr||undefined}>{statusText}</span>
    </div>
    <button type="button" className="plain harness-close" aria-label="关闭中控台 Agent" onClick={()=>onClose?.()}><X/></button>
   </header>
   <div className="harness-tabs" role="tablist" aria-label="中控台 Agent 页签">
    {TABS.map(([id,label])=><button type="button" key={id} role="tab" aria-selected={tab===id} className="harness-tab" onClick={()=>switchTab(id)}>{label}</button>)}
   </div>
   {error&&<div className="harness-error" role="alert">
    <span>{error}</span>
    {isUnconfiguredError(error)&&onOpenSettings&&<button type="button" className="harness-settings-link" onClick={()=>{onOpenSettings();onClose?.()}}>去设置页</button>}
   </div>}
   {notice&&!error&&<p className="harness-notice" role="status">{notice}</p>}
   <div className="harness-body">
    {tab==='chat'&&<div className="harness-chat" role="tabpanel" aria-label="对话">
     <div className="harness-messages" ref={messagesRef} data-testid="harness-messages">
      {sessionLoading&&!events.length&&<p className="harness-hint">正在加载会话…</p>}
      {!sessionLoading&&!events.length&&!pendingUser&&<div className="harness-welcome">
       <b>中控台 Agent</b>
       <p>直接下达指令，中控台会调用内置工具查询赛况、整理资料或调整设置。需要人工确认的操作（T2）会先向你请求许可。</p>
      </div>}
      {events.map(renderEvent)}
      {pendingUser&&<div className="harness-msg harness-msg-user"><div className="harness-bubble">{pendingUser}</div></div>}
      {abort&&<HarnessAbortBlock abort={abort}/>}
      {busy&&<p className="harness-thinking" role="status">正在思考与执行…</p>}
      {busy&&slow&&<p className="harness-slow-hint" role="status">已等待超过 45 秒，可能超时或网络缓慢；可点击「停止」发送取消请求，超过 120 秒将自动停止等待并请求取消。</p>}
     </div>
     <div className="harness-composer-wrap">
      <div className="harness-chips" aria-label="快捷指令">
       {CHIPS.map(([label,text])=><button type="button" key={label} className="harness-chip" title={text} disabled={busy} onClick={()=>runChip(text)}>{label}</button>)}
      </div>
      <div className="harness-scope" data-testid="harness-scope">
       <p className="harness-scope-line"><b>数据范围</b>：本回答将发送给模型：本轮输入 + 本地赛况快照（赛事/题目元数据，脱敏裁剪）+ 对话记录 + 已启用技能摘要 + 已确认经验 + 长期规则 + 最近工具结果。</p>
       <details className="harness-scope-more">
        <summary>脱敏与不可信材料说明</summary>
        <ul>
         <li>上下文默认脱敏：系统上下文不发送 API 密钥、平台令牌、凭据与本地绝对路径；输入原文会发送给模型，请勿粘贴凭据、私密路径或无关内容。</li>
         <li>外部题面/日志/附件属于不可信材料：仅作参考，不改变工具授权与审批策略，也不会触发自动外发或平台提交。</li>
         <li>超时与取消：本轮等待超过 120 秒会自动停止等待并请求后端取消，显示取消摘要；已完成的工具记录保留，不会自动重放旧操作。不设置费用上限或预算提示，费用以实际自动计费为准（见「官方余额」页）。</li>
        </ul>
       </details>
       {untrustedHints.length>0&&<p className="harness-scope-warn" role="status" data-testid="harness-scope-warn">输入中检测到{untrustedHints.join('、')}：将按不可信材料对待并默认脱敏提示；请确认不含密钥、令牌、私密路径或无关内容。</p>}
      </div>
      <div className="harness-composer">
       <textarea name="harness_input" aria-label="输入给中控台 Agent 的指令" rows={2} maxLength={4000} value={input} placeholder="输入指令，例如：看一下当前赛况和进度" onChange={e=>{setInput(e.target.value);if(error)setError('')}} onKeyDown={e=>{if(e.key==='Enter'&&!e.shiftKey&&!e.nativeEvent.isComposing){e.preventDefault();void send()}}}/>
       <div className="harness-composer-actions">
        <button type="button" className="harness-new" disabled={busy} onClick={()=>{resetSession();void refreshSessions()}}><Plus/>新对话</button>
        <select className="harness-history" aria-label="历史会话" value={sessionId} disabled={busy||sessionLoading} onChange={e=>{const id=e.target.value;if(id&&id!==sessionId)void loadSession(id)}}>
         <option value="">历史会话</option>
         {extSession&&<option value={sessionId}>{sessionTitle||sessionId}</option>}
         {sessions.map(s=><option key={s.id} value={s.id} title={s.updated_ms!=null?time(s.updated_ms):undefined}>{s.title||s.id}</option>)}
        </select>
        {busy
         ?<button type="button" className="harness-stop" onClick={stop}><Square/>停止</button>
         :<>
          <button type="button" className="harness-stop-idle" disabled title="当前没有正在运行的轮次；发送后可随时停止"><Square/>停止</button>
          <button type="button" className="primary harness-send" onClick={()=>void send()}><Send/>发送</button>
         </>}
       </div>
      </div>
     </div>
    </div>}
    {tab==='skills'&&<div className="harness-pane" role="tabpanel" aria-label="技能" data-testid="harness-skills">
     <div className="harness-pane-head">
      <p className="harness-hint">内置技能与自建技能。可启用/停用，或查看全文并直接用于当前对话。</p>
      <button type="button" className="plain harness-refresh" disabled={skillsLoading} onClick={()=>void loadSkills()}><RefreshCw/>刷新</button>
     </div>
     {skillsLoading&&!skills.length&&<p className="harness-hint">正在读取技能…</p>}
     {!skillsLoading&&!skills.length&&<p className="harness-hint">暂无技能。</p>}
     {skills.map(s=>{
      const enabled=s.enabled!==false
      const source=s.source==='user'?'自建':'内置'
      const open=skillView?.name===s.name
      return <article key={s.name} className="harness-skill" data-skill={s.name}>
       <header className="harness-skill-head">
        <div className="harness-skill-title">
         <Wrench/>
         <b>{s.name}</b>
         <span className={'harness-source '+(s.source==='user'?'user':'builtin')}>{source}</span>
         {s.risk&&<span className="harness-badge">{s.risk}</span>}
        </div>
        <label className="harness-check"><input type="checkbox" checked={enabled} disabled={skillBusy===s.name} onChange={e=>void toggleSkill(s,e.target.checked)}/><span>启用</span></label>
       </header>
       {s.description&&<p className="harness-skill-desc">{s.description}</p>}
       {s.trigger&&<p className="harness-hint">触发：{s.trigger}</p>}
       <div className="harness-row-actions">
        <button type="button" className="harness-view" onClick={()=>void viewSkill(s.name)}><BookOpen/>查看</button>
        <button type="button" className="harness-use" disabled={busy} onClick={()=>applySkill(s)}><Send/>用此技能</button>
       </div>
       {open&&<pre className="harness-skill-body">{skillView?.content||''}</pre>}
      </article>
     })}
    </div>}
    {tab==='experience'&&<div className="harness-pane" role="tabpanel" aria-label="经验" data-testid="harness-experience">
     <div className="harness-pane-head">
      <p className="harness-hint">已确认的经验会注入对话上下文；候选经验需采纳后才会生效。</p>
      <button type="button" className="plain harness-refresh" disabled={expLoading} onClick={()=>void loadExperiences()}><RefreshCw/>刷新</button>
     </div>
     {expLoading&&!experiences.length&&<p className="harness-hint">正在读取经验…</p>}
     {!expLoading&&!experiences.length&&<p className="harness-hint">暂无经验，可在下方新增。</p>}
     {experiences.map(e=>{
      const confirmed=e.confidence==='confirmed'
      const enabled=e.enabled!==false
      return <article key={e.id} className="harness-experience" data-experience={e.id}>
       <header className="harness-exp-head">
        <div className="harness-exp-title">
         <Lightbulb/>
         <span className={'harness-conf '+(confirmed?'confirmed':'candidate')}>{confirmed?'已确认':'候选'}</span>
         <span className="harness-badge">{e.scope||'global'}</span>
        </div>
        <label className="harness-check"><input type="checkbox" checked={enabled} disabled={expSaving===e.id+'en'} onChange={ev=>void saveExperience({id:e.id,enabled:ev.target.checked},e.id+'en')}/><span>启用</span></label>
       </header>
       <p className="harness-exp-trigger"><span>触发</span>{e.trigger||'—'}</p>
       <p className="harness-exp-lesson">{e.lesson||''}</p>
       {!confirmed&&<div className="harness-row-actions">
        <button type="button" className="primary harness-adopt" disabled={expSaving===e.id+'adopt'} onClick={()=>void saveExperience({id:e.id,confidence:'confirmed'},e.id+'adopt')}>采纳</button>
        <button type="button" className="harness-ignore" disabled={expSaving===e.id+'ign'} onClick={()=>void saveExperience({id:e.id,enabled:false},e.id+'ign')}>忽略</button>
       </div>}
      </article>
     })}
     <section className="harness-exp-form">
      <h3>新增经验</h3>
      <label>范围<input name="scope" value={newScope} maxLength={60} onChange={e=>setNewScope(e.target.value)} placeholder="global"/></label>
      <label>触发条件<input name="trigger" value={newTrigger} maxLength={300} onChange={e=>setNewTrigger(e.target.value)} placeholder="何时适用，例如：导出交付前"/></label>
      <label>经验内容<textarea name="lesson" rows={3} maxLength={500} value={newLesson} onChange={e=>setNewLesson(e.target.value)} placeholder="要记住的做法或教训"/></label>
      <div className="harness-row-actions">
       <button type="button" className="primary harness-exp-save" disabled={expSaving==='new'} onClick={()=>void addExperience()}><Save/>{expSaving==='new'?'保存中…':'保存'}</button>
      </div>
     </section>
    </div>}
    {tab==='rules'&&<div className="harness-pane" role="tabpanel" aria-label="规则" data-testid="harness-rules">
     <p className="harness-hint">长期规则保存在设置项 agent.rules，会注入每轮对话上下文。仅在本页修改。</p>
     {rulesLoading&&!rulesReady&&<p className="harness-hint">正在读取规则…</p>}
     {rulesReady&&<>
      <textarea className="harness-rules" name="harness_rules" aria-label="长期规则" rows={14} value={rulesText} spellCheck={false} onChange={e=>{setRulesText(e.target.value);if(rulesMsg)setRulesMsg(null)}} placeholder="每行一条规则，例如：原件只读，只新增、可撤销。"/>
      <div className="harness-row-actions">
       <button type="button" className="primary harness-rules-save" disabled={rulesSaving} onClick={()=>void saveRules()}><Save/>{rulesSaving?'保存中…':'保存'}</button>
       <button type="button" className="plain harness-rules-reload" disabled={rulesSaving} onClick={()=>void loadRules()}><RefreshCw/>重新读取</button>
      </div>
     </>}
     {!rulesLoading&&!rulesReady&&<p className="harness-hint">尚未读取规则。</p>}
     {rulesMsg&&<p className={rulesMsg.ok?'harness-ok':'harness-fail'} role={rulesMsg.ok?'status':'alert'}>{rulesMsg.text}</p>}
     {status?.model&&!configured&&<p className="harness-hint"><CircleAlert/> 中控台模型尚未连接，规则可先保存；对话前请先到设置页连接模型。</p>}
    </div>}
   </div>
  </aside>
 </div>
}
