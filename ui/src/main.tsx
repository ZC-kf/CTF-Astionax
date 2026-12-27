import {useEffect,useMemo,useRef,useState,type ReactNode} from 'react'
import {createRoot} from 'react-dom/client'
import {listen} from '@tauri-apps/api/event'
import {isTauri} from '@tauri-apps/api/core'
import {PanelLeft,House,Monitor,SquareCheck,FileText,Layers,Wrench,Settings,Folder,FolderOpen,Plus,Database,Video,ChartNoAxesColumn,Wallet as WalletIcon,RefreshCw,X,Search,LayoutGrid,List,ClipboardCheck,ChevronRight,ArrowDownToLine,FileCheck,OctagonAlert,Sparkles,Users,Info} from 'lucide-react'
import {api,time,cost,estimateLabel,pathName,sources,type Contest,type Task,type Snapshot,type Watch,type Session,type Timeline,type Preview,type Usage,type StorageInfo,type PlatformStatus,type PlatformBlood,type PlatformBloodEntry,type BootResult,type BootChooseResult,type BootOpenedResult,type ModelsBalance} from './archive'
import {Modal,RecordForm,type FormName} from './forms'
import {ReviewExport} from './review-export'
import {Evidence} from './evidence'
import {Connections} from './connections'
import {Recorder,useRecording} from './recorder'
import {Statements} from './statements'
import {Profiles} from './profiles'
import {Allocations,UsageBasisNote} from './allocations'
import {Preflight} from './preflight'
import {PreparePanel} from './prepare'
import {CollabPage} from './collab'
import {WallAssign,useWallAssignments} from './wall-assign'
import {ObsRecordingPanel} from './obs-recording'
import {Startup} from './startup'
import {LogSearch} from './log-search'
import {LogReader} from './log-reader'
import {Handoff,HandoffQueue} from './handoff'
import {DataStorage} from './storage'
import {ModelsCenter} from './models'
import {AiAssistantCard} from './assistant'
import {AgentPage} from './agent'
import {AgentSettings} from './settings-agent'
import {PageTabs} from './pagetabs'
import {ControlBar,AutomationSwitch} from './control'
import {SwarmLiveCard} from './swarm-live'
import {PlatformPanel} from './platform'
import {EnvCheckCard,RuntimeStatus} from './health'
import {LifecycleBar,RecoveryCard,localZoneLabel,formatLocalTime,localTimeWithZone} from './contest'
import {NotificationCenter} from './notices'
import {BatchTasks} from './batch'
import {CatalogCheck} from './catalog'
import {PlatformQuickCard} from './platform-quick'
import {DepsEnvCard} from './deps-env'
import {BalancePane,AutoBillingCard,BillingCatalog} from './billing-view'
import {VirtualList} from './virtual-list'
import {ReviewDraftPanel,useOwnerAlias} from './task-detail-extra'
import {writeClipboard} from './clipboard'
import {SolvedTicker,type SolvedEntry} from './solved-ticker'
import {KnowledgeCard} from './knowledge-card'
import {SandboxCenter} from './sandbox-center'
import type {Entry} from './archive'
import brandLogo from './assets/ax-brand.png'
import {AboutPage} from './about'
import {StartupDisclaimer} from './disclaimer'
import {APP_VERSION,AUTHOR,LICENSE,ORG} from './legal'
import './style.css'

