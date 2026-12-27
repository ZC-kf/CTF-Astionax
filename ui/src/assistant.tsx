import {useEffect,useRef,useState} from 'react'
import {Sparkles,ShieldCheck} from 'lucide-react'
import {api,type Snapshot,type Task,type Watch,type Contest,type StorageInfo,type ConsoleAiResult} from './archive'
import type {ModelsInfo,AppStatus} from './models'
import type {ContestPlanView,RecoverySummary} from './contest'

// ---------- 总览「AI 调度助手」：只读建议（人工确认） + 自动调度（AI 操控，白名单本地动作） ----------
// 第 37 条：取消预算告警与低额手工钱包提示；未解出（unsolved）不计入待人工复核。
type RecordingBrief={label:string;alert?:boolean;remaining?:number|null}

type AssistantInput={
 snapshot?:Snapshot|null;
 contest?:Contest;
 tasks:Task[];
 watchers:Watch[];
 clock:string;
 recording?:RecordingBrief;
 plan?:ContestPlanView|null;
 recovery?:RecoverySummary|null;
 freeBytes?:number|null;
}

const pathPattern=/[A-Za-z]:[\\/][^\s，。；;、"'<>|]+/g
const safeText=(value:string)=>value.replace(pathPattern,'[路径已省略]').slice(0,160)
const clip=(value:string,max:number)=>{
 const text=String(value)
 return text.length>max?text.slice(0,max)+'…':text
}

// 组装紧凑本地赛况摘要：只带计数、状态与错误摘要，不带文件路径、密钥或平台令牌。
export function buildAssistantContext(input:AssistantInput):Record<string,unknown>{
 const {contest,tasks,watchers,clock,recording,plan,recovery,freeBytes,snapshot}=input
 const total=tasks.length
 const todo=tasks.filter(t=>t.review&&t.review!=='done'&&t.review!=='unsolved').length
 const receipt=tasks.filter(t=>t.needs_receipt_review).length
 const missing=tasks.filter(t=>t.unregistered.length>0).length
 const notices:{level:string;title:string}[]=[]
 for(const w of watchers){
  if(w.status.error)notices.push({level:'alert',title:'日志读取中断：'+w.task+' / '+w.run})
  else if(w.status.warning)notices.push({level:'warn',title:'日志内容变化：'+w.task+' / '+w.run})
 }
 if(todo)notices.push({level:'info',title:'有 '+todo+' 题待人工复核'})
 if(receipt)notices.push({level:'info',title:'有 '+receipt+' 题回执待核'})
 if(recovery&&!recovery.index_ok)notices.push({level:'alert',title:'归档索引校验异常'})
 if(recovery&&recovery.verify_bad!=null&&recovery.verify_bad>0)notices.push({level:'alert',title:'有 '+recovery.verify_bad+' 题档案校验失败'})
 if(freeBytes!=null&&freeBytes<512*1024*1024)notices.push({level:'warn',title:'磁盘可用空间不足'})
 if(recording?.alert)notices.push({level:'warn',title:'录像状态需要核查'})
 if(recording?.remaining!=null)notices.push({level:'warn',title:'录制授权即将到期'})
 const recoverySummary=recovery?{
  computed_ms:recovery.computed_ms,
  index_ok:recovery.index_ok,
  verify_bad:recovery.verify_bad,
  pending_staging:recovery.pending_staging,
  inbox_pending:recovery.inbox_pending,
  tasks_total:recovery.tasks_total,
  tasks_without_material:recovery.tasks_without_material,
  last_record_ms:recovery.last_record_ms,
 }:null
 const planSummary=plan?.plan?{
  planned_start_ms:plan.plan.planned_start_ms,
  planned_end_ms:plan.plan.planned_end_ms,
  timezone:plan.plan.timezone,
  actual_start_ms:plan.clock?.start_ms??null,
  actual_end_ms:plan.clock?.end_ms??null,
 }:null
 return {
  contest:contest?{id:contest.id,name:contest.name}:null,
  clock,
  plan:planSummary,
  tasks:{total,todo_review:todo,receipt_pending:receipt,missing_material:missing},
  watchers:watchers.slice(0,20).map(w=>({
   name:w.filename||w.run,
   source:w.source,
   status:w.status.error?'error':w.status.warning?'warning':'ok',
   error:w.status.error?safeText(String(w.status.error)):w.status.warning?safeText(String(w.status.warning)):undefined,
  })),
  notices:notices.slice(0,12),
  recovery:recoverySummary,
  storage:{free_bytes:freeBytes??null},
  snapshot_ms:snapshot?.as_of_ms??null,
  generated_ms:Date.now(),
 }
}

// ---------- 自动调度（AI 操控）：系统提示、白名单、状态摘要、回复解析 ----------
const AGENT_DEFAULT_GOAL='自动调度：根据当前赛况处理最该做的事'
const AGENT_MAX_ROUNDS=6
const AGENT_MAX_ACTIONS=5
export const AGENT_ACTIONS=['handoff_tick','handoff_create','handoff_dispatch','handoff_collect','handoff_submit','read_handoff','wp_make','rebuild'] as const
const AGENT_WHITELIST=new Set<string>(AGENT_ACTIONS)

export const AGENT_SYSTEM=`你是 CCB 中控台本地调度操控 Agent，可在白名单内自动执行本地动作，协助处理当前赛况。

输出协议（必须严格遵守）：
- 只输出一个 JSON 对象，不要代码块、解释或多余文字。
- 格式：{"say":"简短中文说明","done":false,"actions":[{"type":"动作名","args":{...}}]}
- 还需动作时：done=false 且 actions 非空（每次最多 5 个动作）。
- 全部完成时：done=true 且 actions 为空，例如 {"say":"已完成","done":true,"actions":[]}。
- 不编造题号、结果或密钥；题号必须取自赛况摘要中的题号；不要输出平台令牌或 API Key。
- 动作失败时按错误决定重试或停止求助；无本地可做之事时 done=true 并说明原因。

白名单动作（只允许以下动作名与参数）：
- handoff_tick {}：自动值守一轮（蜂群未解题建单→投递→收取回传→已解出自动提交平台）。
- handoff_create {"task":"题号","reason":"swarm-unresolved"|"manual"}：为指定题生成交接提示词。
- handoff_dispatch {"task":"题号"}：把交接单投递到 BTFLy 交接目录。
- handoff_collect {"task":"题号"}：收取 BTFLy 回传结果与 flag。
- handoff_submit {"task":"题号"}：把已解出的回传提交到平台（使用已保存的平台令牌）。
- read_handoff {"task":"题号"}：读取该题最近交接状态与回传摘要。
- wp_make {"task":"题号","content":"Markdown 正文"}：写入 10-WP/WP正式版.md（仅当该文件不存在时；已存在会失败，不要覆盖）。
- rebuild {}：重建本地档案索引。

控制器会在本机校验白名单并逐个执行动作，每步结果（成功/失败与摘要）回传给你继续下一步；只使用白名单内的动作。`

// 自动调度状态摘要：紧凑（≤~30KB），不含文件正文、密钥、令牌或本地路径。
export function buildAgentState(input:AssistantInput):Record<string,unknown>{
 const {contest,tasks,watchers,clock,recording,recovery,freeBytes,snapshot}=input
 const todo=tasks.filter(t=>t.review&&t.review!=='done'&&t.review!=='unsolved').length
 const receipt=tasks.filter(t=>t.needs_receipt_review).length
 const missing=tasks.filter(t=>t.unregistered.length>0).length
 const notices:{level:string;title:string}[]=[]
 for(const w of watchers){
  if(w.status.error)notices.push({level:'alert',title:'日志读取中断：'+w.task+' / '+w.run})
  else if(w.status.warning)notices.push({level:'warn',title:'日志内容变化：'+w.task+' / '+w.run})
 }
 if(todo)notices.push({level:'info',title:'有 '+todo+' 题待人工复核'})
 if(receipt)notices.push({level:'info',title:'有 '+receipt+' 题回执待核'})
 if(recovery&&!recovery.index_ok)notices.push({level:'alert',title:'归档索引校验异常'})
 if(recovery&&recovery.verify_bad!=null&&recovery.verify_bad>0)notices.push({level:'alert',title:'有 '+recovery.verify_bad+' 题档案校验失败'})
 if(freeBytes!=null&&freeBytes<512*1024*1024)notices.push({level:'warn',title:'磁盘可用空间不足'})
 if(recording?.alert)notices.push({level:'warn',title:'录像状态需要核查'})
 if(recording?.remaining!=null)notices.push({level:'warn',title:'录制授权即将到期'})
 const recoverySummary=recovery?{
  index_ok:recovery.index_ok,
  verify_bad:recovery.verify_bad,
  pending_staging:recovery.pending_staging,
  inbox_pending:recovery.inbox_pending,
  tasks_total:recovery.tasks_total,
  tasks_without_material:recovery.tasks_without_material,
  last_record_ms:recovery.last_record_ms,
 }:null
 let taskRows=tasks.slice(0,200).map(t=>({
  task:t.task,
  title:clip(t.title,80),
  category:t.category,
  revision:t.revision,
  review:t.review??'none',
  review_label:t.review_label,
  needs_receipt_review:t.needs_receipt_review,
  receipt_label:clip(t.receipt_label,120),
  wp:t.wp,
  handoff:t.handoff?{
   id:t.handoff.id,
   state:t.handoff.state,
   status:t.handoff.status??null,
   outcome:t.handoff.outcome??null,
   flag:t.handoff.flag??null,
  }:null,
 }))
 const build=()=>({
  contest:contest?{
   id:contest.id,
   name:contest.name,
   handoff_configured:!!contest.handoff_config,
   handoff_auto:!!contest.handoff_config?.auto,
  }:null,
  clock,
  tasks_summary:{total:tasks.length,todo_review:todo,receipt_pending:receipt,missing_material:missing},
  tasks:taskRows,
  watchers:watchers.slice(0,20).map(w=>({
   task:w.task,
   run:w.run,
   source:w.source,
   status:w.status.error?'error':w.status.warning?'warning':'ok',
  })),
  notices:notices.slice(0,12),
  recovery:recoverySummary,
  storage:{free_bytes:freeBytes??null},
  snapshot_ms:snapshot?.as_of_ms??null,
  generated_ms:Date.now(),
 })
 let state=build()
 while(JSON.stringify(state).length>28000&&taskRows.length>1){
  taskRows=taskRows.slice(0,Math.max(1,Math.floor(taskRows.length*0.75)))
  state=build()
 }
 return state
}

type AgentReplyAction={type?:unknown;args?:unknown}
type AgentReply={say:string;done:boolean;actions:AgentReplyAction[]}

// 容忍 ```json 代码块：去掉代码块标记后取首个 { 到最后一个 } 做 JSON.parse。
export function parseAgentReply(text:string):AgentReply|null{
 const cleaned=String(text??'').replace(/```(?:json)?/gi,'')
 const start=cleaned.indexOf('{'),end=cleaned.lastIndexOf('}')
 if(start<0||end<=start)return null
 try{
  const parsed=JSON.parse(cleaned.slice(start,end+1)) as unknown
  if(!parsed||typeof parsed!=='object'||Array.isArray(parsed))return null
  const obj=parsed as Record<string,unknown>
  const say=typeof obj.say==='string'?clip(obj.say.trim(),2000):''
  const done=obj.done===true
  const actions=Array.isArray(obj.actions)?obj.actions.slice(0,AGENT_MAX_ACTIONS*2) as AgentReplyAction[]:[]
  return {say,done,actions}
 }catch{return null}
}

function agentArgsBrief(type:string,args:Record<string,unknown>){
 let text:string
 if(type==='wp_make'){
  const task=typeof args.task==='string'?args.task:''
  const content=typeof args.content==='string'?args.content.replace(/\s+/g,' ').trim():''
  text=JSON.stringify({task,content:clip(content,60)})
 }else{
  try{text=JSON.stringify(args)}catch{text=String(args)}
 }
 return clip(text,160)
}

function resultSummary(value:unknown,max=600){
 let text:string
 try{text=typeof value==='string'?value:JSON.stringify(value)}catch{text=String(value)}
 return clip(text??'',max)
}

type AgentHandoffRow={id:string;state:string;status?:string;outcome?:string;flag?:string;updated_ms:number}
type AgentHandoffView={handoffs?:AgentHandoffRow[];has_token?:boolean;config?:{bridge:string;platform:string;auto:boolean}}
type AgentLogEntry={round:number;type:string;args:string;ok:boolean;result:string}

function statusTextOf(connected:boolean,status?:AppStatus){
 if(!connected)return '未连接'
 if(!status)return '已连接 · 未验证'
 switch(status.state){
  case 'verified':return '已连接 · 已验证'
  case 'failed':return '已连接 · 检查失败'
  case 'changed':return '已连接 · 配置已变更'
  case 'saved':return '已连接 · 待验证'
  default:return '已连接 · '+(status.label||'未验证')
 }
}

export function AiAssistantCard({snapshot,contest,tasks,watchers,clock,recording,recovery:recoveryProp,freeBytes:freeBytesProp,onOpenSettings,onNavigate,reload}:{
 snapshot?:Snapshot|null;contest?:Contest;tasks:Task[];watchers:Watch[];clock:string;
 recording?:RecordingBrief;
 recovery?:RecoverySummary|null;freeBytes?:number|null;
 onOpenSettings:()=>void;
 onNavigate?:(page:string,tab?:string)=>void;
 reload?:()=>Promise<void>;
}){
 const [info,setInfo]=useState<ModelsInfo>()
 const [infoProblem,setInfoProblem]=useState('')
 const [loaded,setLoaded]=useState(false)
 const [planView,setPlanView]=useState<ContestPlanView|null>(null)
 const [recovery,setRecovery]=useState<RecoverySummary|null>(null)
 const [storage,setStorage]=useState<StorageInfo|null>(null)
 const [question,setQuestion]=useState('')
 const [loading,setLoading]=useState(false)
 const [error,setError]=useState('')
 const [result,setResult]=useState<ConsoleAiResult|null>(null)
 // 自动调度（AI 操控）状态
 const [agentGoal,setAgentGoal]=useState(AGENT_DEFAULT_GOAL)
 const [agentRunning,setAgentRunning]=useState(false)
 const [agentStopping,setAgentStopping]=useState(false)
 const [agentRound,setAgentRound]=useState(0)
 const [agentLog,setAgentLog]=useState<AgentLogEntry[]>([])
 const [agentFinal,setAgentFinal]=useState('')
 const [agentNote,setAgentNote]=useState('')
 const [agentError,setAgentError]=useState('')
 const [quickBusy,setQuickBusy]=useState('')
 const [quickMsg,setQuickMsg]=useState('')
 const [quickErr,setQuickErr]=useState('')
 const stopAgent=useRef(false)
 const tasksRef=useRef(tasks)
 tasksRef.current=tasks

 useEffect(()=>{
  let alive=true
  api<ModelsInfo>('models-info').then(v=>{if(alive){setInfo(v);setInfoProblem('')}})
   .catch(e=>{if(alive)setInfoProblem(e instanceof Error?e.message:String(e))})
   .finally(()=>{if(alive)setLoaded(true)})
  return ()=>{alive=false}
 },[])
 useEffect(()=>{
  let alive=true
  if(contest?.id){
   api<ContestPlanView>('contest-plan',contest.id).then(v=>{if(alive)setPlanView(v)}).catch(()=>{})
  }
  api<RecoverySummary>('recovery-summary').then(v=>{if(alive)setRecovery(v)}).catch(()=>{})
  api<StorageInfo>('storage-info').then(v=>{if(alive)setStorage(v)}).catch(()=>{})
  return ()=>{alive=false}
 },[contest?.id,contest?.event_revision])

 const cfg=info?.apps?.console
 const iface=cfg?.interface?info?.interfaces.find(i=>i.id===cfg.interface):undefined
 const status=cfg?.status
 const connected=!!iface&&!!cfg?.model
 const stateClass=connected?(status?.state||'saved'):'unconfigured'
 const statusText=statusTextOf(connected,status)

 async function analyze(){
  if(loading||agentRunning||!connected)return
  setLoading(true);setError('');setResult(null)
  try{
   const [freshPlan,freshRecovery,freshStorage]=await Promise.all([
    contest?.id?api<ContestPlanView>('contest-plan',contest.id).catch(()=>planView):Promise.resolve(planView),
    api<RecoverySummary>('recovery-summary').catch(()=>recoveryProp??recovery),
    api<StorageInfo>('storage-info').catch(()=>storage),
   ])
   if(freshPlan)setPlanView(freshPlan)
   if(freshRecovery)setRecovery(freshRecovery)
   if(freshStorage)setStorage(freshStorage)
   const context=buildAssistantContext({
    snapshot,contest,tasks,watchers,clock,recording,
    plan:freshPlan,recovery:freshRecovery??recoveryProp??null,freeBytes:freeBytesProp??freshStorage?.free_bytes??null,
   })
   const q=question.trim().slice(0,2000)
   const v=await api<ConsoleAiResult>('console-ai',JSON.stringify({question:q,context}))
   setResult(v)
  }catch(e){
   setError(e instanceof Error?e.message:String(e))
  }finally{
   setLoading(false)
  }
 }

 // 执行单个白名单动作：返回日志项与回传给模型的摘要。
 async function runOneAction(action:AgentReplyAction,round:number):Promise<{entry:AgentLogEntry;feedback:Record<string,unknown>}>{
  const raw=(action&&typeof action==='object')?action:{}
  const type=typeof raw.type==='string'?raw.type:''
  const argsRaw=raw.args
  let args:Record<string,unknown>={}
  let argsValid=true
  if(argsRaw===undefined||argsRaw===null)args={}
  else if(typeof argsRaw==='object'&&!Array.isArray(argsRaw))args=argsRaw as Record<string,unknown>
  else argsValid=false
  const brief=argsValid?agentArgsBrief(type,args):''
  const fail=(error:string):{entry:AgentLogEntry;feedback:Record<string,unknown>}=>{
   const msg=clip(error,600)
   return {entry:{round,type:type||'(缺失动作)',args:brief,ok:false,result:msg},feedback:{type:type||'(缺失动作)',ok:false,error:msg}}
  }
  if(!AGENT_WHITELIST.has(type))return fail('已拒绝：动作不在白名单')
  if(!argsValid)return fail('已拒绝：参数必须是 JSON 对象')
  const taskId=typeof args.task==='string'?args.task.trim():''
  const currentTask=():Task=>{
   if(!taskId)throw new Error('缺少 task 参数')
   const found=tasksRef.current.find(t=>t.task===taskId)
   if(!found)throw new Error('题号不存在：'+taskId)
   return found
  }
  const revisionOf=(t:Task)=>{
   if(typeof t.revision!=='number'||!Number.isFinite(t.revision))throw new Error('该题缺少当前 revision，无法执行')
   return String(t.revision)
  }
  try{
   let value:unknown
   switch(type){
    case 'handoff_tick':
     value=await api<unknown>('handoff-tick',contest?.id??'')
     break
    case 'rebuild':
     value=await api<unknown>('rebuild')
     break
    case 'read_handoff':{
     const t=currentTask()
     const view=await api<AgentHandoffView>('handoff-view',contest?.id??'',t.task)
     const last=Array.isArray(view.handoffs)?view.handoffs.at(-1):undefined
     value={
      handoffs:Array.isArray(view.handoffs)?view.handoffs.length:0,
      state:last?.state??null,
      status:last?.status??null,
      outcome:last?.outcome??null,
      flag:last?.flag??null,
      has_token:!!view.has_token,
      configured:!!view.config,
      auto:!!view.config?.auto,
     }
     break
    }
    case 'handoff_create':{
     const t=currentTask()
     const reason=typeof args.reason==='string'&&args.reason.trim()?args.reason.trim():'swarm-unresolved'
     if(reason!=='swarm-unresolved'&&reason!=='manual')throw new Error('reason 只能是 swarm-unresolved 或 manual')
     value=await api<unknown>('handoff-create',contest?.id??'',t.task,reason,crypto.randomUUID(),revisionOf(t))
     break
    }
    case 'handoff_dispatch':{
     const t=currentTask()
     value=await api<unknown>('handoff-dispatch',contest?.id??'',t.task,crypto.randomUUID(),revisionOf(t))
     break
    }
    case 'handoff_collect':{
     const t=currentTask()
     value=await api<unknown>('handoff-collect',contest?.id??'',t.task,crypto.randomUUID(),revisionOf(t))
     break
    }
    case 'handoff_submit':{
     const t=currentTask()
     value=await api<unknown>('handoff-submit',contest?.id??'',t.task,'-',crypto.randomUUID(),revisionOf(t))
     break
    }
    case 'wp_make':{
     const t=currentTask()
     const content=typeof args.content==='string'?args.content:''
     if(!content.trim())throw new Error('缺少 content 参数（Markdown 正文）')
     value=await api<unknown>('wp-ai',contest?.id??'',t.task,content)
     break
    }
    default:
     return fail('已拒绝：动作不在白名单')
   }
   const summary=resultSummary(value,600)
   return {entry:{round,type,args:brief,ok:true,result:summary},feedback:{type,ok:true,result:summary}}
  }catch(e){
   return fail(e instanceof Error?e.message:String(e))
  }
 }

 async function runAgent(){
  if(agentRunning||loading||!connected||!contest?.id)return
  stopAgent.current=false
  setAgentRunning(true);setAgentStopping(false);setAgentError('')
  setAgentLog([]);setAgentFinal('');setAgentNote('');setAgentRound(0)
  let finalSay=''
  let note=''
  let failure=''
  let completed=false
  try{
   const [freshPlan,freshRecovery,freshStorage]=await Promise.all([
    contest?.id?api<ContestPlanView>('contest-plan',contest.id).catch(()=>planView):Promise.resolve(planView),
    api<RecoverySummary>('recovery-summary').catch(()=>recoveryProp??recovery),
    api<StorageInfo>('storage-info').catch(()=>storage),
   ])
   if(freshPlan)setPlanView(freshPlan)
   if(freshRecovery)setRecovery(freshRecovery)
   if(freshStorage)setStorage(freshStorage)
   const goal=(agentGoal.trim()||AGENT_DEFAULT_GOAL).slice(0,500)
   const state=buildAgentState({
    snapshot,contest,tasks,watchers,clock,recording,
    plan:freshPlan,recovery:freshRecovery??recoveryProp??null,freeBytes:freeBytesProp??freshStorage?.free_bytes??null,
   })
   let lastResults:Record<string,unknown>[]=[]
   for(let round=1;round<=AGENT_MAX_ROUNDS;round++){
    if(stopAgent.current){note='已停止自动调度。';break}
    setAgentRound(round)
    let reply:ConsoleAiResult
    try{
     reply=await api<ConsoleAiResult>('console-ai',JSON.stringify({
      system:AGENT_SYSTEM,
      question:'第 '+round+' 轮：请只输出下一步 JSON 动作。',
      context:{goal,step:round,state,last_results:lastResults},
     }))
    }catch(e){
     failure=e instanceof Error?e.message:String(e)
     break
    }
    if(stopAgent.current){note='已停止自动调度。';break}
    const parsed=parseAgentReply(reply.text)
    if(!parsed){
     const msg='模型回复无法解析为 JSON 动作（请只输出一个 JSON 对象）'
     setAgentLog(log=>[...log,{round,type:'(回复解析失败)',args:'',ok:false,result:msg}])
     setAgentNote('第 '+round+' 轮回复无法解析，已回传错误并重试。')
     lastResults=[{type:'(回复解析失败)',ok:false,error:msg}]
     continue
    }
    if(parsed.say)finalSay=parsed.say
    if(parsed.done){
     if(parsed.actions.length===0){completed=true;break}
     const msg='协议错误：done=true 时 actions 必须为空'
     setAgentLog(log=>[...log,{round,type:'(协议错误)',args:'',ok:false,result:msg}])
     lastResults=[{type:'(协议错误)',ok:false,error:msg}]
     continue
    }
    if(parsed.actions.length===0){
     const msg='协议错误：done=false 时必须给出 actions'
     setAgentLog(log=>[...log,{round,type:'(协议错误)',args:'',ok:false,result:msg}])
     lastResults=[{type:'(协议错误)',ok:false,error:msg}]
     continue
    }
    const results:Record<string,unknown>[]=[]
    for(let i=0;i<parsed.actions.length;i++){
     if(stopAgent.current)break
     if(i>=AGENT_MAX_ACTIONS){
      const msg='已拒绝：单轮最多 5 个动作'
      setAgentLog(log=>[...log,{round,type:'(多余动作)',args:'',ok:false,result:msg}])
      results.push({type:'(多余动作)',ok:false,error:msg})
      continue
     }
     const {entry,feedback}=await runOneAction(parsed.actions[i],round)
     setAgentLog(log=>[...log,entry])
     results.push(feedback)
    }
    if(stopAgent.current){note='已停止自动调度。';break}
    lastResults=results
   }
   if(!completed&&!failure&&!note&&!stopAgent.current)note='已达最多 '+AGENT_MAX_ROUNDS+' 轮上限，自动调度结束。'
  }catch(e){
   failure=e instanceof Error?e.message:String(e)
  }finally{
   setAgentFinal(finalSay)
   setAgentNote(note)
   if(failure)setAgentError(failure)
   if(reload){
    try{await reload()}
    catch(e){if(!failure)setAgentNote(note||('自动调度后刷新档案失败：'+(e instanceof Error?e.message:String(e))))}
   }
   setAgentRunning(false);setAgentStopping(false);setAgentRound(0)
  }
 }

 const agentDescription='中控台可在白名单内自动执行：自动值守（建单→派发 BTFLy→收回传→自动提交）、指定题交接、写 WP（仅当该题无正式稿）、重建索引。'
 const quickPresets=[
  {label:'收尾已解出',goal:'自动调度：优先检查已解出但未提交或未确认的题目，完成提交并核验；确认成功后同步题目状态与 flag。'},
  {label:'派发困难题',goal:'自动调度：先值守一轮；对仍未解出的题目生成交接单并派发 BTFLy，收取回传后提交并核验。'},
  {label:'核对同步',goal:'自动调度：核对平台同步、待复核与回执异常，优先处理读取中断与材料缺失。'},
 ]
 async function quickTick(){
  if(quickBusy||!contest?.id)return
  setQuickBusy('tick');setQuickMsg('');setQuickErr('')
  try{
   const v=await api<unknown>('handoff-tick',contest.id)
   setQuickMsg(resultSummary(v,900))
   if(reload)await reload()
  }catch(e){setQuickErr(e instanceof Error?e.message:String(e))}
  finally{setQuickBusy('')}
 }
 async function quickSync(){
  if(quickBusy||!contest?.id)return
  setQuickBusy('sync');setQuickMsg('');setQuickErr('')
  try{
   const v=await api<unknown>('platform-sync',JSON.stringify({contest:contest.id,include_files:false,mark_solved:true}))
   setQuickMsg(resultSummary(v,900))
   if(reload)await reload()
  }catch(e){setQuickErr(e instanceof Error?e.message:String(e))}
  finally{setQuickBusy('')}
 }

 return <section className="ai-card" aria-label="AI 调度助手" data-ai-assistant>
  <header>
   <div className="ai-card-title">
    <h2><Sparkles/>AI 调度助手</h2>
    {connected&&<b className={'ai-status state-'+stateClass}>{statusText}</b>}
   </div>
   {connected&&<button type="button" className="plain ai-settings-link" onClick={onOpenSettings}>模型与接口设置</button>}
  </header>
  {/* .38：快捷操作与纯本地值守入口（不需要模型也能先跑一轮） */}
  <div className="ai-quick" aria-label="AI 调度快捷操作">
   {contest&&<>
    <button type="button" className="primary" disabled={!!quickBusy||agentRunning} onClick={()=>void quickTick()}>{quickBusy==='tick'?'值守中…':'立即值守一轮'}</button>
    <button type="button" disabled={!!quickBusy||agentRunning} onClick={()=>void quickSync()}>{quickBusy==='sync'?'同步中…':'同步平台'}</button>
    <button type="button" disabled={!!quickBusy||agentRunning} onClick={()=>{if(reload)void reload()}}>刷新赛况</button>
   </>}
   {onNavigate&&<span className="ai-links">
    <button type="button" className="plain" onClick={()=>onNavigate('tools','platform')}>平台连接</button>
    <button type="button" className="plain" onClick={()=>onNavigate('tools','handoff')}>交接提交</button>
    <button type="button" className="plain" onClick={()=>onNavigate('screens','recordings')}>OBS 录像</button>
    <button type="button" className="plain" onClick={()=>onNavigate('usage','wallet')}>官方余额</button>
   </span>}
  </div>
  {contest&&<div className="ai-headline">
   <span>题目 <b>{tasks.length}</b></span>
   <span>未解出 <b>{tasks.filter(t=>t.review==='unsolved').length}</b></span>
   <span>待人工复核 <b>{tasks.filter(t=>t.review&&t.review!=='done'&&t.review!=='unsolved').length}</b></span>
   <span>已复核 <b>{tasks.filter(t=>t.review==='done').length}</b></span>
  </div>}
  {quickErr&&<div className="ai-error" role="alert"><p>快捷操作失败：{quickErr}</p></div>}
  {quickMsg&&!quickErr&&<pre className="ai-shortcut-result" role="status">{quickMsg}</pre>}
  {!loaded&&!info&&<p className="hint">正在读取中控台模型连接…</p>}
  {loaded&&infoProblem&&!info&&<div className="ai-problem">
   <p>未能读取中控台模型连接：{infoProblem}</p>
   <button type="button" onClick={onOpenSettings}>去设置检查</button>
  </div>}
  {info&&!connected&&<>
   <p className="ai-desc">中控台尚未连接模型。连接后，AI 调度助手会依据本地赛况摘要给出调度建议（只建议，不自动执行）。</p>
   <div className="actions ai-actions">
    <button type="button" className="primary" onClick={onOpenSettings}>去连接模型</button>
   </div>
   <p className="hint ai-privacy">只发送汇总后的本地赛况摘要（题目数、待办数、关联日志状态等），不发送文件内容、密钥或平台令牌。</p>
  </>}
  {info&&connected&&<>
   <div className="ai-meta">
    <span>模型 <b className="ai-model">{cfg?.model}</b></span>
    <span>接口 <b>{iface?.alias}</b></span>
    <span>状态 <b className="ai-state-text">{statusText}</b></span>
   </div>
   <label className="ai-question">可选问题
    <textarea name="ai_question" rows={2} maxLength={2000} value={question} onChange={e=>{setQuestion(e.target.value);setError('')}} placeholder="可选：想问的问题，例如先处理哪道题？"/>
   </label>
   <div className="actions ai-actions">
    <button type="button" className="primary" disabled={loading||agentRunning} onClick={()=>void analyze()}>{loading?'分析中…':'分析当前赛况'}</button>
   </div>
   <p className="hint ai-privacy"><ShieldCheck/>只发送汇总后的本地赛况摘要（题目数、待办数、关联日志状态等），不发送文件内容、密钥或平台令牌。</p>
   {error&&<div className="ai-error" role="alert" data-ai-error>
    <p>分析失败：{error}</p>
    <p className="hint">请检查 设置 → 模型与接口 中的中控台模型，确认接口地址、模型与密钥有效后重试。</p>
   </div>}
   {result&&<div className="ai-result" role="status" data-ai-result>
    <div className="ai-result-head">
     <b>调度建议</b>
     <small>{result.model} · {result.interface} · {result.elapsed_ms} ms</small>
    </div>
    <pre className="ai-result-text">{result.text}</pre>
    <p className="ai-result-note">以上为模型建议，需人工确认后自行操作；中控台不会自动执行</p>
   </div>}
  </>}
  {info&&<div className={connected?'ai-agent':'ai-agent ai-agent-disabled'} data-ai-agent>
   <div className="ai-agent-head">
    <h3>自动调度（AI 操控）</h3>
   </div>
   <p className="ai-desc">{agentDescription}</p>
   <p className="hint ai-agent-hint">自动值守与平台提交需要先在「比赛工具 → 困难题交接」配置交接目录与平台令牌。</p>
   <div className="ai-presets" aria-label="调度目标预设">
    <span className="ai-quick-label">目标预设</span>
    {quickPresets.map(p=><button type="button" key={p.label} disabled={!connected||agentRunning} onClick={()=>{setAgentGoal(p.goal);setAgentError('')}}>{p.label}</button>)}
   </div>
   <label className="ai-question">调度目标
    <textarea name="ai_agent_goal" rows={2} maxLength={500} disabled={!connected||agentRunning} value={agentGoal} onChange={e=>{setAgentGoal(e.target.value);setAgentError('')}} placeholder={AGENT_DEFAULT_GOAL}/>
   </label>
   <div className="actions ai-actions">
    <button type="button" className="primary" disabled={!connected||agentRunning||loading} onClick={()=>void runAgent()}>{agentRunning?'自动调度中…':'自动调度（AI 操控）'}</button>
    {agentRunning&&<button type="button" disabled={agentStopping} onClick={()=>{stopAgent.current=true;setAgentStopping(true)}}>{agentStopping?'停止中…':'停止'}</button>}
   </div>
   {!connected&&<p className="hint ai-agent-hint">中控台尚未连接模型：请先点「去连接模型」或到 设置 → 模型与接口 为中控台连接模型后再启用自动调度。</p>}
   {connected&&agentRunning&&<p className="hint ai-agent-progress" role="status">{agentStopping?'正在停止…':'第 '+agentRound+' 轮执行中…'}</p>}
   {connected&&agentError&&<div className="ai-error" role="alert" data-ai-agent-error>
    <p>自动调度失败：{agentError}</p>
    <p className="hint">已停止自动调度。请检查 设置 → 模型与接口 中的中控台模型，确认接口地址、模型与密钥有效后重试。</p>
   </div>}
   {connected&&agentLog.length>0&&<ol className="ai-agent-log" data-ai-agent-log>
    {agentLog.map((step,i)=><li key={i} className={'ai-agent-step '+(step.ok?'ok':'fail')} data-agent-type={step.type}>
     <div className="ai-agent-step-head">
      <b>{step.type}</b>
      <span className="ai-agent-round">第 {step.round} 轮</span>
      <em className="ai-agent-status">{step.ok?'成功':'失败'}</em>
     </div>
     {step.args&&<small className="ai-agent-args">参数：{step.args}</small>}
     <p className="ai-agent-result">{step.result}</p>
    </li>)}
   </ol>}
   {connected&&!agentRunning&&agentFinal&&<div className="ai-agent-final" role="status" data-ai-agent-final>
    <div className="ai-result-head"><b>自动调度说明</b><small>模型最终 say</small></div>
    <pre className="ai-agent-final-text">{agentFinal}</pre>
   </div>}
   {connected&&!agentRunning&&agentNote&&<p className="hint ai-agent-note" role="status">{agentNote}</p>}
   {connected&&<p className="hint ai-privacy"><ShieldCheck/>以上动作由中控台在本机按白名单自动执行；平台提交使用已保存令牌；可在日志核对每一步结果</p>}
  </div>}
 </section>
}