// 9 个主页面（顺序即侧栏顺序）；所有 changePage 调用统一走 PAGE 常量
const PAGE={overview:0,agent:1,screens:2,review:3,archive:4,usage:5,tools:6,collab:7,settings:8} as const
type PageKey=keyof typeof PAGE
const PAGE_KEYS=['overview','agent','screens','review','archive','usage','tools','collab','settings'] as const
const NAV=['总览','中控台 Agent','屏幕墙','人工复核','题目档案','用量与费用','比赛工具','解题协作','设置']
const NAV_ICONS=[House,Sparkles,Monitor,SquareCheck,FileText,Layers,Wrench,Users,Settings]
const PAGE_TABS:Record<PageKey,{id:string;label:string}[]>={
 overview:[{id:'control',label:'运行总控'},{id:'progress',label:'赛中进度'},{id:'ai',label:'AI 调度与值守'},{id:'recovery',label:'恢复与提醒'},{id:'info',label:'本机信息'}],
 agent:[],
 screens:[{id:'live',label:'实时画面'},{id:'recordings',label:'录像与截图'}],
 review:[{id:'todo',label:'待复核'},{id:'done',label:'已处理'},{id:'receipts',label:'回执与凭证'}],
 archive:[{id:'all',label:'全部题目'},{id:'logs',label:'日志与批量登记'},{id:'catalog',label:'目录核对'}],
 usage:[{id:'wallet',label:'官方余额'},{id:'usage',label:'已归属用量'},{id:'tasks',label:'按题核算'},{id:'profiles',label:'接口档案与计费'}],
 tools:[{id:'prepare',label:'赛事准备台'},{id:'preflight',label:'赛前检查'},{id:'platform',label:'平台与派发'},{id:'handoff',label:'交接与提交网关'},{id:'materials',label:'材料与导出'}],
 collab:[],
 settings:[{id:'workspace',label:'本机工作区与存储'},{id:'models',label:'模型中心'},{id:'agent',label:'Agent'},{id:'contest',label:'比赛与平台'},{id:'recording',label:'录制与通知'},{id:'mcp',label:'MCP 与外部接入'},{id:'diagnostics',label:'诊断与关于'}],
}
type GotoDetail={page:string;tab?:string;anchor?:string}
// 通知中心（notices.tsx）仍按旧页面序号给出 target，这里映射到新信息架构：
// 0 总览（恢复/校验类）→ overview.recovery；1 日志→screens.live；2 待复核→review.todo；
// 3 回执→review.receipts；4 官方余额/计费→usage.wallet；5 录像→screens.recordings；6 存储→settings.workspace
const NOTICE_PAGES:Record<number,GotoDetail>={
 0:{page:'overview',tab:'recovery'},
 1:{page:'screens',tab:'live'},
 2:{page:'review',tab:'todo'},
 3:{page:'review',tab:'receipts'},
 4:{page:'usage',tab:'wallet'},
 5:{page:'screens',tab:'recordings'},
 6:{page:'settings',tab:'workspace'},
}
function savedTab(ws:string,pid:PageKey){
 try{const v=localStorage.getItem(`ccb.pagetab.${ws}.${pid}`);return v&&PAGE_TABS[pid].some(t=>t.id===v)?v:''}catch{return ''}
}
const env='CTF-Astionax中枢'
const pretty=(n:number)=>n<1024?n+' B':n<1048576?(n/1024).toFixed(1)+' KiB':n<1073741824?(n/1048576).toFixed(2)+' MiB':(n/1073741824).toFixed(2)+' GiB'
function since(ms:number|null,now:number){
 if(!ms)return '暂无入档时间'
 const seconds=Math.floor((now-ms)/1000)
 if(seconds<0)return '请核对时钟'
 return seconds<60?'刚刚入档':seconds<3600?Math.floor(seconds/60)+' 分钟前入档':seconds<86400?Math.floor(seconds/3600)+' 小时前入档':time(ms)
}
const originName=(s:string)=>s.replace(/^\d+-/,'')
const bootReasons:Record<string,string>={missing:'上次的工作区目录不存在',unreadable:'无法读取工作区标记',identity:'工作区编号与上次记录不一致',legacy:'这是旧版档案，需要找回或迁移',invalid:'工作区标记无效',occupied:'默认工作区目录非空但没有有效档案',notWritable:'数据目录不可写', 'not-writable':'数据目录不可写','migration-failed':'上次迁移失败，已继续使用原数据目录',connect:'无法连接归档后台',boot:'启动检查失败',test:'测试环境未启用自动打开'}
const isBootChoose=(v:BootResult|undefined):v is BootChooseResult=>!!v&&'action' in v&&v.action==='choose'
const isBootOpened=(v:BootResult|undefined):v is BootOpenedResult=>!!v&&'state' in v&&v.state==='opened'
type Claim='confirmed'|'unresolved'|'in-progress'|'unknown'
const claimLabel:Record<Claim,string>={confirmed:'自报成功',unresolved:'自报未解决','in-progress':'自报处理中',unknown:'自报状态未知'}
function claimOf(label:string):Claim|null{
 if(label.endsWith('自报成功'))return 'confirmed'
 if(label.endsWith('自报未解决'))return 'unresolved'
 if(label.endsWith('自报处理中'))return 'in-progress'
 if(label.endsWith('自报状态未知'))return 'unknown'
 return null
}
function reportClaims(items:{rev:number;label:string|null;source:string}[]){
 const latest:Record<string,{claim:Claim;rev:number}>={}
 for(const item of [...items].sort((a,b)=>a.rev-b.rev)){
   if(typeof item.label!=='string'||!item.label.startsWith('工具自报'))continue
   const matched=item.label.match(/^工具自报 · (蜂群|BTFly)/)
   if(!matched)continue
   const claim=claimOf(item.label)
   if(!claim)continue
   latest[matched[1]==='蜂群'?'swarm':'btfly']={claim,rev:item.rev}
 }
 return latest
}
function conflictPair(a?:Claim,b?:Claim){
 if(!a||!b||a===b)return false
 const other=a==='confirmed'?b:b==='confirmed'?a:null
 return other==='unresolved'||other==='unknown'
}
function Row({icon,title,children}:{icon?:ReactNode;title:string;children:ReactNode}){
 return <div className="row"><div>{icon}{title}</div><span>{children}</span></div>
}
function snapshotSignature(s:Snapshot){
 return JSON.stringify({
    c:s.contests.map(c=>[c.id,c.event_revision??0,c.started_ms??0,c.ended_ms??0]),
    t:s.tasks.map(t=>[t.contest,t.task,t.revision,t.head,t.review??'',t.needs_receipt_review??false,t.handoff?.state??'',t.wp??'',t.tool_report_count??0]),
    w:(s.watchers??[]).map(w=>[w.contest,w.task,w.status?.revision??null])
 })
}
const bloodFallbackLabel:Record<string,string>={first:'一血',second:'二血',third:'三血',solved_no_blood:'已解出 · 无血位',unsolved:'未解出',unavailable:'血位不可用',unchecked:'尚未同步'}
function platformBloodLabel(b?:PlatformBloodEntry){
 if(!b)return '尚未同步'
 return b.label||bloodFallbackLabel[b.status]||'尚未同步'
}
function platformBloodRankLabel(rank:string){
 return rank==='first'?'一血':rank==='second'?'二血':rank==='third'?'三血':rank
}
function platformStatusText(st:PlatformStatus|undefined,err:string,now:number){
 if(!st)return err?'同步失败（'+err+'）':'未配置'
 if(st.status==='unconfigured'||!st.configured)return '未配置'
 if(st.status==='unchecked')return '待自检'
 if(st.status==='unverified')return '待验证不可用'
 if(st.status==='failed'||st.status==='paused'||st.paused||st.connected===false){
    const reason=st.last_error||st.gate?.message||st.status_label||err||'平台未连通'
    return '同步失败（'+reason+'）'
 }
 const ts=st.last_ok_ms||st.last_sync_ms||st.last_check_ms||null
 if(ts==null)return '刚刚同步'
 const seconds=Math.max(0,Math.floor((now-ts)/1000))
 return seconds<=2?'刚刚同步':seconds+' 秒前'
}
type ToolReportRow={source:'swarm'|'btfly';run:string;stage:string;claim:string;time:number;rev:number}
function parseToolReports(items:Entry[]):ToolReportRow[]{
 const rows:ToolReportRow[]=[]
 for(const item of items){
   const label=item.label??''
   if(!label.startsWith('工具自报 · '))continue
   const m=label.match(/^工具自报 · (蜂群|BTFly) · 运行 (.+?) · 阶段 (.+?) · (.+)$/)
   if(!m)continue
   rows.push({source:m[1]==='蜂群'?'swarm':'btfly',run:m[2],stage:m[3],claim:m[4],time:item.time,rev:item.rev})
 }
 return rows.sort((a,b)=>b.rev-a.rev)
}
type ReviewHistoryRow={state:string;file:string;time:number;rev:number;withdrawn:boolean}
function parseReviewHistory(items:Entry[]):ReviewHistoryRow[]{
 const rows:ReviewHistoryRow[]=[]
 for(const item of items){
   const label=item.label??''
   if(!label.startsWith('人工复核 · '))continue
   rows.push({state:label.slice('人工复核 · '.length),file:item.file,time:item.time,rev:item.rev,withdrawn:item.withdrawn})
 }
 return rows.sort((a,b)=>b.rev-a.rev)
}
function localReviewNotes(t:Task):Record<number,string>{
 try{
   const raw=localStorage.getItem('ccb.review-notes.'+t.contest+'.'+t.task)
   const data=raw?JSON.parse(raw):[]
   const out:Record<number,string>={}
   if(Array.isArray(data))for(const item of data)if(item&&typeof item.rev==='number'&&typeof item.reason==='string')out[item.rev]=item.reason
   return out
 }catch{return {}}
}
function SourceColumn({kind,title,reports,materials,logs}:{kind:'swarm'|'btfly';title:string;reports:ToolReportRow[];materials:number;logs:number}){
 const empty=!reports.length&&materials===0&&logs===0
 return <section className={'source-col '+kind}>
   <h3>{title}</h3>
   {reports.length>0&&<ul className="toolreports">{reports.map(r=><li key={r.rev}>
     <b>{r.claim}</b><span>运行 {r.run} · 阶段 {r.stage}</span><small>r{r.rev} · {time(r.time)}</small>
   </li>)}</ul>}
   {empty
     ?<p className="source-empty">该来源无记录</p>
     :<>
       {!reports.length&&<p className="hint">暂无工具自报。</p>}
       <p className="source-count">该来源日志/材料计数：{materials} 条{logs>0?' · 关联日志 '+logs+' 路':''}</p>
     </>}
 </section>
}
function ourBloodCounts(blood?:PlatformBlood){
 const out={first:0,second:0,third:0,total:0}
 const entries=blood?.entries?Object.values(blood.entries):[]
 for(const e of entries){
  const r=(e.our_blood||null) as string|null
  if(r==='first'||r==='second'||r==='third'){out[r]+=1;out.total+=1}
 }
 return out
}
function BloodStrip({blood,compact=false}:{blood?:PlatformBlood;compact?:boolean}){
 const c=ourBloodCounts(blood)
 const updated=blood?.entries?Object.values(blood.entries).reduce((m,e)=>Math.max(m,e.checked_ms??0),0)||blood?.checked_ms:blood?.checked_ms
 return <span className="bloodstrip" title={updated?'我方血位 · 平台同步于 '+time(updated):'我方血位 · 尚未同步'}>
   <span className="bs-item">一血 <b>{c.first}</b></span><span className="bs-sep">·</span>
   <span className="bs-item">二血 <b>{c.second}</b></span><span className="bs-sep">·</span>
   <span className="bs-item">三血 <b>{c.third}</b></span>
   {!compact&&updated?<small>同步 {time(updated)}</small>:null}
 </span>
}
function topBalanceView(v?:ModelsBalance){
 if(!v||v.ok===false)return null
 const rec=v as Record<string,unknown>
 const toNum=(x:unknown):number|undefined=>{
  if(typeof x==='number'&&Number.isFinite(x))return x
  if(typeof x==='string'&&x.trim()!==''&&Number.isFinite(Number(x)))return Number(x)
  return undefined
 }
 const pick=(obj:unknown):{amount:number;currency:string}|null=>{
  if(!obj||typeof obj!=='object')return null
  if(Array.isArray(obj)){for(const it of obj){const p=pick(it);if(p)return p}return null}
  const o=obj as Record<string,unknown>
  const cur=typeof o.currency==='string'?o.currency.toUpperCase():'CNY'
  const amount=toNum(o.total)??toNum(o.amount)??toNum(o.balance)??toNum(o.total_cny)
  return amount!=null?{amount,currency:cur}:null
 }
 const direct=toNum(rec.total_cny)
 if(direct!=null)return {amount:direct,currency:'CNY',low:direct<5}
 const agg=pick(rec.aggregates)
 if(agg)return {amount:agg.amount,currency:agg.currency,low:agg.amount<5}
 const t=pick(rec.total)
 if(t)return {amount:t.amount,currency:t.currency,low:t.amount<5}
 return null
}
function AppShell(){
 const rec=useRecording()
 const [now,tick]=useState(Date.now)
 useEffect(()=>{const handle=setInterval(()=>tick(Date.now()),1000);return()=>clearInterval(handle)},[])
 const [page,setPage]=useState<number>(PAGE.overview),[compact,collapse]=useState(false),[busy,working]=useState(false)
 const [aboutOpen,openAbout]=useState(false)
 const [error,warn]=useState(''),[message,notify]=useState(''),[form,setForm]=useState<FormName>(),[preview,plan]=useState<Preview>()
 const [billEpoch,refreshBill]=useState(0),[billError,setBillError]=useState('')
 const [session,setSession]=useState<Session>(),[data,setData]=useState<Snapshot>(),[cid,setCid]=useState('')
 const [tid,select]=useState(''),[lines,setLines]=useState<Timeline>(),[usage,bill]=useState<Usage>()
 const [q,search]=useState(''),[grid,tiles]=useState(true),[offline,disconnect]=useState(false)
 const pinKey=session?`ccb.top-pins.${session.workspace_id}`:''
 const [topPins,setTopPins]=useState<string[]>([])
 const [claimCache,setClaimCache]=useState<Record<string,Record<string,Claim>>>({})
 const [batch,startBatch]=useState(false)
 const [reopen,setReopen]=useState(false)
 const [reopenReason,setReopenReason]=useState('')
 const [reviewAction,setReviewAction]=useState<'defer'|'revoke'|'supplement'|null>(null)
 const [actionReason,setActionReason]=useState('')
 const [suppPath,setSuppPath]=useState('')
 const [suppCategory,setSuppCategory]=useState('note')
 const [platformStatus,setPlatformStatus]=useState<PlatformStatus>()
 const [platformBlood,setPlatformBlood]=useState<PlatformBlood>()
 const [solvedLedger,setSolvedLedger]=useState<SolvedEntry[]>([])
 const [balanceTop,setBalanceTop]=useState<ModelsBalance>()
 const [balanceTopError,setBalanceTopError]=useState('')
 const [platformStatusError,setPlatformStatusError]=useState('')
 const [platformEpoch,reloadPlatform]=useState(0)
 const [storage,setStorage]=useState<StorageInfo>()
 const platformRevRef=useRef<number|null>(null)
 const quietBusy=useRef(false)
 const boardScroll=useRef(0)
 const contests:Contest[]=data?.contests??[]
 const contest=contests.find(c=>c.id===cid)
 const [destination,jump]=useState('')
 // 二级子栏状态：按 workspace_id + page key 记忆到 localStorage，默认第一个子栏
 const [tabSel,setTabSel]=useState<Record<string,string>>({})
 const wsId=session?.workspace_id??'local'
 const pageKey:PageKey=PAGE_KEYS[page]??'overview'
 const tabDefs=PAGE_TABS[pageKey]
 const tabKey=wsId+'|'+pageKey
 const activeTab=(()=>{
    const picked=tabSel[tabKey]
    if(picked&&tabDefs.some(t=>t.id===picked))return picked
    const saved=savedTab(wsId,pageKey)
    return saved&&tabDefs.some(t=>t.id===saved)?saved:(tabDefs[0]?.id??'')
 })()
 const wallActive=page===PAGE.screens&&activeTab==='live'
 const [wallAssign,reloadWallAssign]=useWallAssignments(wallActive?contest?.id:undefined,wallActive)
 useEffect(()=>{
    if(!destination)return
    const timer=window.setTimeout(()=>{
      const target=document.getElementById(destination)
      if(!target)return
      target.focus({preventScroll:true})
      target.scrollIntoView({block:'center'})
      jump('')
    },60)
    return ()=>window.clearTimeout(timer)
 },[destination,page,activeTab,data,usage,cid,billEpoch])
 useEffect(()=>{
    if(!pinKey)return
    try{const raw=JSON.parse(localStorage.getItem(pinKey)||'[]');setTopPins(Array.isArray(raw)?raw.filter((v):v is string=>typeof v==='string'):[])}catch{setTopPins([])}
 },[pinKey])
 const elapsed=contest?.started_ms?Math.floor(((contest.ended_ms??now)-contest.started_ms)/1000):-1
 const clock=elapsed<0?'--:--:--':[Math.floor(elapsed/3600),Math.floor(elapsed/60)%60,elapsed%60].map(n=>String(n).padStart(2,'0')).join(':')
 const tasks=useMemo(()=>data?.tasks.filter(t=>t.contest===cid)??[],[data,cid])
 const [media,showMedia]=useState<{preview:string;expires_ms:number;revision:number;references:number;unlinked:number;bytes:number;files:{file:string;size:number}[]}>()
 const [pinned,pin]=useState(false)
 const [lineQuery,setLineQuery]=useState('')
 const [scope,setScope]=useState('all')
 const [order,setOrder]=useState<'default'|'task'|'title'|'recent'>('default')
 const [owner,setOwner]=useOwnerAlias()
 const [reviewOpen,openReview]=useState(false)
 const [showSearch,setSearch]=useState(false)
 const [withdraw,setWithdraw]=useState<Entry>()
 const [reading,readLog]=useState<Entry>()
 const [checked,check]=useState<number[]>([]),[logPlan,showLogPlan]=useState<{scope:string;count:number;lines_hidden:number;preview:string}>()
 useEffect(()=>{check([]);showLogPlan(undefined);setWithdraw(undefined);readLog(undefined);setLineQuery('');pin(false);setReviewAction(null);setActionReason('');setSuppPath('');setSuppCategory('note')},[tid,cid])
 const task=tasks.find(t=>t.task===tid)
 const unseen=task&&lines?Math.max(0,task.revision-lines.revision):0
 const watchers=data?.watchers?.filter(w=>w.contest===cid)??[]
 const watched=watchers.filter(w=>w.task===tid)
 const usageRevision=tasks.map(t=>t.task+":"+t.usage_revision).join()
 // 第 37 条：未解出（unsolved）不再进入待人工复核；仅异常项需复核。
 const todo=tasks.filter(t=>t.review&&t.review!=='done'&&t.review!=='unsolved')
 const connected=(t:Task)=>watchers.filter(w=>w.task===t.task)
 const failed=(t:Task)=>connected(t).some(w=>!!w.status.error)
 const latest=(t:Task)=>connected(t).reduce((v,w)=>Math.max(v,w.last_sync_ms??0),0)
 const logLabel=(t:Task)=>{
   const n=connected(t).length
   if(offline)return '后台断开'
   if(failed(t))return '日志读取中断'
   if(!n)return t.runs?'当前未关联':''
   return n+' 路关联'
 }
 const claimKeyOf=(t:Task)=>t.contest+'/'+t.task+'/'+t.head
 const pinIdOf=(t:Task)=>t.contest+'/'+t.task
 const claimsFor=(t:Task)=>claimCache[claimKeyOf(t)]??{}
 const conflictFor=(t:Task)=>{const c=claimsFor(t);return conflictPair(c.swarm,c.btfly)}
 const isPinned=(t:Task)=>topPins.includes(pinIdOf(t))
 const runCount=(t:Task)=>{
   const n=new Set(connected(t).map(w=>w.source+'/'+w.run)).size
   return n?String(n):(t.runs?String(t.runs):'—')
 }
 const lastActivity=(t:Task)=>Math.max(t.last_ms??0,...connected(t).map(w=>Math.max(w.last_sync_ms??0,w.checked_ms??0)),0)||null
 const stateText=(t:Task)=>{
   if(offline)return '后台断开'
   if(failed(t))return '异常：读取中断'
   const running=connected(t)
   if(running.some(w=>w.status.warning))return '异常：待核查'
   if(running.length)return running.some(w=>w.last_sync_ms)||t.last_ms?'有更新':'尚无更新'
   return t.runs?'未关联当前日志':'尚无更新'
 }
 const stateClass=(t:Task)=>failed(t)||connected(t).some(w=>w.status.warning)?'trouble':''
 const reportSig=tasks.map(t=>t.tool_report_count>0?claimKeyOf(t)+':'+(claimCache[claimKeyOf(t)]?'1':'0'):'').filter(Boolean).join('|')
 const matchTask=(t:Task)=>
   (scope==='all'||(scope==='connected'&&!!connected(t).length)||(scope==='failed'&&failed(t))||(scope==='receipt'&&t.needs_receipt_review)
     ||(scope==='review'&&!!t.review&&t.review!=='done'&&t.review!=='unsolved')||(scope==='missing'&&t.unregistered.length>0))
   &&[t.title,t.task,t.category,...Object.keys(t.origins),...connected(t).map(w=>w.run+' '+sources[w.source])].join(' ').toLowerCase().includes(q.trim().toLowerCase())
 const sortTasks=(a:Task,b:Task)=>Number(isPinned(b))-Number(isPinned(a))||Number(failed(b))-Number(failed(a))||(b.last_ms??0)-(a.last_ms??0)||a.task.localeCompare(b.task,undefined,{numeric:true})
 const sortByOrder=(a:Task,b:Task)=>
   order==='task'?a.task.localeCompare(b.task,undefined,{numeric:true})
   :order==='title'?a.title.localeCompare(b.title,'zh-CN')||a.task.localeCompare(b.task,undefined,{numeric:true})
   :order==='recent'?(b.last_ms??0)-(a.last_ms??0)||a.task.localeCompare(b.task,undefined,{numeric:true})
   :sortTasks(a,b)
 const reviewTodo=page===PAGE.review&&activeTab==='todo'
 const filtered=(reviewTodo?todo:tasks).filter(matchTask).sort(sortByOrder)
 // C19：题目列表的搜索词 / 筛选 / 排序按赛事记忆到 localStorage（key 含赛事 id，防跨赛事污染）
 const filterKey=contest?`ccb.task-filter.${contest.id}`:''
 useEffect(()=>{
  if(!filterKey){return}
  try{
   const raw=localStorage.getItem(filterKey)
   const v=raw?JSON.parse(raw):null
   if(v&&typeof v==='object'){
    search(typeof v.q==='string'?v.q:'')
    setScope(['all','connected','failed','receipt','review','missing'].includes(v.scope)?v.scope:'all')
    setOrder(['default','task','title','recent'].includes(v.order)?v.order:'default')
   }else{search('');setScope('all');setOrder('default')}
  }catch{search('');setScope('all');setOrder('default')}
 },[filterKey])
 useEffect(()=>{
  if(!filterKey)return
  try{localStorage.setItem(filterKey,JSON.stringify({q,scope,order}))}catch{/* 无 localStorage 时仅本页生效 */}
 },[filterKey,q,scope,order])
 const visibleLines=lines?.items.filter(r=>[r.run,r.file,r.label,r.source,'r'+r.rev].join(' ').toLowerCase().includes(lineQuery.trim().toLowerCase()))??[]
 const [opening,stage]=useState<'connect'|'snapshot'|undefined>('connect')
 const [coreEvent,setCoreEvent]=useState(0)
 const [bootState,setBootState]=useState<BootResult>()
 const health=opening?'读取中':session&&!offline?'已连接':offline?'连接中断':'未连接'
 const active=session&&!offline
 const platformAuto=!!platformStatus&&platformStatus.configured===true&&platformStatus.auto_sync===true
 const platformActive=platformAuto&&!!platformStatus&&platformStatus.paused!==true&&(platformStatus.connected===true||platformStatus.status==='ok')
 // 存储可用空间（只读一次 + 随页面「刷新」重读；用于总览首屏「录制/存储」组）
 useEffect(()=>{
  if(!active)return
  let alive=true
  const load=()=>api<StorageInfo>('storage-info').then(v=>{
    if(alive&&v&&typeof v==='object'&&typeof (v as StorageInfo).data_root==='string')setStorage(v)
  }).catch(()=>{})
  load()
  window.addEventListener('ccb-refresh',load)
  return ()=>{alive=false;window.removeEventListener('ccb-refresh',load)}
 },[active,session?.instance])
 useEffect(()=>{
   if(!active||!cid)return
   let cancelled=false
   const payload=JSON.stringify({contest:cid})
   api<PlatformBlood>('platform-blood',payload).then(v=>{if(!cancelled&&v&&v.ok!==false)setPlatformBlood(v)}).catch(()=>{})
   return ()=>{cancelled=true}
 },[active,cid,platformEpoch])
 // .38：已解出 FLAG 流动屏实时同步（4 秒 + 刷新/核心事件触发）
 useEffect(()=>{
   if(!active||!cid)return
   let cancelled=false
   const load=()=>api<{entries?:SolvedEntry[]}|SolvedEntry[]>('solved-list').then(v=>{
     if(cancelled)return
     const list=Array.isArray(v)?v:(Array.isArray(v?.entries)?v.entries:[])
     setSolvedLedger(list)
   }).catch(()=>{/* 读取失败保留上一版，下一次轮询重试 */})
   load()
   const timer=window.setInterval(()=>{if(!document.hidden)load()},4000)
   window.addEventListener('ccb-refresh',load)
   return ()=>{cancelled=true;window.clearInterval(timer);window.removeEventListener('ccb-refresh',load)}
 },[active,cid,session?.instance,coreEvent])
 // .38：顶栏官方余额数字（低频静默刷新，失败保留旧值并显示占位）
 useEffect(()=>{
   if(!active)return
   let cancelled=false
   const load=()=>api<ModelsBalance>('models-balance').then(v=>{if(!cancelled){setBalanceTop(v);setBalanceTopError('')}}).catch(e=>{if(!cancelled)setBalanceTopError(e instanceof Error?e.message:String(e))})
   load()
   const timer=window.setInterval(()=>{if(!document.hidden)load()},60000)
   window.addEventListener('ccb-refresh',load)
   return ()=>{cancelled=true;window.clearInterval(timer);window.removeEventListener('ccb-refresh',load)}
 },[active,session?.instance,billEpoch])
 useEffect(()=>{
   if(!active||offline)return
   const pending=tasks.filter(t=>t.tool_report_count>0&&!claimCache[claimKeyOf(t)])
   if(!pending.length)return
   let cancelled=false
   void (async()=>{
     const updates:Record<string,Record<string,Claim>>={}
     for(const t of pending.slice(0,24)){
       try{
         const tl=await api<Timeline>('timeline',t.contest,t.task,'0')
         const found=reportClaims(tl.items)
         const claims:Record<string,Claim>={}
         for(const [origin,value] of Object.entries(found))claims[origin]=value.claim
         updates[claimKeyOf(t)]=claims
       }catch{updates[claimKeyOf(t)]={}}
       if(cancelled)return
     }
     if(!cancelled&&Object.keys(updates).length)setClaimCache(c=>({...c,...updates}))
   })()
   return ()=>{cancelled=true}
 },[active,offline,reportSig])
 function changePage(i:number){setPage(i);select('');warn('');notify('')}
 function changeTab(id:string,pid:PageKey=pageKey,ws=wsId){
  if(!PAGE_TABS[pid].some(t=>t.id===id))return
  setTabSel(m=>({...m,[ws+'|'+pid]:id}))
  try{localStorage.setItem(`ccb.pagetab.${ws}.${pid}`,id)}catch{}
 }
 function gotoPage(target:GotoDetail){
  const pid=target.page as PageKey
  if(!(pid in PAGE))return
  const idx=PAGE[pid]
  if(idx!==page)changePage(idx)
  if(target.tab)changeTab(target.tab,pid,wsId)
  if(target.anchor)jump(target.anchor)
 }
 const gotoRef=useRef<(d:GotoDetail)=>void>(()=>{})
 gotoRef.current=gotoPage
 useEffect(()=>{
  const onGoto=(ev:Event)=>{
   const detail=(ev as CustomEvent<GotoDetail>).detail
   if(detail&&typeof detail==='object'&&typeof detail.page==='string')gotoRef.current(detail)
  }
  window.addEventListener('ccb-goto',onGoto)
  return ()=>window.removeEventListener('ccb-goto',onGoto)
 },[])
 function openNotice(target:{page:number;anchor?:string}){
  const base=NOTICE_PAGES[target.page]??{page:'overview'}
  gotoPage({...base,anchor:target.anchor})
 }
 function chooseContest(id:string){
  const switched=!!id&&id!==cid
  const targetName=switched?(data?.contests.find(c=>c.id===id)?.name||id):''
  setCid(id);select('');bill(undefined);notify(switched?`已切换赛事范围：${targetName}。题目、平台同步、派发与 BTFLy 交接仅作用于当前赛事；其它赛事档案与录像不会被删除。`:'');
  setPlatformStatus(undefined);setPlatformBlood(undefined);setPlatformStatusError('');platformRevRef.current=null
  if(session&&id)void api('prefs-last-contest',id).catch(()=>{})
 }
 async function run(fn:()=>Promise<void>){
   if(busy)return
   working(true);warn('');notify('')
   try{await fn()}catch(e){warn(e instanceof Error?e.message:String(e))}
   finally{working(false)}
 }
 async function reload(id=cid,t=tid,forPage=page):Promise<Snapshot>{
  const snap=await api<Snapshot>('snapshot',...(t?[id,t]:[]))
  tick(Date.now());setData(snap);disconnect(false)
  if(!snap.contests.find(c=>c.id===id)){chooseContest(snap.contests[0]?.id??'');return snap}
  if(t){setLines(snap.timeline);pin(false)}
  if(forPage===PAGE.usage&&id===cid&&snap.tasks.filter(t=>t.contest===id).map(t=>t.task+":"+t.usage_revision).join()===usageRevision)refreshBill(n=>n+1)
  return snap
 }
 function applyQuietSnapshot(fresh:Snapshot){
  tick(Date.now())
  setData(prev=>{
    if(!prev)return fresh
    return snapshotSignature(prev)===snapshotSignature(fresh)?prev:fresh
  })
 }
 async function quietRefresh(cancelled?:()=>boolean){
  if(quietBusy.current)return
  quietBusy.current=true
  try{
    const fresh=await api<Snapshot>('snapshot',...(tid?[cid,tid]:[]))
    if(cancelled?.())return
    applyQuietSnapshot(fresh)
  }catch{/* 后台刷新失败不打扰当前操作，下一次再试 */}
  finally{quietBusy.current=false}
 }
 function enterSession(v:Session){setSession(v);setData(undefined);setBootState(undefined);changePage(PAGE.overview)}
 function dropSession(){setSession(undefined);setData(undefined);chooseContest('');disconnect(false);setBootState(undefined)}
 function open(newRoot:boolean){void run(async()=>{
    stage('connect')
    try{
      const v=await api<Session|null>(newRoot?'new':'open')
      if(!v)return
      enterSession(v);stage('snapshot')
      try{await reload('','',0)}catch(e){disconnect(true);throw e}
    }finally{stage(undefined)}
 })}
 function openWorkspace(op:'open-workspace'|'new-workspace',path:string){void run(async()=>{
    stage('connect')
    try{
      const v=await api<Session>(op,path)
      if(!v)return
      enterSession(v);stage('snapshot')
      try{await reload('','',0)}catch(e){disconnect(true);throw e}
    }finally{stage(undefined)}
 })}
 async function bootUp(success=''){
   if(busy)return
   working(true);warn('');notify('')
   stage('connect');setBootState(undefined)
   try{
     let v:BootResult
     try{v=await api<BootResult>('boot')}
     catch(e){
       const message=e instanceof Error?e.message:String(e)
       setBootState({state:'error',reason:'boot',message,path:null})
       if(success)notify(success)
       return
     }
     if(isBootOpened(v)){
       enterSession(v.session);stage('snapshot')
       let snap:Snapshot
       try{snap=await reload('','',0)}catch(e){disconnect(true);throw e}
       if(v.last_contest&&snap.contests.some(c=>c.id===v.last_contest))chooseContest(v.last_contest)
       const lines=[...(v.notices??[])]
       if(v.external)lines.push('当前使用外部工作区（可迁回默认目录：设置 → 数据与存储）')
       if(success)lines.unshift(success)
       if(lines.length)notify(lines.join('\n'))
       return
     }
     if(isBootChoose(v)){setBootState(v);if(success)notify(success);return}
     setBootState(v)
     if(success)notify(success)
   }catch(e){warn(e instanceof Error?e.message:String(e))}
   finally{stage(undefined);working(false)}
 }
 function dialog(name:FormName){warn('');notify('');setForm(name)}
 function refresh(){void run(async()=>{
   if(!session){notify('还未选择工作区。');return}
   // 统一刷新入口：通知页面内各卡片（运行总控/存储/官方赛程）一起重读，不再各自重复放刷新按钮
   window.dispatchEvent(new CustomEvent('ccb-refresh'))
   if(offline)stage('connect')
   try{
     setSession(await api<Session>('reconnect'))
     if(offline)stage('snapshot')
     reloadPlatform(n=>n+1)
     await reload();notify('已读取最新档案。')
   }
   catch(e){disconnect(true);throw e}
   finally{stage(undefined)}
 })}
 useEffect(()=>{
    if(!session||busy||offline||form||preview)return
    let cancelled=false
    const tick=setInterval(()=>{
       api<Session>('ping').then(v=>{if(!cancelled&&v.instance!==session.instance)disconnect(true)})
       .catch(()=>{if(!cancelled)disconnect(true)})
    },15000)
    return ()=>{cancelled=true;clearInterval(tick)}
 },[session,busy,offline,form,preview])
 // 常驻内核后台事件推送（R2）：桌面端把 core-serve 事件转发为 Tauri 事件；收到即补拉状态/摘要，
// 下方 3s/8s 轮询仅作慢速兜底。
useEffect(()=>{
   if(!isTauri())return
   let cancelled=false
   let unlisten:(()=>void)|undefined
   listen('ccb-core-event',()=>{if(!cancelled)setCoreEvent(v=>v+1)}).then(fn=>{
     if(cancelled)fn()
     else {
       unlisten=fn
       // 供真窗/自动验收探测事件通道是否真正建立（权限缺失时 catch 走慢速轮询兜底）
       try{(window as unknown as {__ccbCoreEvents?:boolean}).__ccbCoreEvents=true}catch{/* ignore */}
     }
   }).catch(()=>{try{(window as unknown as {__ccbCoreEvents?:boolean}).__ccbCoreEvents=false}catch{/* ignore */}})
   return ()=>{cancelled=true;unlisten?.()}
},[])
// 背景自动拉题/同步可能在本机后台推进；空闲时轻量轮询档案摘要，让总览题目数等状态自动跟上，
 // 无需用户手动点「刷新」。仅在内容确有变化时替换视图状态，避免无谓重绘或打断当前阅读。
 // 平台活跃（已配置且自动同步连通）时 8 秒一次；无平台活跃保持 15 秒，作为慢速兜底。
 useEffect(()=>{
    if(!session||busy||offline||form||preview)return
    let cancelled=false
    const timer=setInterval(()=>{void quietRefresh(()=>cancelled)},platformActive?8000:15000)
    return ()=>{cancelled=true;clearInterval(timer)}
 },[session?.instance,busy,offline,form,preview,tid,cid,platformActive,coreEvent])
 // 平台状态慢速兜底轮询：已配置且 auto_sync 时前台每 3 秒请求 platform-status（不再 1 秒高频）；
 // 窗口 focus / visibilitychange 立即补一次。revision 变化时重取 platform-blood 并安静刷新 snapshot。
 useEffect(()=>{
    if(!active||!cid||offline)return
    let cancelled=false,pending=false
    const payload=JSON.stringify({contest:cid})
    async function checkStatus(){
       if(pending||cancelled)return
       pending=true
       try{
          const st=await api<PlatformStatus>('platform-status',payload)
          if(cancelled)return
          if(!st||st.ok===false){setPlatformStatusError(st?.error||'平台状态读取失败');return}
          setPlatformStatus(st);setPlatformStatusError('')
          const rev=typeof st.revision==='number'?st.revision:0
          const prev=platformRevRef.current
          if(prev===null){platformRevRef.current=rev;return}
          if(rev===prev)return
          try{
             const blood=await api<PlatformBlood>('platform-blood',payload)
             if(cancelled)return
             if(blood&&blood.ok!==false)setPlatformBlood(blood)
             platformRevRef.current=rev
          }catch{return/* 血位刷新失败保留旧 revision，下一次轮询重试 */}
          if(!cancelled)await quietRefresh(()=>cancelled)
       }catch(e){if(!cancelled)setPlatformStatusError(e instanceof Error?e.message:String(e))}
       finally{pending=false}
    }
    void checkStatus()
    const timer=platformAuto?window.setInterval(()=>{if(!document.hidden)void checkStatus()},3000):undefined
    const onWake=()=>{void checkStatus()}
    window.addEventListener('focus',onWake)
    document.addEventListener('visibilitychange',onWake)
    return ()=>{
       cancelled=true
       if(timer!==undefined)window.clearInterval(timer)
       window.removeEventListener('focus',onWake)
       document.removeEventListener('visibilitychange',onWake)
    }
 },[active,cid,offline,session?.instance,platformAuto,tid,platformEpoch,coreEvent])
 useEffect(()=>{void bootUp()},[])
 useEffect(()=>{
    if((page!==PAGE.usage&&page!==PAGE.overview)||!active||!cid)return
    let cancelled=false
    bill(undefined);setBillError('')
    api<Usage>('usage-summary',cid).then(v=>{if(!cancelled)bill(v)}).catch(e=>{if(!cancelled)setBillError(String(e))})
    return ()=>{cancelled=true}
 },[page,cid,active,usageRevision,contest?.event_revision,billEpoch,session?.instance])
 useEffect(()=>{
   if(busy||!active||form||preview||logPlan||reviewOpen||!data?.watchers?.length)return
   let cancelled=false,pending=false
   const timer=setInterval(async()=>{
     if(pending)return
     pending=true
     try{
       const sources=await api<Watch[]>('watch-status')
       if(cancelled)return
       const updates=sources.some(w=>w.status.revision!=null&&w.status.revision>(data.tasks.find(t=>t.contest===w.contest&&t.task===w.task)?.revision??-1))
       if(!updates){
         setData(d=>d?{...d,watchers:sources}:d)
         return
       }
       const fresh=await api<Snapshot>('snapshot',...(tid?[cid,tid]:[]))
       if(cancelled)return
       const current=fresh.tasks.find(t=>t.contest===cid&&t.task===tid)
       if(!pinned&&current&&current.head!==task?.head){
           setLines(fresh.timeline)
       }
       if(!cancelled){tick(Date.now());setData(fresh)}
     }catch(e){if(!cancelled)warn(String(e))}
     finally{pending=false}
   },650)
   return()=>{cancelled=true;clearInterval(timer)}
 },[active,cid,tid,pinned,task?.head,form,preview,logPlan,reviewOpen,data?.watchers?.length,data?.as_of_ms,busy])
 useEffect(()=>{const esc=(e:KeyboardEvent)=>{if(!reading&&!reviewOpen&&!form&&!preview&&!logPlan&&!media&&!batch&&!reopen&&!reviewAction&&e.key==='Escape')closeDetail()};window.addEventListener('keydown',esc);return()=>window.removeEventListener('keydown',esc)},[form,preview,logPlan,reading,media,reviewOpen,batch,reopen,reviewAction])
 function submit(args:string[]){void run(async()=>{
    if(!form)return
    if(form==='backup'||form==='restore-backup'){
       const v=await api<{path:string;manifest_sha256:string;verified_files:number;rebuilt_tasks:number;staging:number}|null>(form,...args)
       if(!v)return
       setForm(undefined)
       notify(form==='backup'?'已核对 '+v.verified_files+' 个文件。请单独保存备份摘要 '+v.manifest_sha256+'　位置 '+pathName(v.path):
         '已恢复 '+v.rebuilt_tasks+' 题。'+(v.staging?'有 '+v.staging+' 项暂存材料需人工核对。':'')+'请打开新工作区 '+pathName(v.path))
       return
    }
    if(form.startsWith('verify-')){
      const v=await api<{verified_files?:number;verified_tasks?:number;verified_segments?:number;unlinked?:number}|null>(form,...args)
      if(v){setForm(undefined);notify(v.verified_segments!=null?'单题和 '+v.verified_segments+' 段录像摘要均通过。另有 '+v.unlinked+' 项手工录像索引未追踪外部文件。':v.verified_tasks!=null?'全场校验通过，共 '+v.verified_tasks+' 题。':'副本校验通过，共 '+v.verified_files+' 项。')}
      return
    }
    if(form==='start'||form==='end'){
       if(!contest)return
       await api('clock',cid,...args,String(contest.event_revision))
       setForm(undefined);await reload();notify('已写入本场档案。');return
    }
    if(form==='contest'){
      const v=await api<{contest:string;name:string;started_ms:number}>('contest-create',...args)
      if(!v)return
      setForm(undefined);chooseContest(v.contest);select('');await reload(v.contest,'')
      gotoPage({page:'tools',tab:'prepare'})
      notify('已创建赛事：'+(v.name??args[0])+'，开始时间 '+time(Number(v.started_ms))+'。');return
    }
    const params=form==='watch'?[cid,tid,...args]:form==='task'?[cid,...args]:[cid,tid,...args,String(task?.revision)]
    const v=await api<unknown>(form==='receipt'?'receipt-proof':form,...params)
    if(!v)return
    setForm(undefined)
    const selected=form==='task'?args[0]:tid
    select(selected);await reload(cid,selected);notify('已保存。')
 })}
 function details(t:Task,keepScroll=false){void run(async()=>{
    const v=await api<Timeline>('timeline',cid,t.task,'0')
    if(v.head!==t.head){await reload();throw Error('题目已更新，请重新打开。')}
    if(!keepScroll){const main=document.querySelector('main');boardScroll.current=main?.scrollTop??0}
    select(t.task);setLines(v)
 })}
 function closeDetail(){select('');requestAnimationFrame(()=>{const main=document.querySelector('main');if(main)main.scrollTop=boardScroll.current})}
 async function copyPath(t:Task){const ok=await writeClipboard(t.path);notify(ok?'已复制相对路径：'+t.path:'复制失败，请手动选择路径复制。')}
 function togglePin(t:Task){
   if(!pinKey)return
   const id=pinIdOf(t)
   setTopPins(cur=>{
     const next=cur.includes(id)?cur.filter(v=>v!==id):[...cur,id]
     try{localStorage.setItem(pinKey,JSON.stringify(next))}catch{}
     return next
   })
 }
 function lastReopen(t:Task){
   try{
     const raw=localStorage.getItem('ccb.reopen-reasons.'+t.contest+'.'+t.task)
     const list=raw?JSON.parse(raw):[]
     return Array.isArray(list)&&list.length?list.at(-1) as {at:number;reason:string}:undefined
   }catch{return undefined}
 }
 function reopenReview(){void run(async()=>{
   if(!task||!reopenReason.trim())throw Error('请填写重开原因。')
   const reason=reopenReason.trim()
   await api('review',cid,tid,'in-review',crypto.randomUUID(),String(task.revision))
   try{
     const key='ccb.reopen-reasons.'+cid+'.'+task.task
     const raw=localStorage.getItem(key)
     const previous=raw?JSON.parse(raw):[]
     localStorage.setItem(key,JSON.stringify([...(Array.isArray(previous)?previous:[]),{at:Date.now(),reason}].slice(-20)))
   }catch{}
   setReopen(false);setReopenReason('')
   await reload();notify('已重开复核：'+task.task+' → 复核中。重开原因已记录在本机。')
 })}
 function openReviewAction(kind:'defer'|'revoke'|'supplement'){
   warn('');notify('');setActionReason('');setSuppPath('');setSuppCategory('note');setReviewAction(kind)
 }
 function submitReviewState(state:'deferred'|'pending',message:string){
   void run(async()=>{
     if(!task)return
     const reason=actionReason.trim()
     if(!reason)throw Error('请填写原因。')
     const rev=task.revision+1
     await api('review',cid,tid,state,crypto.randomUUID(),String(task.revision))
     try{
       const key='ccb.review-notes.'+cid+'.'+task.task
       const raw=localStorage.getItem(key)
       const previous=raw?JSON.parse(raw):[]
       const list=Array.isArray(previous)?previous:[]
       localStorage.setItem(key,JSON.stringify([...list,{rev,reason,state,at:Date.now()}].slice(-50)))
     }catch{}
     setReviewAction(null);setActionReason('')
     await reload();notify(message)
   })
 }
 function importSupplement(){
   void run(async()=>{
     if(!task)return
     const file=suppPath.trim()
     if(!file)throw Error('请填写本机文件路径。')
     const category=suppCategory
     await api('import',cid,tid,category,file,crypto.randomUUID(),String(task.revision))
     setReviewAction(null);setSuppPath('');setSuppCategory('note')
     await reload();notify('已作为补充证据材料导入：'+task.task+'（'+category+'）。')
   })
 }
 function exportData(op:string,args:string[]){
   void run(async()=>{
     const v=await api<{path:string;manifest_sha256?:string;sha256?:string;screenshots?:number;omitted?:number}|null>(op,...args)
     if(v){showMedia(undefined);plan(undefined);showLogPlan(undefined);check([]);notify('已保存至 '+pathName(v.path)+(v.screenshots!=null?'\n已嵌入 '+v.screenshots+' 张 PNG，另有 '+v.omitted+' 张需查看原件。':'')+(v.manifest_sha256?'\n请另存清单 SHA-256　'+v.manifest_sha256:v.sha256?'\n文件 SHA-256　'+v.sha256:''))}
   })
 }
  const disabled=busy||offline
  const workspaceButtons=<div className="actions"><button className="primary" onClick={()=>open(false)}><Folder/>打开工作区</button><button onClick={()=>open(true)}><Plus/>新建工作区</button></div>
  // 第 37 条：取消手工钱包/预算展示与提醒；余额以官方接口实时聚合（官方余额页），用量与自动计费在用量/计费页。
  const info=<section><h2>本机状态</h2>
    <Row icon={<Database/>} title="归档后台">{health}</Row>
    <Row icon={<Video/>} title="录制服务">{rec.label}</Row>
    <Row icon={<ChartNoAxesColumn/>} title="用量统计">{billError?'用量读取失败':usage?.tokens!=null?usage.tokens.toLocaleString()+' Token':'暂无数据'}</Row>
    <Row icon={<WalletIcon/>} title="官方余额与计费">在「用量与费用 → 官方余额 / 已归属用量」查看官方接口实时余额与自动计费；手工钱包与预算已取消。</Row>
   </section>
 const platformStateText=platformStatusText(platformStatus,platformStatusError,now)
 const topBal=topBalanceView(balanceTop)
 const topBalText=topBal?((topBal.currency==='CNY'?'¥':topBal.currency==='USD'?'$':topBal.currency+' ')+topBal.amount.toLocaleString('zh-CN',{minimumFractionDigits:2,maximumFractionDigits:2})):''
 const chooseView=!session&&isBootChoose(bootState)?bootState:undefined
 const errorView=!session&&bootState&&!isBootOpened(bootState)&&!isBootChoose(bootState)?bootState:undefined
 const overviewStart=!session?chooseView?<><section className="start bootstart"><FolderOpen className="big"/><div>
   <h1>发现多份工作区档案</h1>
   <p>{chooseView.message||'默认位置下有多份工作区档案，请选择要打开的一份。'}</p>
   <div className="candidates">{chooseView.candidates.map(c=><div className="candidate" key={c.path}>
     <div><strong>{pathName(c.path)}</strong><small>编号 {c.workspace_id}　更新 {time(c.updated_ms)}　赛事 {c.contests} 场</small></div>
     <button className="primary" disabled={busy} onClick={()=>openWorkspace('open-workspace',c.path)}>打开此工作区</button>
   </div>)}</div>
   <div className="actions">
     <button disabled={busy} onClick={()=>open(false)}><Folder/>打开其它目录…</button>
     <button disabled={busy} onClick={()=>openWorkspace('new-workspace',chooseView.default_workspace)}><Plus/>在默认位置新建…</button>
   </div>
   <p className="hint">默认位置：{pathName(chooseView.default_workspace)}</p>
 </div></section>{info}</>:errorView?<><section className="start bootstart"><OctagonAlert className="big"/><div>
   <h1>打开比赛档案</h1>
   <p>未能自动打开上次的工作区。可以重试、手动打开工作区，或找回旧档案。</p>
   <p className="bootreason">{errorView.message}</p>
   {errorView.path&&<p className="path">{pathName(errorView.path)}</p>}
   <small>原因：{bootReasons[errorView.reason]??errorView.reason}（{errorView.reason}）</small>
   <div className="actions">
     <button className="primary" disabled={busy} onClick={()=>void bootUp()}><RefreshCw/>重试</button>
     <button disabled={busy} onClick={()=>open(false)}><Folder/>打开工作区</button>
     <button disabled={busy} onClick={()=>open(true)}><Plus/>新建工作区</button>
     <button disabled={busy} onClick={()=>open(false)}><FolderOpen/>找回旧档案</button>
   </div>
   {errorView.default_workspace&&<p className="hint">默认工作区位置：{pathName(errorView.default_workspace)}</p>}
 </div></section>{info}</>:<><section className="start"><Folder className="big"/><div><h1>打开比赛档案</h1><p>选择已有工作区，或在空文件夹中创建档案。</p>{workspaceButtons}</div></section>{info}</>:null
 // ---------- 总览：运行总控 / 赛中进度 / AI 调度与值守 / 恢复与提醒 / 本机信息 ----------
   const localNowText=`${formatLocalTime(now)}（${localZoneLabel()}）`                                                                                     
  const clockTitle=!contest?'未登记计时起点':contest.ended_ms?`已运行时长（已结束，累计非倒计时）：${clock} · 本机时间 ${localNowText}`:contest.started_ms!=null?(contest.started_ms>now?`比赛尚未开始 · 本机时间 ${localNowText}`:`已运行时长（累计，非倒计时）：${clock} · 本机时间 ${localNowText}`):`未登记计时起点 · 本机时间 ${localNowText}`
  const contestStatusText=contest?(!contest.started_ms?'未登记开始时间':contest.ended_ms?'已结束':contest.started_ms>now?'未开始':'进行中'):'尚未登记赛事'
  const storageText=storage?(storage.free_bytes!=null?`可用 ${pretty(storage.free_bytes)}`:'可用空间未知'):'读取中…'
  const pendingItems=[
   {label:'待人工复核',n:todo.length,unit:'题'},
   {label:'回执待核',n:tasks.filter(t=>t.needs_receipt_review).length,unit:'题'},
   {label:'材料缺失',n:tasks.filter(t=>t.unregistered.length>0).length,unit:'题'},
   {label:'日志读取中断',n:watchers.filter(w=>w.status.error).length,unit:'路'},
  ].filter(i=>i.n>0)
  // 首屏四组（C09）：当前赛事 / 数据新鲜度 / 录制与存储 / 未完成事项；详细控制台与生命周期在下方
  const overviewControl=<>
   <section className="ov-summary" aria-label="总览首屏摘要">
    <div className="ov-card ov-current" data-group="contest">
     <h3>当前赛事</h3>
     <h2>{contest?.name??'尚未登记赛事'}</h2>
     {contest?<div className="ov-kv">
       <span>状态 <b>{contestStatusText}</b></span>
       <Row title="已建档题目">{tasks.length} 题</Row>
       <span>已运行时长 <b>{clock}</b>（累计，非倒计时）</span>
       <span>本机时间 <b>{localNowText}</b></span>
     </div>:<p>档案目录已连接。登记实际赛事后即可按题保存材料。</p>}
     <div className="actions">
      {contest&&<>{!contest.ended_ms?<button onClick={()=>dialog(contest.started_ms?'end':'start')}>{contest.started_ms?'结束计时':'开始计时'}</button>:<small>已结束　{localTimeWithZone(contest.ended_ms)}</small>}</>}
      <button className={contest?'':'primary'} onClick={()=>dialog('contest')}><Plus/>新建赛事</button>
     </div>
    </div>
    <div className="ov-card ov-fresh" data-group="freshness">
     <h3>数据新鲜度</h3>
     <div className="ov-kv">
      <span>档案读取 <b>{data?.as_of_ms?localTimeWithZone(data.as_of_ms):'尚未读取'}</b></span>
      <span>平台同步 <b>{platformStateText}</b></span>
      <span>运行总控 <b>每 5 秒自动刷新</b> · 随右上角「刷新」立即重读</span>
      <span>本机时间 <b>{localNowText}</b></span>
     </div>
    </div>
    <div className="ov-card ov-capture" data-group="capture">
     <h3>录制 / 存储</h3>
     <div className="ov-kv">
      <span>录制 <b>{rec.label}</b>{rec.alert?' · 需要核查':''}{rec.remaining!=null?` · 授权剩余约 ${rec.remaining} 秒`:''}</span>
      <span>存储 <b>{storageText}</b>{storage?.cache_bytes?` · 缓存 ${pretty(storage.cache_bytes)}`:''}</span>
      <span>OBS 录像入口在「屏幕墙 → 录像与截图」；存储位置与清理在「设置 → 本机工作区与存储」</span>
     </div>
     <div className="actions">
      <button type="button" onClick={()=>gotoPage({page:'settings',tab:'workspace'})}>管理存储</button>
      <button type="button" onClick={()=>gotoPage({page:'screens',tab:'recordings'})}>录像与截图</button>
     </div>
    </div>
    <div className="ov-card ov-pending" data-group="pending">
     <h3>未完成事项</h3>
     {pendingItems.length?<ul className="ov-pending-list">{pendingItems.map(i=><li key={i.label}><span>{i.label}</span><b>{i.n} {i.unit}</b></li>)}</ul>:<p className="hint">无未完成事项。</p>}
     </div>
     </section>
     {contest&&<ControlBar contest={contest} disabled={disabled} notify={notify} reload={()=>reload().then(()=>{})}/>}
     {contest&&<SwarmLiveCard solved={solvedLedger.length} total={tasks.length}/>}
     {contest&&<LifecycleBar key={'life-'+contest.id} contest={contest} busy={busy} offline={offline} run={run} reload={()=>reload().then(()=>{})} notify={notify} rec={{...rec,open:()=>gotoPage({page:'screens',tab:'recordings'})}} onDisconnect={()=>void run(async()=>{await api('shutdown');dropSession();changePage(PAGE.overview);notify('已断开归档后台。')})}/>}
     {contest&&<PlatformQuickCard key={'pq-'+contest.id} contestId={contest.id} disabled={disabled} notify={notify} reload={async()=>{reloadPlatform(n=>n+1);await reload()}} onOpenPlatform={()=>gotoPage({page:'tools',tab:'platform'})}/>}
     <AutomationSwitch disabled={disabled} notify={notify}/>
     <DepsEnvCard/>
     </>
 const overviewProgress=<>
 <section><h2>赛中进度摘要</h2>
  {contest?<>
   <Row title="题目进度">已建档 {tasks.length} 题 · 已解出 {solvedLedger.length} 题 · 已复核 {tasks.filter(t=>t.review==='done').length} 题 · 待人工复核 {todo.length} 题</Row>
   <Row title="待复核与回执">待人工复核 {todo.length} 题 · 回执待核 {tasks.filter(t=>t.needs_receipt_review).length} 题 · 材料缺失 {tasks.filter(t=>t.unregistered.length>0).length} 题</Row>
   <Row title="异常">读取中断 {watchers.filter(w=>w.status.error).length} 路 · 异常题目 {tasks.filter(t=>failed(t)).length} 题 · 告警日志 {watchers.filter(w=>w.status.warning).length} 路</Row>
   <Row title="录制与提醒">录制 {rec.label}{rec.alert?' · 需要核查':''}{rec.remaining!=null?` · 授权剩余约 ${rec.remaining} 秒`:''}</Row>
   <p className="platformstate" role="status">平台状态：{platformStateText}</p>
   <div className="actions"><button onClick={()=>gotoPage({page:'review',tab:'todo'})}>查看待复核</button><button onClick={()=>gotoPage({page:'review',tab:'receipts'})}>查看回执与凭证</button><button onClick={()=>gotoPage({page:'usage',tab:'wallet'})}>查看官方余额</button></div>
  </>:<p className="hint">尚未登记赛事；在「运行总控」新建赛事后即可查看赛中进度。</p>}
 </section>
 </>
 const overviewAi=session
  ?<AiAssistantCard key={'ai-'+cid} snapshot={data} contest={contest} tasks={tasks} watchers={watchers} clock={clock} recording={{label:rec.label,alert:rec.alert,remaining:rec.remaining}} onOpenSettings={()=>gotoPage({page:'settings',tab:'models'})} onNavigate={(p,t)=>gotoPage({page:p,tab:t})} reload={()=>reload().then(()=>{})}/>
  :<p className="hint">打开工作区后可使用 AI 调度助手与自动调度。</p>
 const overviewRecovery=<>
 {session?<RecoveryCard key={session.instance}/>:<p className="hint">打开工作区后可读取启动恢复摘要。</p>}
 <section><h2>提醒概览</h2>
  <Row title="待人工复核">{todo.length} 题</Row>
  <Row title="回执待核">{tasks.filter(t=>t.needs_receipt_review).length} 题</Row>
  <Row title="日志告警">{watchers.filter(w=>w.status.error||w.status.warning).length} 路</Row>
  <Row title="录制提醒">{rec.alert?'需要核查':rec.remaining!=null?'授权剩余约 '+rec.remaining+' 秒':rec.label}</Row>
  <div className="actions"><button onClick={()=>gotoPage({page:'usage',tab:'wallet'})}>查看官方余额</button><button onClick={()=>gotoPage({page:'screens',tab:'recordings'})}>录像与截图</button>{session&&<button onClick={()=>gotoPage({page:'overview',tab:'info'})}>本机信息</button>}</div>
 </section>
 </>
 function locateSolved(e:SolvedEntry){
   const id=String(e.task_id||e.task||'')
   const title=String(e.title||'')
   const found=tasks.find(t=>t.task===id)||tasks.find(t=>t.title===title)||tasks.find(t=>t.task===String(e.checkpoint_id||''))
   if(!found){warn('当前赛事题目档案中未找到：'+(title||id||'该题'));return}
   details(found)
   window.setTimeout(()=>{
     const target=document.getElementById('task-submit')
     if(target){target.scrollIntoView({block:'center'});(target as HTMLElement).focus?.({preventScroll:true})}
   },260)
 }
 const overviewPage=<>
  {contest&&<div className="ov-blood-row"><BloodStrip blood={platformBlood}/><span className="hint">我方血位</span></div>}
  {contest&&<SolvedTicker entries={solvedLedger} onLocate={locateSolved}/>}
  {activeTab==='control'&&overviewControl}
  {activeTab==='progress'&&overviewProgress}
  {activeTab==='ai'&&<>{overviewAi}<div className="ov-ai-extra"><KnowledgeCard/><SandboxCenter disabled={disabled}/></div></>}
  {activeTab==='recovery'&&overviewRecovery}
  {activeTab==='info'&&<><EnvCheckCard/>{info}</>}
 </>
 const solvedByTask=new Map<string,SolvedEntry>()
 for(const e of solvedLedger){if(e.verified===false||e.pending===true)continue;for(const k of [e.task_id,e.task,e.checkpoint_id])if(k)solvedByTask.set(String(k),e)}
 const renderItem=(t:Task)=>{
 const blood=platformBlood?.entries?.[t.task]
 const solved=solvedByTask.get(t.task)
 return <button className="item" key={t.task} onClick={()=>details(t)}>
   <span><small>{t.category} / {t.task}</small><b>{t.title}</b></span>
   <span title={time(t.last_ms)}>{t.source?originName(t.source):'尚无材料'} · r{t.revision}<small>{since(t.last_ms,now)}</small>
   <small className={failed(t)?'trouble':''}>{[logLabel(t),t.runs?t.runs+' 次日志运行':''].filter(Boolean).join(' · ')}</small>
   {latest(t)>0&&<small>最近同步 {time(latest(t))}</small>}
   <small>运行数 {runCount(t)}</small>
   <small>最后活动 {lastActivity(t)?time(lastActivity(t)):'—'}</small>
   <small className={stateClass(t)}>{solved?'已解出':stateText(t)}</small>
   {conflictFor(t)&&<small className="badge conflict">两方结论不一致</small>}</span>
   <span>{solved?'已解出':t.review_label}<small>{t.receipt_label}</small>{solved&&<small>FLAG {solved.flag}</small>}{t.tool_report_count>0&&<small>工具自报 {t.tool_report_count} 条</small>}
   {Object.entries(claimsFor(t)).map(([key,claim])=><small key={key}>来源 {key==='swarm'?'蜂群':'BTFly'} · {claimLabel[claim]}</small>)}
   {isPinned(t)&&<small className="badge pinned">已置顶</small>}</span>
   <ChevronRight/></button>
}
 const renderWallItem=(t:Task)=><div className="wall-assign-card" key={t.task}>{renderItem(t)}<WallAssign contestId={cid} taskId={t.task} value={wallAssign[t.task]||''} onChanged={reloadWallAssign}/></div>
 const pendingGroups=(()=>{
   const order=[['both','两方来源（swarm + btfly）'],['swarm','蜂群来源（swarm）'],['btfly','BTFly 来源（btfly）'],['none','无工具自报来源']] as const
   const map=new Map<string,{key:string;label:string;items:Task[]}>()
   for(const [key,label] of order)map.set(key,{key,label,items:[]})
   for(const t of filtered){
     const c=claimsFor(t)
     const hasSwarm=c.swarm!==undefined,hasBtfly=c.btfly!==undefined
     const key=hasSwarm&&hasBtfly?'both':hasSwarm?'swarm':hasBtfly?'btfly':'none'
     map.get(key)!.items.push(t)
   }
   return order.map(([key])=>map.get(key)!).filter(g=>g.items.length)
 })()
 const toolbarFind=<label className="find"><Search/><input placeholder="题名、题号、分类、来源或关联运行" aria-label="筛选题目" value={q} onChange={e=>search(e.target.value)}/></label>
 const toolbarScope=<select aria-label="筛选状态" value={scope} onChange={e=>setScope(e.target.value)}><option value="all">全部状态</option><option value="connected">关联日志</option><option value="failed">读取中断</option><option value="receipt">回执待核</option><option value="review">仅看需人工复核</option><option value="missing">仅看材料缺失</option></select>
const toolbarOrder=<select aria-label="排序题目" value={order} onChange={e=>setOrder(e.target.value as typeof order)}><option value="default">默认排序（置顶/异常/最近）</option><option value="task">题号升序</option><option value="title">按标题排序</option><option value="recent">最近入档</option></select>
const resetTaskFilter=()=>{search('');setScope('all');setOrder('default');try{if(filterKey)localStorage.removeItem(filterKey)}catch{/* ignore */}}
// C40：大列表（>120 题）窗口化渲染，只渲染可视区 + 缓冲；小列表保持原 DOM 行为。
const taskList=(items:Task[],cls='list')=>items.length>120
 ?<VirtualList<Task> items={items} itemHeight={116} getKey={t=>t.task} renderItem={renderItem} ariaLabel="题目列表（窗口化渲染）"/>
 :<div className={cls}>{items.map(renderItem)}</div>
 const emptyHint=(label:string)=><p>{q||scope!=='all'?'没有匹配的档案。':label}</p>
 const platformState=contest?<p className="platformstate" role="status">平台状态：{platformStateText}</p>:null
 // ---------- 屏幕墙：实时画面 / 录像与截图 / 设备 ----------
 const liveBoard=<>
 {contest&&<SolvedTicker entries={solvedLedger} onLocate={locateSolved}/>}
 <div className="toolbar">{toolbarFind}{toolbarScope}{toolbarOrder}
  <button onClick={()=>tiles(!grid)}>{grid?<List/>:<LayoutGrid/>}{grid?'列表':'屏幕墙'}</button>
  <button type="button" className="plain" onClick={resetTaskFilter}>重置筛选</button></div>
 <p className="hint">{filtered.length} 题　显示本机最近入档记录。　每道题可在卡片下方直接设置「解题方」（蜂群 / BTFLy / 人工 / 暂停），蜂群与 BTFLy 各自一次只跑一道。　运行数与最后活动来自当前日志关联，无则显示「—」。</p>
 {platformState}
 {contest&&<div className="ov-blood-row"><BloodStrip blood={platformBlood}/></div>}
 {!filtered.length?emptyHint('尚未登记题目。'):grid?<div className="grid">{filtered.map(renderWallItem)}</div>:<div className="list wall-list">{filtered.map(renderWallItem)}</div>}
 </>
 const recordingsPane=<>
  <section><h2>OBS 录像</h2>
   {contest
    ?<ObsRecordingPanel contestId={contest.id} contestName={contest.name}/>
    :<p className="hint">请先选择赛事，再配置 OBS 录像。</p>}
  </section>
  <details className="advanced" open>
   <summary>旧版内置录制（兼容保留）</summary>
   <section><p>默认录制入口为上方 OBS 录像页；旧 FFmpeg 单屏录制窗口仅作兼容保留，不再默认弹出。旧会话与旧录像仍可在此打开核验。</p>
    <p className="hint">当前录制服务：{rec.label}{rec.remaining!=null?`　授权剩余约 ${rec.remaining} 秒`:''}{rec.alert?'　状态需要核查，请到「屏幕墙 → 录像与截图」OBS 录像页检查。':''}</p>
    <button onClick={rec.open}><Video/>旧录像录制窗口（兼容，仅旧 FFmpeg 用）</button></section>
  </details>
  <section><h2>录像与截图索引</h2>
   <p>录像索引与截图作为材料登记在题目档案中。在题目详情抽屉里可关联录像区间、预览含原片副本、核对录像原片，并导出含截图的 WP 材料页。</p>
   <div className="actions"><button onClick={()=>gotoPage({page:'archive',tab:'all'})}>打开全部题目</button></div>
  </section>
 </>
 const screensPage=<>
  {activeTab==='live'&&liveBoard}
  {activeTab==='recordings'&&recordingsPane}
 </>
 // ---------- 人工复核：待复核 / 已处理 / 回执与凭证 ----------
 const doneTasks=tasks.filter(t=>t.review==='done').filter(matchTask).sort(sortTasks)
 const receiptTasks=tasks.filter(t=>t.needs_receipt_review||Object.keys(t.origins).some(k=>k.includes('回执'))).filter(matchTask).sort(sortTasks)
 const reviewTodoPane=<>
 <div className="toolbar">{toolbarFind}{toolbarScope}{toolbarOrder}<button type="button" className="plain" onClick={resetTaskFilter}>重置筛选</button></div>
 <p className="hint">{filtered.length} 题</p>
 {platformState}
 {!filtered.length?emptyHint('暂无待复核事项。'):<div className="reviewgroups">{pendingGroups.map(g=><section className="reviewgroup" key={g.key}>
   <h3>{g.label}（{g.items.length}）</h3>
   {taskList(g.items)}
 </section>)}</div>}
 </>
 const reviewDonePane=<>
 <div className="toolbar">{toolbarFind}{toolbarScope}{toolbarOrder}<button type="button" className="plain" onClick={resetTaskFilter}>重置筛选</button></div>
 <p className="hint">{doneTasks.length} 题　已复核完成的事项；可点开详情查看复核历史与回执记录。</p>
 {doneTasks.length?taskList(doneTasks):emptyHint('暂无已复核事项。')}
 </>
 const reviewReceiptsPane=<>
 <div className="toolbar">{toolbarFind}{toolbarScope}{toolbarOrder}<button type="button" className="plain" onClick={resetTaskFilter}>重置筛选</button></div>
 <p className="hint">{receiptTasks.length} 题　需回执复核或已有回执来源（07-回执）的题目；可点开详情查看平台凭证与回执记录。</p>
 {receiptTasks.length?taskList(receiptTasks):emptyHint('暂无回执相关题目。')}
 </>
 const reviewPage=<>
  {activeTab==='todo'&&reviewTodoPane}
  {activeTab==='done'&&reviewDonePane}
  {activeTab==='receipts'&&reviewReceiptsPane}
 </>
 // ---------- 题目档案：全部题目 / 日志与批量登记 / 目录核对 ----------
const missingTasks=tasks.filter(t=>t.unregistered.length>0)
const archiveAllPane=<>
  <div className="toolbar">{toolbarFind}{toolbarScope}{toolbarOrder}
   <button onClick={()=>{changeTab('logs');setSearch(true)}}><Search/>搜日志</button>
   <button onClick={()=>{changeTab('logs');startBatch(true)}}>批量登记</button>
   <button onClick={()=>dialog('task')}><Plus/>登记题目</button>
   <button type="button" className="plain" onClick={resetTaskFilter}>重置筛选</button></div>
  <p className="hint">{filtered.length} 题　显示本机最近入档记录。{filtered.length>120?'（超过 120 题自动窗口化渲染，仅渲染可视区）':''}　搜索/筛选/排序按赛事记忆。</p>
  {platformState}
  {!filtered.length?emptyHint('尚未登记题目。'):taskList(filtered)}
 </>
 const archiveLogsPane=<>
  <section><h2>日志检索</h2><p>按关键字搜索全部已归档日志内容，命中结果可直接打开对应题目或日志。</p>
   <div className="actions"><button disabled={!contest} onClick={()=>setSearch(true)}><Search/>搜日志</button></div></section>
  <section><h2>批量登记</h2><p>粘贴多行材料或日志路径，一次预览并登记到本场对应题目。</p>
   <div className="actions"><button disabled={!contest} onClick={()=>startBatch(true)}>批量登记</button></div></section>
  <section><h2>当前日志关联（{watchers.length} 路）</h2>
   <p className="hint">读取中断 {watchers.filter(w=>w.status.error).length} 路。日志读取中断或内容变化会在页面顶部告警。</p>
   {watchers.length?<div className="list">{watchers.map(w=><Row key={[w.task,w.source,w.run].join('/')} title={w.task+' / '+(w.filename||w.run)}>{sources[w.source]} · {w.status.error?'读取中断':w.status.warning?'内容变化':'正常'} · {w.last_sync_ms?time(w.last_sync_ms):'尚未同步'}</Row>)}</div>:<p className="hint">尚未关联本地日志。</p>}
  </section>
 </>
 const archivePage=<>
  {activeTab==='all'&&archiveAllPane}
  {activeTab==='logs'&&archiveLogsPane}
  {activeTab==='catalog'&&<CatalogCheck key={'catalog-'+cid} contestId={cid} tasks={tasks} platformStatus={platformStatus} platformStatusError={platformStatusError}/>}
 </>
 // ---------- 用量与费用：官方余额 / 已归属用量 / 按题核算 / 接口档案与计费 ----------
const billNotice=billError?<div className="notice" role="alert"><span>用量读取失败，当前合计未知。{billError}</span><button onClick={()=>refreshBill(n=>n+1)}>重试读取用量</button></div>:!usage?<p>正在核对本场用量…</p>:null
const usageObservations=(usage as (Usage&{observations?:number})|undefined)?.observations
const unallocatedRows=(usage?.breakdown??[]).filter(r=>!r.link?.wallet)
// 第 37 条：手工钱包/配额与「本场预算」已取消；官方余额页改为实时官方接口聚合（BalancePane）。
const walletPane=<>
  <BalancePane/>
  <section><h2>计费口径</h2>
   <p className="hint">余额按官方 API 账号实时聚合，不再手工登记钱包/配额，不设预算、不发预算告警。官方余额失败、过期或未接入会如实显示，不伪造。</p>
   <UsageBasisNote/>
  </section>
 </>
const usagePane=<>
 {billNotice}
 {usage&&<>
  <section><h2>已归属用量</h2>
   <p>仅汇总本场已登记/导入的最终用量与账期核对结果；与官方 API 自动计费分开记录。</p>
   <div className="actions">{['xlsx','csv','json'].map(ext=><button key={ext} onClick={()=>exportData('bill-file',[cid,ext])}>导出 {ext.toUpperCase()}</button>)}</div><p className="hint">CSV 按题汇总，XLSX 另附接口明细。XLSX 与 JSON 含账期核对。JSON 含账户别名与冲突信息，需私人保管。</p>
   <Row title="调用统计">{usage.requests} 次　{usage.tokens?.toLocaleString()??'未知'} Token{usageObservations!=null?`　（观测 ${usageObservations} 条；同一服务商/账户/请求编号的重复观测已合并为一次请求）`:''}</Row>
   <Row title="实付">{cost(usage.actual_micros)}</Row><Row title="估算">{estimateLabel([usage])}</Row>
   <Row title="未分摊">{unallocatedRows.length?`${unallocatedRows.length} 组 / ${unallocatedRows.reduce((n,r)=>n+r.totals.requests,0)} 次请求（未匹配到本场接口账户，不计入任何接口）`:'无'}</Row>
   <Row title="未计费用量">{usage.unknown_cost} 次费用未知{usage.unstructured>0?` · ${usage.unstructured} 份原件未对账`:''}</Row>
   <UsageBasisNote/>
   {usage.conflicts.length>0&&<p role="alert">{usage.conflicts.length} 项冲突未计入。{usage.conflicts.map(k=>k.provider+' / '+k.account+' / '+k.request_id+(k.reason==='price-version-mismatch'?'（同版本单价不一致）':k.reason==='multiple-prices'?'（同一请求有多种价格）':'')).join('，')}</p>}</section>
  <AutoBillingCard/>
  {contest&&<Statements key={cid} contest={contest} usage={usage} refresh={()=>void run(async()=>{await reload();notify('已保存账期核对记录。')})} saveCsv={()=>exportData('statement-csv',[cid,'csv'])}/>}
 </>}
 </>
const tasksPane=<>
 {billNotice}
 {usage&&<>
  <Allocations key={cid} rows={usage.breakdown??[]} save={()=>exportData('model-csv',[cid,'csv'])}/>
  <section><h2>按题核算</h2>{tasks.map(t=>{const u=usage.tasks[t.task];return <Row key={t.task} title={t.title}>{u?.tokens!=null?u.tokens+' Token · 实付 '+cost(u.actual_micros):'暂无用量'} <button onClick={()=>details(t)}>查看</button></Row>})}</section>
 </>}
 </>
const profilesPane=<>
 {contest&&<Profiles key={cid} contest={contest} rows={usage?.breakdown} refresh={()=>void run(async()=>{await reload();notify('已保存本场接口档案。')})}/>}
 <BillingCatalog/>
 {usage?.rates?.length?<section>
  <details open><summary>本场价格版本（{usage.rates.length}）</summary>
   <p>按每条用量记录随附的单价估算，仅用于没有实付或已登记估算的请求。</p>
   {usage.rates.map(r=><div className="wallet" key={JSON.stringify([r.provider,r.account,r.model,r.version])}>
     <strong>{r.provider} / {r.account}　{r.model} · {r.version}</strong>
     {r.conflict&&<p role="alert">同一价格版本有多套单价，依赖这些单价的估算未计入。</p>}
     {r.prices.map((p,i)=><p key={i}>{p.currency} / {p.unit_tokens.toLocaleString()} Token　普通输入 {p.input_micros/1e6}　普通输出 {p.output_micros/1e6}　缓存读 {p.cache_read_micros/1e6}　缓存写 {p.cache_write_micros/1e6}　推理 {p.reasoning_micros/1e6}</p>)}
   </div>)}
  </details>
 </section>:<p className="hint">本场尚无价格版本记录；登记带单价的用量或接口档案后会显示在这里。</p>}
 </>
const usagePage=<>
 {activeTab==='wallet'&&walletPane}
 {activeTab==='usage'&&usagePane}
 {activeTab==='tasks'&&tasksPane}
 {activeTab==='profiles'&&profilesPane}
 </>
 // ---------- 比赛工具：赛事准备台 / 赛前检查 / 平台与派发 / 交接与提交网关 / 材料与导出 ----------
 const toolsPage=<>
  {activeTab==='prepare'&&<>
   {session
    ?<PreparePanel contest={contest} disabled={disabled} notify={notify} reload={()=>reload().then(()=>{})} onCreated={id=>{chooseContest(id);void reload(id,'').then(()=>{})}}/>
    :<p className="hint">请先连接工作区，再填写赛事名称/平台/模型。</p>}
  </>}
  {activeTab==='preflight'&&<>
   {session&&<Preflight key={session.instance} contest={contest} watchers={watchers} recording={rec.label} now={now} run={run}/>}
   <EnvCheckCard/>
   <p className="hint">赛前检查覆盖归档后台、录制服务、日志关联与本地存储；环境检查列出本机依赖项，按提示修复后点右上角「刷新」可重新检查。</p>
  </>}
  {activeTab==='platform'&&<>
   {contest
    ?<PlatformPanel contest={contest} disabled={disabled} notify={notify} reload={()=>{reloadPlatform(n=>n+1);return reload().then(()=>{})}}/>
    :<section><h2>平台与派发</h2><p>请先在「总览 → 运行总控」登记或选择赛事，然后在这里配置平台、同步进度、读题与派发 BTFLy。</p></section>}
  </>}
  {activeTab==='handoff'&&<>
   <section><h2>交接与提交网关</h2>
    {contest
     ?<HandoffQueue contest={contest} tasks={tasks} reload={()=>reload().then(()=>{})} onOpenTask={t=>details(t)} onPlatform={()=>gotoPage({page:'tools',tab:'platform'})} onSettings={()=>gotoPage({page:'settings',tab:'contest'})}/>
     :<p className="hint">请先选择赛事，再查看交接队列；未登记题目时，请先在「题目档案 → 全部题目」登记题目或批量导入材料。</p>}
   </section>
  </>}
  {activeTab==='materials'&&<>
   <section><h2>材料与导出</h2><p>本地副本包含原始资料，未经脱敏。不要直接对外提交。</p>
   {contest&&<div className="actions"><button onClick={()=>exportData('report',[cid])}><FileText/>保存离线报告</button><button onClick={()=>void run(async()=>plan(await api<Preview>('preview-contest',cid)))}><ArrowDownToLine/>预览全场副本</button></div>}
   <div className="actions"><button onClick={()=>dialog('verify-review')}>核验复核材料</button><button onClick={()=>dialog('verify-logs')}>核验日志副本</button><button onClick={()=>dialog('verify-export')}><FileCheck/>校验单题副本</button><button onClick={()=>dialog('verify-media')}>校验含原片副本</button><button onClick={()=>dialog('verify-contest')}><ClipboardCheck/>校验全场副本</button></div></section>
  </>}
 </>
 // ---------- 设置：工作区与存储 / 模型中心 / Agent / 比赛与平台 / 录制与通知 / MCP / 诊断 ----------
 const settingsWorkspace=<>
  <section><h2>本机工作区</h2>{session?<><p className="path">{pathName(session.root)}</p>
   <Row title="工作区编号">{session.workspace_id}</Row><Row title="归档进程">{offline?'状态未知':session.pid}</Row>
   <Row title="最近读取">{time(data?.as_of_ms??null)}</Row>
   <p>关闭窗口将收起到托盘。托盘退出界面后，独立归档后台继续运行。</p>
   <button onClick={()=>void run(async()=>{await api('shutdown');dropSession();changePage(PAGE.overview)})}>关闭归档后台并断开</button></>:workspaceButtons}</section>
  <section><h2>整库备份与迁移</h2>
   {session?<p>请先关闭归档后台并断开，再备份或恢复。关闭后台会解除本地日志关联和外部摘要查询授权。</p>:<>
   <p>私人备份包含全部赛事、WP、暂存与审计资料。请单独保管校验摘要，勿随程序分发。</p>
   <div className="actions"><button onClick={()=>dialog('backup')}>备份整个工作区</button><button onClick={()=>dialog('verify-backup')}>核验整库备份</button><button onClick={()=>dialog('restore-backup')}>恢复到新目录</button></div></>}
  </section>
  <DataStorage busy={busy} error={error} session={session} offline={offline} run={run} notify={notify} onClosed={dropSession} onMigrated={msg=>{dropSession();void bootUp(msg)}}/>
 </>
 const settingsModels=<>
  <p className="hint">模型中心集中管理模型服务与 API Key；Agent 与 AI 调度共用这里的模型配置。</p>
  <ModelsCenter busy={busy} error={error} run={run} notify={notify}/>
 </>
 const settingsAgent=<>
  <p className="hint">集中管理 Agent 的技能、经验、规则、工具审批与自动化；对话请到侧栏「中控台 Agent」。</p>
  <AgentSettings busy={busy} error={error} run={run} notify={notify}/>
 </>
 const settingsContest=<>
  {contest
   ?<PlatformPanel contest={contest} disabled={disabled} notify={notify} reload={()=>{reloadPlatform(n=>n+1);return reload().then(()=>{})}}/>
   :<section><h2>比赛与平台</h2><p>尚未选择赛事。请先在「总览 → 运行总控」登记或选择赛事，再配置平台、交接与提交网关。</p></section>}
  {session&&<div className="actions"><button onClick={()=>gotoPage({page:'tools',tab:'platform'})}>打开平台与派发</button><button onClick={()=>gotoPage({page:'tools',tab:'handoff'})}>交接与提交网关</button></div>}
 </>
 const settingsRecording=<>
  <RuntimeStatus/>
  <section><h2>录制与通知</h2>
   <Row title="录制服务">{rec.label}</Row>
   <Row title="授权剩余">{rec.remaining!=null?rec.remaining+' 秒':'—'}</Row>
   <Row title="录制提醒">{rec.alert?'需要核查':'正常'}</Row>
   <p>默认使用 OBS 录像：请到「屏幕墙 → 录像与截图」的 OBS 录像页确认显示器、摄像头、授权时长与分段后开始录制。旧版内置 FFmpeg 单屏录制窗口仅作兼容保留，不再默认弹出。</p>
   <div className="actions"><button onClick={()=>gotoPage({page:'screens',tab:'recordings'})}><Video/>打开 OBS 录像页</button><button className="plain" onClick={rec.open}>旧录像录制窗口（兼容，仅旧 FFmpeg 用）</button></div>
   <p className="hint">通知与提醒：顶栏通知中心汇总待复核、回执、存储与录制提醒；点击通知会跳转到对应页面与子栏。</p>
  </section>
 </>
 const settingsMcp=<>
  <p className="hint">外部接入（MCP）用于把本场材料以只读方式提供给外部摘要查询；连接与授权由这里管理，断开归档后台会解除授权。</p>
  {active&&<Connections contest={cid}/>}
  {!active&&<p className="hint">打开工作区并选择赛事后可配置 MCP 与外部接入。</p>}
 </>
 const settingsDiagnostics=<>
  <EnvCheckCard/>
  <section><h2>关于与诊断</h2>
   <Row title="程序">{env} v{APP_VERSION}</Row>
   <Row title="作者">{AUTHOR} · {ORG}</Row>
   <Row title="许可证">{LICENSE}</Row>
   <Row title="工作区编号">{session?.workspace_id??'未选择工作区'}</Row>
   <Row title="归档后台">{health}</Row>
   <Row title="最近读取">{time(data?.as_of_ms??null)}</Row>
   <Row title="录制服务">{rec.label}</Row>
   <p>整库备份核验与恢复在「本机工作区与存储」；更多环境信息见上方检查卡片。</p>
   <div className="actions"><button onClick={()=>dialog('verify-backup')}>核验整库备份</button><button onClick={()=>gotoPage({page:'settings',tab:'workspace'})}>工作区与存储</button><button onClick={()=>gotoPage({page:'tools',tab:'preflight'})}>赛前检查</button></div>
  </section>
 </>
 const settingsPage=<>
  {activeTab==='workspace'&&settingsWorkspace}
  {activeTab==='models'&&settingsModels}
  {activeTab==='agent'&&settingsAgent}
  {activeTab==='contest'&&settingsContest}
  {activeTab==='recording'&&settingsRecording}
  {activeTab==='mcp'&&settingsMcp}
  {activeTab==='diagnostics'&&settingsDiagnostics}
 </>

 const notice=error||message?<div className="notice" role={error?'alert':'status'}>{error||message}<button className="plain" onClick={()=>{notify('');warn('')}} aria-label="关闭提示"><X/></button></div>:null
 const navList=task&&filtered.some(t=>t.task===task.task)?filtered:tasks
 const navIndex=task?navList.findIndex(t=>t.task===task.task):-1
 const prevTask=navIndex>0?navList[navIndex-1]:undefined
 const nextTask=navIndex>=0&&navIndex<navList.length-1?navList[navIndex+1]:undefined
 const reopenInfo=task?lastReopen(task):undefined
 const toolRows=task?parseToolReports(lines?.items??[]):[]
 const swarmRows=toolRows.filter(r=>r.source==='swarm')
 const btflyRows=toolRows.filter(r=>r.source==='btfly')
 const swarmMaterials=task?task.origins['02-蜂群记录']??0:0
 const btflyMaterials=task?task.origins['03-BTFly记录']??0:0
 const swarmLogs=task?connected(task).filter(w=>w.source==='swarm').length:0
 const btflyLogs=task?connected(task).filter(w=>w.source==='btfly').length:0
 const reviewHistory=task?parseReviewHistory(lines?.items??[]):[]
 const reviewReasons=task?localReviewNotes(task):{}
 const receiptHistory=(lines?.items??[]).filter(r=>r.source==='07-回执'||(r.label??'').includes('回执')).map(r=>({rev:r.rev,label:r.label,file:r.file,time:r.time})).sort((a,b)=>b.rev-a.rev)
 if(aboutOpen)return <AboutPage onClose={()=>openAbout(false)}/>
 return <div className={compact?'shell compact':'shell'}>
 <aside><div className="brand"><img className="brand-logo" src={brandLogo} alt="AX"/><b>{env}</b></div><nav aria-label="主导航">{NAV.map((label,i)=>{const Icon=NAV_ICONS[i];return <button key={label} disabled={busy} title={label} aria-current={page===i?'page':undefined} onClick={()=>changePage(i)}><Icon/><span>{label}</span></button>})}</nav>
 <div className="bottom"><button className="plain" title="关于 CTF-Astionax中枢" onClick={()=>openAbout(true)}><Info/><span>关于</span></button><button className="plain" title={session?pathName(session.root):'未选择工作区'} onClick={()=>changePage(PAGE.settings)}><Folder/><span>{session?pathName(session.root).split('\\').at(-1):'未选择工作区'}</span></button><small title="凛枫 (Linfeng) · Astrionax 星冽（AX）">v{APP_VERSION} · © 凛枫</small></div></aside>
 <div className="top"><button className="plain" aria-label="切换侧栏" onClick={()=>collapse(!compact)}><PanelLeft/></button><i/>
 {contest?<select aria-label="当前赛事" value={cid} disabled={busy} onChange={e=>chooseContest(e.target.value)}>{contests.map(c=><option value={c.id} key={c.id}>{c.name}</option>)}</select>:<b>未选择赛事</b>}
 <b className="clock" title={clockTitle}>{clock}</b><div className="health"><NotificationCenter active={!!active} offline={offline} contest={contest} tasks={tasks} watchers={watchers} recording={{label:rec.label,alert:rec.alert,remaining:rec.remaining}} onOpen={openNotice} workspaceId={wsId}/><button className={'plain '+(rec.active?'live':'')} title="打开 OBS 录像页（屏幕墙 → 录像与截图）" onClick={()=>gotoPage({page:'screens',tab:'recordings'})}><em/>录制{rec.label==='录制中'?'中':rec.label}</button><button className="plain" onClick={()=>changePage(PAGE.settings)}><Database/>档案{health}</button><button className="plain wallet-top" title={balanceTopError?('官方接口余额读取失败：'+balanceTopError):'官方接口余额与计费：实时聚合，不再手工登记钱包/预算；低于 5 元标红'} onClick={()=>gotoPage({page:'usage',tab:'wallet'})}><WalletIcon/>官方余额{topBal?<span className={'bal'+(topBal.low?' low':'')}>{topBalText}</span>:<span className="bal loading">{balanceTopError?'—':'…'}</span>}</button></div></div>
 <main>{pageKey!=='agent'&&pageKey!=='collab'&&<header className="pagehead"><div className="pagehead-row"><h1>{NAV[page]}</h1><button disabled={busy} onClick={refresh}><RefreshCw/>{busy?'处理中':offline?'重新连接':'刷新'}</button></div>
 {!opening&&<PageTabs tabs={tabDefs} active={activeTab} onChange={id=>changeTab(id)} label={NAV[page]+' 子栏'}/>}</header>}
 {watchers.filter(w=>w.status.error||w.status.warning).map(w=><p role="alert" key={[w.task,w.source,w.run].join("/")}>{w.task} / {w.run}　{w.status.error||'日志内容或文件身份改变，请核查时间线。'}</p>)}
 {rec.alert&&<p role="alert">录制状态需要核查，请到「屏幕墙 → 录像与截图」OBS 录像页检查。</p>}
 {rec.remaining!=null&&<p role="alert">录制授权即将到期，预计剩余 {rec.remaining} 秒。到时自动停止并封段，继续录制需重新确认。</p>}
 {offline&&!opening&&data&&<p role="alert"><OctagonAlert/> 后台连接中断。当前显示上次读取的档案，请重新连接。</p>}
 {!task&&!form&&!preview&&notice}
 <fieldset disabled={busy||(offline&&page!==PAGE.settings)}>
 {opening?<Startup snapshot={opening==='snapshot'}/>:page===PAGE.settings?settingsPage:session&&!data?<section><h2>档案尚未读入</h2><p>请重新连接。也可在设置中断开后台，检查档案后再打开。</p></section>:!session?overviewStart:page===PAGE.agent?<AgentPage contest={cid||undefined} disabled={disabled} reload={()=>reload().then(()=>{})} notify={notify}/>:!contest?(page===PAGE.tools&&activeTab==='prepare'?toolsPage:<section><h2>未选择赛事</h2><button onClick={()=>dialog('contest')}>新建赛事</button></section>):page===PAGE.overview?overviewPage:page===PAGE.screens?screensPage:page===PAGE.review?reviewPage:page===PAGE.archive?archivePage:page===PAGE.usage?usagePage:page===PAGE.collab?<CollabPage contest={contest} disabled={disabled} notify={notify} run={run} reload={()=>reload().then(()=>{})}/>:toolsPage}
 </fieldset></main>
 {task&&<div className="overlay" onClick={()=>{if(!busy&&!reopen&&!batch&&!reviewAction)closeDetail()}}><article className="drawer" onClick={e=>e.stopPropagation()}>
  <header><small>{task.category} / {task.task}　·　修订 {task.revision}</small><div className="drawer-nav"><button disabled={disabled||!prevTask} onClick={()=>prevTask&&details(prevTask,true)}>上一题</button><button disabled={disabled||!nextTask} onClick={()=>nextTask&&details(nextTask,true)}>下一题</button><button className="plain" aria-label="关闭详情" onClick={closeDetail}><X/></button></div></header>
  <h1>{task.title}</h1>
  {solvedByTask.get(task.task)&&<Row title="已解出 FLAG"><code>{solvedByTask.get(task.task)!.flag}</code><button onClick={async()=>{const ok=await writeClipboard(String(solvedByTask.get(task.task)!.flag||''));notify(ok?'已复制 FLAG':'复制失败，请手动选择复制。')}}>复制</button><small>平台已验证</small></Row>}
  {!form&&notice}
  <fieldset disabled={disabled}>
   <div className="actions drawer-actions"><button aria-pressed={isPinned(task)} onClick={()=>togglePin(task)}>{isPinned(task)?'取消置顶':'置顶'}</button><button onClick={()=>void copyPath(task)}>复制相对路径</button>{conflictFor(task)&&<span className="badge conflict">两方结论不一致</span>}</div>
   {conflictFor(task)&&<p className="hint" role="status">两方结论不一致：蜂群 {claimsFor(task).swarm?claimLabel[claimsFor(task).swarm]:'—'} / BTFly {claimsFor(task).btfly?claimLabel[claimsFor(task).btfly]:'—'}</p>}
   <div className="review-split">
     <SourceColumn kind="swarm" title="蜂群（swarm）来源" reports={swarmRows} materials={swarmMaterials} logs={swarmLogs}/>
     <SourceColumn kind="btfly" title="BTFly 来源" reports={btflyRows} materials={btflyMaterials} logs={btflyLogs}/>
   </div>
   <section className="review-block">
     <h3>队员判断（人工复核）</h3>
     <Row title="人工复核">{task.review_label}{task.review==='done'&&<button onClick={()=>{warn('');notify('');setReopenReason('');setReopen(true)}}>重开复核</button>}</Row>
     <div className="actions review-actions">
       <button onClick={()=>openReviewAction('defer')}>暂缓</button>
       <button onClick={()=>openReviewAction('supplement')}>补充证据</button>
       <button onClick={()=>openReviewAction('revoke')}>撤销复核</button>
     </div>
     {reopenInfo&&<p className="hint">上次重开原因：{reopenInfo.reason}（{time(reopenInfo.at)}）</p>}
     <div className="review-history">
       <h4>复核历史</h4>
       {reviewHistory.length>0
         ?<ol>{reviewHistory.map(h=><li key={h.rev}>
           <b>{h.state}　r{h.rev}</b>
           <span>{reviewReasons[h.rev]||('说明文件：'+h.file)}</span>
           <small>{time(h.time)}{h.withdrawn?' · 已撤销':''}</small>
         </li>)}</ol>
         :<p className="hint">尚无复核记录。</p>}
     </div>
   </section>
   <section className="review-block">
     <h3>平台凭证（回执）</h3>
     <Row title="回执">{task.receipt_label}</Row>
     {receiptHistory.length>0
       ?<ol className="receipt-history">{receiptHistory.map(r=><li key={r.rev}>
         <span>{r.label||'未分类回执'}</span>
         <small>r{r.rev} · {r.file} · {time(r.time)}</small>
       </li>)}</ol>
       :<p className="hint">暂无回执记录。</p>}
   </section>
   <p className="hint">工具自报、队员判断（人工复核）与平台凭证（回执）分开记录，互不替代。</p>
   {task.receipt_conflict&&<p role="alert">同一阶段存在多种结果，请展开核对记录并检查凭证。</p>}
   {task.evidence_revision!=null&&<Evidence key={task.contest+'/'+task.task+'/'+task.evidence_revision} task={task}/>}
   <div id="task-submit" tabIndex={-1}><Handoff key={task.contest+'/'+task.task} task={task} contest={task.contest} config={contest?.handoff_config} revision={contest?.event_revision??0} run={run} reload={()=>reload().then(()=>{})} notify={notify} tasks={tasks}/></div>
   <Row title="WP">{task.wp}</Row>
   <p className="path">{task.path}</p>
   {task.unregistered.length>0&&<p>尚未登记　{task.unregistered.join('、')}</p>}
   <div className="actions"><button className="primary" onClick={()=>dialog('import')}>导入材料</button><button onClick={()=>dialog('review')}>登记复核</button><button onClick={()=>dialog('receipt')}>登记回执</button><button onClick={()=>dialog('usage')}>登记用量</button></div>
   <div className="actions"><button onClick={()=>dialog('tool-report')}>登记工具自报</button><button onClick={()=>dialog('watch')}>关联本地日志</button><button onClick={()=>dialog('link-video')}><Video/>关联录像区间</button></div>
   {watched.map(w=><div className="wallet" key={w.source+'/'+w.run}><b>{sources[w.source]} · {w.filename} · {w.run}</b>
     <p>{w.status.error||('第 '+w.status.generation+' 代　待处理 '+w.status.pending_bytes+' 字节')}　最近检查 {time(w.checked_ms)}</p><p>上次成功读取 {time(w.last_sync_ms)}</p>
     <button onClick={()=>void run(async()=>{await api('unwatch',cid,tid,w.source,w.run);await reload()})}>解除关联</button></div>)}
   <div className="actions"><button onClick={()=>void run(async()=>{await api('status',cid,tid);notify('单题已登记原件的摘要校验通过。')})}>校验原件</button><button disabled={!task.revision} onClick={()=>openReview(true)}>选择性导出</button><button onClick={()=>exportData('export',[cid,tid])}>保存私人副本</button>{task.origins['08-录像索引']>0&&<button onClick={()=>void run(async()=>showMedia(await api('preview-media',cid,tid)))}>预览含原片副本</button>}<button onClick={()=>exportData('wp-file',[cid,tid,task.head])}>导出 WP 材料页</button></div>
   <p className="hint">普通副本包含全部已登记材料，外部录像只带索引。WP 材料页包含文件名与可嵌入的 PNG 截图。两者均未脱敏。</p>
   <div className="linehead">
     <h2>材料时间线</h2>
     {pinned?<button onClick={()=>void run(async()=>{await reload();setLineQuery('')})}>{unseen?'查看 '+unseen+' 条新记录':'恢复实时更新'}</button>:
       <button onClick={()=>pin(true)}>暂停列表更新</button>}
   </div>
   {pinned&&<p className="hint">已固定到 r{lines?.revision}，仅暂停列表更新。后台继续归档。</p>}
   <p className="hint">{Object.entries(task.origins).map(([key,n])=>originName(key)+' '+n).join('　')}</p>
   {lines?.items.length?<input className="linefilter" aria-label="搜索已加载记录" placeholder="在已加载记录中查找文件、来源、运行编号或修订号" value={lineQuery} onChange={e=>{setLineQuery(e.target.value);if(e.target.value)pin(true)}}/>:null}
   {lineQuery&&<p className="hint">当前匹配 {visibleLines.length} / {lines?.items.length} 条，已勾选项跨筛选保留。</p>}
   <button disabled={!checked.length} onClick={()=>void run(async()=>showLogPlan(await api('preview-logs',cid,tid,checked.join(','))))}>预览所选日志（{checked.length}）</button>
   {checked.length>0&&<button className="plain" onClick={()=>check([])}>清空已选日志</button>}
   {visibleLines.map(r=><div key={r.rev} className="eventrow">{/^(02|03|04)-/.test(r.source)&&!r.withdrawn&&!r.withdrawal?<input type="checkbox" title={'选择日志 r'+r.rev} aria-label={'选择日志 r'+r.rev} checked={checked.includes(r.rev)} onChange={e=>{pin(true);check(e.target.checked?[...checked,r.rev].sort((a,b)=>a-b):checked.filter(n=>n!==r.rev))}}/>:<span/>}<details onToggle={e=>{if(e.currentTarget.open)pin(true)}}><summary>{r.video?'录像定位 · '+r.video.range+' · '+r.video.parts.length+' 段':(r.label||r.source)+'　'+r.file}<small>r{r.rev}　{time(r.time)}　{pretty(r.bytes)}</small></summary>{r.video&&<div className="videoref"><p>{r.video.session}</p>{r.video.parts.map(([name,range])=><div key={name}><span>{name}</span><b>{range}</b></div>)}<small>片内时间 · 原片单独保管</small></div>}{r.filed&&!r.withdrawn&&<button onClick={()=>{warn('');setWithdraw(r)}}>撤销归档 r{r.rev}</button>}{r.excerpt&&<div><p>来源 {r.excerpt.source.task} · r{r.excerpt.source.revision} · 原件字节 [{r.excerpt.start}, {r.excerpt.end}) · 隐藏 {r.excerpt.hidden} 行</p>
     <small>原件 SHA-256　{r.excerpt.source.sha256}</small>
     {!r.withdrawn&&<button onClick={()=>{warn('');setWithdraw(r)}}>撤销摘录 r{r.rev}</button>}</div>}<p className="path">{r.path}</p><small>SHA-256　{r.sha256}</small>{r.video&&<button onClick={()=>void run(async()=>{
    const checked=await api<{segments:number}|null>('check-video',cid,tid,String(r.rev))
    if(checked)notify('已核对 '+checked.segments+' 段封存原片。画面与录制缺口仍需人工确认。')
   })}>核对录像原片 r{r.rev}</button>}{/^(02|03|04)-/.test(r.source)&&<button onClick={()=>readLog(r)}>查看日志 r{r.rev}</button>}</details></div>)}
   {!lines?.items.length&&<p>尚无已登记材料。</p>}
   {(lines?.items.at(-1)?.rev??0)>1&&<button onClick={()=>void run(async()=>{if(!lines)return;const last=lines.items.at(-1);if(!last)return;pin(true);const more=await api<Timeline>('timeline',cid,tid,String(last.rev));if(more.first_hash!==last.previous||more.items[0]?.rev!==last.rev-1)throw Error('记录无法衔接，请校验原件。');setLines({...lines,items:[...lines.items,...more.items]})})}>加载更早记录</button>}
  </fieldset>
 </article></div>}
 {form&&<RecordForm form={form} submit={submit} subject={task?.title??contest?.name} busy={busy} error={error} close={()=>{if(!busy){setForm(undefined);warn('')}}}/>}
 {reviewOpen&&task&&<ReviewExport key={task.contest+'/'+task.task} task={task} close={()=>openReview(false)} saved={message=>{openReview(false);notify(message)}}/>}
 {reading&&task&&<LogReader tasks={tasks} saved={msg=>{readLog(undefined);void run(async()=>{notify(msg);await reload()})}} contest={cid} task={tid} record={reading} close={()=>readLog(undefined)}/>}
 {showSearch&&contest&&<LogSearch contest={cid} tasks={tasks} saved={msg=>{setSearch(false);void run(async()=>{notify(msg);await reload()})}} close={()=>setSearch(false)}/>}
 {batch&&contest&&<BatchTasks contest={cid} close={()=>{if(!busy)startBatch(false)}} reload={()=>reload().then(()=>{})} notify={notify}/>}
 {reopen&&task&&<Modal title="重开人工复核" close={()=>{if(!busy)setReopen(false)}}>
   <p>{task.task} · {task.title}</p>
   <p>当前复核状态「{task.review_label}」。重开后将改回「复核中」并追加一条人工复核记录；工具自报与平台凭证不变。</p>
   <label>重开原因<textarea aria-label="重开原因" rows={3} maxLength={500} value={reopenReason} onChange={e=>setReopenReason(e.target.value)} placeholder="例如：工具自报与回执不一致，需要重新复核"/></label>
   {error&&<p role="alert">{error}</p>}
   <footer><button disabled={busy} onClick={()=>setReopen(false)}>取消</button><button className="primary" disabled={busy||!reopenReason.trim()} onClick={reopenReview}>确认重开</button></footer>
 </Modal>}
 {reviewAction==='defer'&&task&&<Modal title="暂缓人工复核" close={()=>{if(!busy){setReviewAction(null);setActionReason('');warn('')}}}>
   <p>{task.task} · {task.title}</p>
   <p>当前复核状态「{task.review_label}」。暂缓后会追加一条人工复核记录，状态改为「暂缓」；工具自报与平台凭证不变。</p>
   <label>暂缓原因<textarea aria-label="暂缓原因" rows={3} maxLength={500} value={actionReason} onChange={e=>setActionReason(e.target.value)} placeholder="例如：等待平台回执或补充材料"/></label>
   {error&&<p role="alert">{error}</p>}
   <footer><button disabled={busy} onClick={()=>{setReviewAction(null);setActionReason('')}}>取消</button><button className="primary" disabled={busy||!actionReason.trim()} onClick={()=>submitReviewState('deferred','已暂缓复核：'+task.task+' → 暂缓。')}>确认暂缓</button></footer>
 </Modal>}
 {reviewAction==='revoke'&&task&&<Modal title="撤销人工复核" close={()=>{if(!busy){setReviewAction(null);setActionReason('');warn('')}}}>
   <p>{task.task} · {task.title}</p>
   <p>当前复核状态「{task.review_label}」。撤销后复核状态改回「待复核」，历史记录保留在记录链中；工具自报与平台凭证不变。</p>
   <label>撤销原因<textarea aria-label="撤销原因" rows={3} maxLength={500} value={actionReason} onChange={e=>setActionReason(e.target.value)} placeholder="例如：复核结论依据不足，需重新判断"/></label>
   {error&&<p role="alert">{error}</p>}
   <footer><button disabled={busy} onClick={()=>{setReviewAction(null);setActionReason('')}}>取消</button><button className="primary" disabled={busy||!actionReason.trim()} onClick={()=>submitReviewState('pending','已撤销复核结论：'+task.task+' → 待复核。')}>确认撤销复核</button></footer>
 </Modal>}
 {reviewAction==='supplement'&&task&&<Modal title="补充证据材料" close={()=>{if(!busy){setReviewAction(null);setSuppPath('');setSuppCategory('note');warn('')}}}>
   <p>{task.task} · {task.title}</p>
   <p>输入本机已保存文件路径，作为补充证据材料导入本题档案。导入只追加材料记录，不改变工具自报、人工复核状态与平台凭证。</p>
   <label>本机文件路径<input aria-label="补充证据路径" value={suppPath} spellCheck={false} onChange={e=>setSuppPath(e.target.value)} placeholder="例如 D:\资料\补充说明.txt"/></label>
   <label>材料类别<select aria-label="补充证据类别" value={suppCategory} onChange={e=>setSuppCategory(e.target.value)}>
     <option value="note">人工记录（note）</option>
     <option value="attachment">题面与附件（attachment）</option>
     <option value="screenshot">截图（screenshot）</option>
     <option value="artifact">过程文件（artifact）</option>
   </select></label>
   {error&&<p role="alert">{error}</p>}
   <footer><button disabled={busy} onClick={()=>{setReviewAction(null);setSuppPath('');setSuppCategory('note')}}>取消</button><button className="primary" disabled={busy||!suppPath.trim()} onClick={importSupplement}>导入补充证据</button></footer>
 </Modal>}
 {withdraw&&task&&<Modal title={withdraw.filed?'撤销收件箱归档':'撤销跨题摘录'} close={()=>{if(!busy)setWithdraw(undefined)}}>
   <p>{task.task} · {task.title}　r{withdraw.rev}</p>
   <p>{withdraw.label}</p>
   <p>撤销会追加一条记录。材料将标为已撤销，私人档案及其完整副本仍会保留历史。</p>
   {error&&<p role="alert">{error}</p>}
   <button disabled={busy} onClick={()=>void run(async()=>{
      await api(withdraw.filed?'unfile':'withdraw-excerpt',cid,tid,String(withdraw.rev),crypto.randomUUID(),String(task.revision))
      setWithdraw(undefined);check([]);await reload();notify((withdraw.filed?'已撤销归档 r':'已撤销摘录 r')+withdraw.rev+'，原件与历史已保留。')
   })}>确认撤销</button>
 </Modal>}
 {media&&<Modal title="含原片的单题私人副本" close={()=>{if(!busy){showMedia(undefined);warn('')}}}>
   <p>{task?.title} · r{media.revision}　{media.references} 个区间涉及 {media.files.length} 段完整原片，共 {pretty(media.bytes)}。</p>
   <p role="alert">会复制完整片段和单题材料，可能包含其他题目、个人信息或凭据。请先核对内容，仅供本人保管。</p>
   {media.unlinked>0&&<p>另有 {media.unlinked} 项手工录像索引，仅保存索引文件。</p>}
   {media.files.map(f=><p className="path" key={f.file}>{f.file}　{pretty(f.size)}</p>)}
   <p>先选择包含 CCB-recording 目录的录像保存位置，再选择副本的保存位置。预览有效至 {time(media.expires_ms)}。</p>
   {notice}<footer><button disabled={busy} onClick={()=>showMedia(undefined)}>取消</button><button className="primary" disabled={busy||now>=media.expires_ms} onClick={()=>exportData('export-media',[cid,tid,media.preview])}>{busy?'正在复制与核验…':'确认复制完整片段'}</button></footer>
 </Modal>}
 {logPlan&&<Modal title="复核所选日志" close={()=>{if(!busy)showLogPlan(undefined)}}><p>{logPlan.scope}</p><p>已选 {logPlan.count} 项，隐藏 {logPlan.lines_hidden} 行。输出为 UTF-8 文本与独立清单。</p>{notice}<footer><button disabled={busy} onClick={()=>exportData('export-logs',[cid,tid,checked.join(','),logPlan.preview])}>保存到本机</button></footer></Modal>}
 {preview&&<Modal title="全场私人副本" close={()=>{if(!busy){plan(undefined);warn('')}}}>
  <p>{preview.snapshot.sensitivity}</p><p>{preview.snapshot.exclusions}</p>
  {Object.entries(preview.snapshot.tasks).map(([id,t])=><Row title={id} key={id}>r{t.revision} · {pretty(t.material_bytes)} · {t.missing.length} 类未登记</Row>)}
  <p>预览有效至 {time(preview.expires_ms)}</p>{notice}<footer><button disabled={busy} className="primary" onClick={()=>exportData('export-contest',[cid,preview.preview])}>选择目录并保存</button></footer></Modal>}
 </div>
}
function Root(){
 // 每次启动/刷新都必须先确认免责声明；不存在跳过入口或自动化绕过。
 const [accepted,setAccepted]=useState(false)
 if(!accepted)return <StartupDisclaimer onAccept={()=>setAccepted(true)}/>
 return <AppShell/>
}
createRoot(document.getElementById('root')!).render('__CCB_RECORDER__' in window?<Recorder/>:<Root/>)
