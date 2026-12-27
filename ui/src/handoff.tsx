import {useEffect,useState} from 'react'
import {FolderOpen} from 'lucide-react'
import {api,time,type Task,type Handoff as Row} from './archive'
import {Modal} from './forms'
import {FolderPicker} from './folder-picker'
import './delivery.css'

type WpLayerInfo={known:boolean;draftOk:boolean;formal:boolean}
// 后端 task.wp 只有四种标签（Summary::wp），据此区分底稿是否与当前清单一致、是否存在队员正式稿；
// 未识别的标签（如旧快照/模拟数据）按未知处理，不猜有/无正式稿。
const wpLayerOf=(wp?:string):WpLayerInfo=>{
 const label=typeof wp==='string'?wp:''
 const known=label==='底稿可用'||label==='底稿待核'||label==='有正式稿文件，待本人确认'||label==='有正式稿，底稿待核'
 return {known,draftOk:known&&(label==='底稿可用'||label==='有正式稿文件，待本人确认'),formal:known&&label.startsWith('有正式稿')}
}
type DeliveryState='ok'|'missing'|'unknown'
type DeliveryRow={key:string;label:string;state:DeliveryState;detail:string}
const originCount=(origins:Record<string,number>|undefined,keys:string[])=>{
 const o=origins??{}
 return keys.reduce((n,k)=>n+(typeof o[k]==='number'?o[k]:0),0)
}
// 赛后队内交付清单：只读自当前题目快照（origins / runs / wp / unregistered），缺失字段显示未知。
function deliveryChecklist(t:Task):DeliveryRow[]{
 const wp=wpLayerOf(t.wp)
 const un=Array.isArray(t.unregistered)?t.unregistered:null
 const att=originCount(t.origins,['01-题面与附件','attachment'])
 const rec=originCount(t.origins,['02-蜂群记录','swarm','03-BTFly记录','btfly','04-人工记录','note'])
 const rcpt=originCount(t.origins,['07-回执','receipt'])
 const vid=originCount(t.origins,['08-录像索引','video'])
 const runs=typeof t.runs==='number'?t.runs:null
 return [
  {key:'attachment',label:'题面/附件',state:att>0?'ok':'missing',detail:att>0?'已登记 '+att+' 项':'尚未登记题面/附件'},
  {key:'records',label:'记录',state:rec>0?'ok':'missing',detail:rec>0?'蜂群/BTFly/人工记录 '+rec+' 项':'尚无解题或人工记录'},
  {key:'logs',label:'日志',state:runs===null?'unknown':runs>0?'ok':'missing',detail:runs===null?'无日志关联数据':runs>0?'已关联 '+runs+' 个日志运行':'尚未关联本地日志'},
  {key:'receipt',label:'回执',state:rcpt>0?'ok':'missing',detail:rcpt>0?'回执记录 '+rcpt+' 项':'尚无回执记录'},
  {key:'wp',label:'WP',state:!wp.known?'unknown':wp.formal?'ok':'missing',detail:!wp.known?'未知（快照未提供 WP 分层标签）':wp.formal?'有队员正式稿'+(wp.draftOk?'，底稿一致':'，底稿待核'):'仅底稿（'+String(t.wp)+'），缺队员正式稿'},
  {key:'video',label:'录像引用',state:vid>0?'ok':'missing',detail:vid>0?'录像索引/引用 '+vid+' 项':'尚未登记录像引用'},
  {key:'unassigned',label:'未归属资料',state:un===null?'unknown':un.length===0?'ok':'missing',detail:un===null?'无未登记类别数据':un.length===0?'无未登记/未归属类别':'未登记类别：'+un.join('、')},
 ]
}

type Config={bridge:string;platform:string;auto?:boolean;auto_start_btfly?:boolean;timeout_minutes?:number;retry_max?:number;retry_backoff_seconds?:number;event_revision:number}
// 第 9 条：交接默认开启。旧配置缺少 auto 字段（auto===undefined）按开启处理，只有显式 false 才算关闭。
const autoOf=(c?:{auto?:boolean}|null)=>c?.auto!==false
type View={handoffs:Row[];prompt?:string;result?:{flag?:string;data?:string;solver?:string;status?:string};config?:Config;has_token:boolean;token_source?:'handoff'|'platform'|'none'}
type HandoffReady={
 ok:boolean;contest:string;configured:boolean;enabled:boolean;ready:boolean;state:'ready'|'blocked';
 missing:string[];last_error:string|null;actions_count:number;
 last_auto:{at_ms:number;actions_count:number;error:string|null}|null;
 config:Config|null;has_token:boolean;token_source:'handoff'|'platform'|'none';
 counts:{total:number;unresolved:number;active:number;returned_unsolved:number;timeout_candidates:number};
 retries:{returned_unsolved:number;retry_max:number;retry_backoff_seconds:number;total_handoffs:number};
 btfly:{reachable:boolean;token_present:boolean;error:string|null};
 platform:{configured:boolean;base_url:string|null;has_token:boolean};
 models?:ReadyModels|null;
}
type Options={auto_start_btfly:boolean;timeout_minutes:number;retry_max:number;retry_backoff_seconds:number}
const states:Record<string,string>={queued:'待投递',dispatched:'已投递，等回传',returned:'已收回传',submitted:'已提交',cancelled:'已取消'}
const outcomes:Record<string,string>={correct:'本次正确','already-solved':'此前已解',incorrect:'本次错误',unknown:'结果未知'}
const statuses:Record<string,string>={solved:'已解出',unsolved:'未解出',error:'执行出错'}
const reasons:Record<string,string>={'swarm-unresolved':'蜂群未解','manual':'人工发起','timeout-unresolved':'超时未解'}
const newOptions:Options={auto_start_btfly:false,timeout_minutes:0,retry_max:2,retry_backoff_seconds:60}
const optionsOf=(c?:Config|null):Options=>({
 auto_start_btfly:c?.auto_start_btfly??false,
 timeout_minutes:c?.timeout_minutes??0,
 retry_max:c?.retry_max??0,
 retry_backoff_seconds:c?.retry_backoff_seconds??0,
})
const errText=(e:unknown)=>{
 if(typeof e==='string')return e
 if(e instanceof Error)return e.message
 try{return String(e)}catch{return '未知错误'}
}
const isArityError=(e:unknown)=>/命令或参数无效|参数错误|不支持此操作|无效的命令|unknown operation|invalid (arg|input)|arity/i.test(errText(e))
// BTFLy 一次最多并行 5 个题（已投递 dispatched 的交接占槽位）；若后端就绪信息附带容量字段则优先采用。
export const BTFLY_SLOT_CAP=5
const slotCapOf=(ready?:HandoffReady|null)=>{
 const raw=ready as unknown as Record<string,unknown>|null|undefined
 if(!raw||typeof raw!=='object')return BTFLY_SLOT_CAP
 const pick=(v:unknown)=>typeof v==='number'&&Number.isFinite(v)&&v>0?Math.floor(v):0
 const btfly=(raw.btfly&&typeof raw.btfly==='object'?raw.btfly:{}) as Record<string,unknown>
 const limits=(raw.limits&&typeof raw.limits==='object'?raw.limits:{}) as Record<string,unknown>
 const cap=pick(btfly.capacity)||pick(btfly.max_active)||pick(btfly.slots)||pick(raw.capacity)||pick(limits.btfly)
 return cap>0?cap:BTFLY_SLOT_CAP
}
const handoffResult=(h:Row)=>{
 const parts:string[]=[]
 if(h.status)parts.push(statuses[h.status]??'已回传')
 if(h.outcome)parts.push(outcomes[h.outcome]??String(h.outcome))
 parts.push(h.flag?'已有 flag（已脱敏）':'暂无 flag')
 return parts.join(' · ')
}
const handoffNote=(h:Row)=>{
 if(h.status==='error')return '最近失败：执行出错'
 if(h.status==='unsolved')return '最近失败：未解出'
 if(h.outcome==='incorrect')return '最近失败：本次错误'
 if(h.outcome==='unknown')return '结果未知，需人工核对'
 if(h.state==='queued')return '待投递到交接目录'
 if(h.state==='dispatched')return '已投递，等待 BTFLy 回传'
 if(h.state==='returned')return h.status==='solved'?'已收回传，可提交平台':'已收回传，未解'
 if(h.state==='submitted')return h.outcome==='correct'?'已提交，平台回执正确':'已提交平台'
 if(h.state==='cancelled')return '交接已取消'
 return '—'
}

// ---------- 第 15 条：模型配置就绪/同步状态（只用后端真实字段，不伪造“已连接”） ----------
type ModelsEnv={path?:string;exists?:boolean;has_model_config?:boolean;placeholder?:boolean}
type ModelsApp={status?:{state?:string;label?:string;detail?:string}}
type ModelsSnapshot={schema?:string;interfaces?:unknown[];apps?:{swarm?:ModelsApp;btfly?:ModelsApp;console?:ModelsApp};files?:{swarm_env?:ModelsEnv;btfly_env?:ModelsEnv};[key:string]:unknown}
type ReadyModels={configured?:boolean;synced?:boolean;has_model_config?:boolean;label?:string;detail?:string}
type ModelRow={key:string;label:string;state:'ok'|'missing'|'unknown';text:string;detail?:string}
type ModelConfigView={synced:boolean|null;tone:'ok'|'warn'|'muted'|'bad';summary:string;rows:ModelRow[]}
const clipText=(s:string,n:number)=>s.length>n?s.slice(0,n-1)+'…':s
const ENV_STATE_TEXT=(env?:ModelsEnv|null):{state:'ok'|'missing'|'unknown';text:string}=>{
 if(!env||typeof env!=='object')return {state:'unknown',text:'未知'}
 if(env.has_model_config===true)return {state:'ok',text:'已写入模型配置'}
 if(env.exists===false)return {state:'missing',text:'环境文件不存在'}
 if(env.placeholder===true)return {state:'missing',text:'仅占位，未写入模型配置'}
 return {state:'missing',text:'未写入模型配置'}
}
const APP_STATE_TEXT:Record<string,string>={unconfigured:'未配置',saved:'已保存',verified:'已验证',changed:'已变更待应用',failed:'校验失败',unsupported:'不支持'}
const appStateLabel=(a?:ModelsApp)=>{
 const st=a?.status
 if(!st)return '未知'
 return (typeof st.label==='string'&&st.label)||APP_STATE_TEXT[String(st.state||'')]||String(st.state||'未知')
}
function modelConfigView(info:ModelsSnapshot|null|undefined,err:string,readyModels?:ReadyModels|null):ModelConfigView{
 const rows:ModelRow[]=[]
 const files=info&&typeof info==='object'&&info.files&&typeof info.files==='object'?info.files:null
 if(files){
  const s=ENV_STATE_TEXT(files.swarm_env),b=ENV_STATE_TEXT(files.btfly_env)
  rows.push({key:'btfly',label:'BTFLy 模型配置',state:b.state,text:b.text,detail:`模型中心：${appStateLabel(info?.apps?.btfly)}`})
  rows.push({key:'swarm',label:'蜂群模型配置',state:s.state,text:s.text,detail:`模型中心：${appStateLabel(info?.apps?.swarm)}`})
 }
 const rm=readyModels&&typeof readyModels==='object'?readyModels:null
 const rmFlag=rm?(typeof rm.synced==='boolean'?rm.synced:(typeof rm.has_model_config==='boolean'?rm.has_model_config:null)):null
 if(rmFlag!==null){
  const label=typeof rm?.label==='string'&&rm.label?rm.label:(rmFlag?'已同步':'未同步')
  const detail=typeof rm?.detail==='string'&&rm.detail?rm.detail:undefined
  return {synced:rmFlag,tone:rmFlag?'ok':'warn',summary:detail||(rmFlag?'后台就绪信息：模型配置已同步。':'后台就绪信息：模型配置未同步，请到模型中心检查后重新保存/应用。'),rows:[{key:'ready',label:'模型配置（交接就绪）',state:rmFlag?'ok':'missing',text:label},...rows]}
 }
 if(info&&typeof info==='object'&&files){
  const bOk=rows[0]?.state==='ok',sOk=rows[1]?.state==='ok'
  const anyMissing=rows[0]?.state==='missing'||rows[1]?.state==='missing'
  const stB=String(info.apps?.btfly?.status?.state||''),stS=String(info.apps?.swarm?.status?.state||'')
  const centerHas=['saved','verified','changed'].includes(stB)||['saved','verified','changed'].includes(stS)
  if(bOk&&sOk)return {synced:true,tone:'ok',summary:'模型配置已同步到蜂群与 BTFLy（模型中心已写入本机环境文件）。',rows}
  if(anyMissing)return {synced:false,tone:'warn',summary:centerHas?'模型配置未同步：模型中心已有配置，但蜂群/BTFLy 环境文件未写入模型配置；请到模型中心保存/应用后点「刷新状态」。':'模型配置尚未写入：请到模型中心配置本机模型并保存/应用；未同步前不会显示为已连接。',rows}
  return {synced:null,tone:'muted',summary:'模型配置状态未知（后台未返回环境文件信息），请到模型中心核对。',rows}
 }
 if(err)return {synced:null,tone:'muted',summary:`模型配置状态暂不可读：${clipText(err,120)}（可到模型中心查看真实状态）。`,rows}
 return {synced:null,tone:'muted',summary:'正在读取模型配置状态…',rows}
}
function useModelsInfo(){
 const [info,setInfo]=useState<ModelsSnapshot|null>(null)
 const [err,setErr]=useState('')
 useEffect(()=>{
  let dead=false
  api<ModelsSnapshot>('models-info').then(v=>{if(dead)return;setInfo(v&&typeof v==='object'?v:null);setErr('')}).catch(e=>{if(dead)return;setInfo(null);setErr(errText(e))})
  return ()=>{dead=true}
 },[])
 return {info,err}
}
function gotoModels(){
 try{window.dispatchEvent(new CustomEvent('ccb-goto',{detail:{page:'settings',tab:'models'}}))}catch{}
}

export function HandoffQueue({contest,tasks,reload,onOpenTask,onPlatform,onSettings}:{
 contest:{id:string;name:string}|null|undefined
 tasks:Task[]
 reload:()=>Promise<void>
 onOpenTask:(t:Task)=>void
 onPlatform:()=>void
 onSettings:()=>void
}){
 const contestId=contest?.id??''
 const [ready,setReady]=useState<HandoffReady|null>(null)
 const [readyError,setReadyError]=useState('')
 const [busy,setBusy]=useState(false)
 const {info:modelsInfo,err:modelsErr}=useModelsInfo()
 const sig=tasks.map(t=>[t.task,t.handoff?.id??'',t.handoff?.state??'',t.handoff?.status??'',t.handoff?.outcome??'',t.handoff?.flag?'1':'0'].join(':')).join('|')
 const readReady=async()=>{
   if(!contestId){setReady(null);setReadyError('');return}
   try{
     const r=await api<HandoffReady>('handoff-ready',JSON.stringify({contest:contestId}))
     setReady(r||null);setReadyError('')
   }catch(e){
     setReady(null);setReadyError(errText(e))
   }
 }
 useEffect(()=>{
   let dead=false
   if(!contestId){setReady(null);setReadyError('');return}
   api<HandoffReady>('handoff-ready',JSON.stringify({contest:contestId})).then(r=>{
     if(dead)return
     setReady(r||null);setReadyError('')
   }).catch(e=>{
     if(dead)return
     setReady(null);setReadyError(errText(e))
   })
   return ()=>{dead=true}
 },[contestId,sig])
 const refresh=async()=>{
   if(busy)return
   setBusy(true)
   try{await reload();await readReady()}catch(e){setReadyError(errText(e))}finally{setBusy(false)}
 }
 const ordered=tasks.flatMap(t=>t.handoff?[{t,h:t.handoff}]:[]).sort((a,b)=>(b.h.updated_ms??0)-(a.h.updated_ms??0)||a.t.task.localeCompare(b.t.task))
 const countState=(s:string)=>ordered.filter(r=>r.h.state===s).length
 const dispatched=countState('dispatched')
 const queued=countState('queued')
 const returned=countState('returned')
 const submitted=countState('submitted')
 const cancelled=countState('cancelled')
 const slots=slotCapOf(ready)
 const readyKnown=!!ready&&typeof ready.state==='string'&&typeof ready.ready==='boolean'
 const readyOk=readyKnown&&ready?.ready===true&&ready?.state==='ready'
 const btflyReach=ready?.btfly?.reachable
 const missing=Array.isArray(ready?.missing)?ready.missing:[]
 const readyEnabled=ready?(typeof ready.enabled==='boolean'?ready.enabled:autoOf(ready.config)):false
 const mView=modelConfigView(modelsInfo,modelsErr,ready?.models??null)
 return <section className="handoff-queue" data-testid="handoff-queue">
  <div className="handoff-queue-head">
   <div>
    <h3>交接队列总览</h3>
    <p className="hint">{contest?`当前赛事：${contest.name} · 已建档 ${tasks.length} 题`:'请先选择赛事'}。队列来自当前赛事任务快照，操作或刷新后自动更新；状态与题目详情 Handoff 区块保持一致。</p>
   </div>
   <div className="actions">
    <button type="button" disabled={busy} onClick={()=>void refresh()}>{busy?'刷新中…':'刷新队列'}</button>
    <button type="button" onClick={onPlatform}>打开平台与派发</button>
    <button type="button" onClick={onSettings}>比赛与平台设置</button>
   </div>
  </div>
  <div className="handoff-queue-stats" role="status" aria-label="交接队列统计">
   <div className="handoff-stat handoff-stat-slot" data-testid="btfly-slots" data-used={dispatched} data-capacity={slots} data-over={dispatched>slots?'true':'false'}>
    <span>BTFLy 占用（已投递等回传）</span><b>{dispatched} / {slots}</b>
    {dispatched>slots&&<small>超出 BTFLy 并行槽位（最多 {slots} 题并行），新交接需等待空位。</small>}
   </div>
   <div className="handoff-stat"><span>待投递 / 排队</span><b>{queued}</b></div>
   <div className="handoff-stat"><span>已收回传</span><b>{returned}</b></div>
   <div className="handoff-stat"><span>已提交</span><b>{submitted}</b></div>
   <div className="handoff-stat"><span>已取消</span><b>{cancelled}</b></div>
  </div>
  <div className="handoff-queue-ready" data-testid="handoff-queue-ready">
   {!contestId&&<p className="hint">未选择赛事，无法读取交接就绪状态。</p>}
   {contestId&&!ready&&!readyError&&<p className="hint">正在读取交接就绪状态…</p>}
   {contestId&&readyError&&<p className="hint">交接就绪状态暂不可读：{readyError}。队列仍按当前快照显示。</p>}
   {ready&&readyKnown&&<>
    <span className={'handoff-ready-badge '+(readyOk?'ok':'warn blocked')} data-state={readyOk?'ready':'blocked'}>{readyOk?'就绪':'未就绪'}</span>
    <span className="handoff-queue-ready-line">{ready.configured===true?'已配置':'未配置'} · 自动值守{readyEnabled?'已开启':'未开启'} · BTFLy {btflyReach===true?'已连接':btflyReach===false?'未连接':'状态未知'}{ready.last_error?' · 最近错误：'+ready.last_error:''}</span>
    {missing.length>0&&<span className="handoff-queue-missing">缺项：{missing.join('；')}</span>}
    <span className={'handoff-queue-models '+mView.tone} data-testid="handoff-queue-models" data-synced={mView.synced===true?'true':mView.synced===false?'false':'unknown'} title={mView.summary}>模型配置：{mView.synced===true?'已同步':mView.synced===false?'未同步':'状态未知'} <button type="button" className="plat-linkbtn" onClick={gotoModels}>去模型中心</button></span>
   </>}
   {ready&&!readyKnown&&<p className="hint">交接就绪状态返回不完整（后端版本可能较旧），仅显示队列。</p>}
  </div>
  {ordered.length===0
   ?<div className="handoff-empty" data-testid="handoff-empty">
     <p><b>当前赛事没有交接单。</b></p>
     <p className="hint">在题目详情抽屉的 Handoff 区块可生成交接（蜂群未解 / 人工），并在那里配置交接目录、平台地址与自动值守；BTFLy 一次最多并行 {slots} 个题，已投递（dispatched）的交接占用槽位。</p>
     <div className="actions">
      {tasks[0]&&<button type="button" className="primary" onClick={()=>onOpenTask(tasks[0])}>打开当前题详情（交接区块）</button>}
      <button type="button" onClick={onPlatform}>打开平台与派发</button>
      <button type="button" onClick={onSettings}>比赛与平台设置</button>
     </div>
     {!tasks.length&&<p className="hint">尚未登记题目：请先在「总览 → 运行总控」登记题目。</p>}
    </div>
   :<div className="handoff-queue-tablewrap">
     <table className="handoff-queue-table">
      <thead><tr><th>题目</th><th>交接单号</th><th>状态</th><th>原因</th><th>结果 / flag 概要</th><th>更新时间</th><th>最近失败 / 近况</th><th>操作</th></tr></thead>
      <tbody>
       {ordered.map(({t,h})=><tr key={t.task+'/'+h.id} data-task={t.task} data-handoff-id={h.id} data-state={h.state}>
        <td><b>{t.title}</b><small>{t.task}{t.category?' · '+t.category:''}</small></td>
        <td><code>{h.id}</code></td>
        <td><span className={'handoff-state-badge '+h.state} data-state={h.state}>{states[h.state]??h.state}</span></td>
        <td>{reasons[h.reason]??h.reason??'—'}</td>
        <td>{handoffResult(h)}</td>
        <td>{time(h.updated_ms)}</td>
        <td>{handoffNote(h)}</td>
        <td><button type="button" onClick={()=>onOpenTask(t)}>查看题目/交接详情</button></td>
       </tr>)}
      </tbody>
     </table>
     {tasks[0]&&<div className="actions"><button type="button" onClick={()=>onOpenTask(tasks[0])}>打开当前题详情（交接区块）</button></div>}
    </div>}
 </section>
}

export function Handoff({task,contest,config,revision,run,reload,notify,tasks}:{task:Task;contest:string;config?:Config;revision:number;run:(fn:()=>Promise<void>)=>void;reload:()=>Promise<void>;notify:(text:string)=>void;tasks?:Task[]}){
 const [view,setView]=useState<View>()
 const [ready,setReady]=useState<HandoffReady>()
 const [readyError,setReadyError]=useState('')
 const [legacy,setLegacy]=useState(false)
 const [setup,setSetup]=useState(false)
 const [tokenOpen,setToken]=useState(false)
 const [bridge,setBridge]=useState(config?.bridge??'')
 const [platform,setPlatform]=useState(config?.platform??'')
 const [auto,setAuto]=useState(autoOf(config))
 const [formAutoStart,setFormAutoStart]=useState(false)
 const [formTimeout,setFormTimeout]=useState('0')
 const [formRetryMax,setFormRetryMax]=useState('2')
 const [formBackoff,setFormBackoff]=useState('60')
 const [formError,setFormError]=useState('')
 const [token,setTokenText]=useState('')
 const [picking,setPicking]=useState(false)
 const [options,setOptions]=useState<Options>(()=>optionsOf(config))
 const [cardError,setCardError]=useState('')
 const [btflyBusy,setBtflyBusy]=useState(false)
 const [reuseBusy,setReuseBusy]=useState(false)
 const [autoBusy,setAutoBusy]=useState(false)
 const [reuseHint,setReuseHint]=useState(false)
 const {info:modelsInfo,err:modelsErr}=useModelsInfo()

 const cfg=ready?.config??view?.config??config??null
 const readyOk=!!ready&&ready.ready===true&&ready.state==='ready'
 const missing=Array.isArray(ready?.missing)?ready.missing:[]
 const autoOn=cfg?autoOf(cfg):true
 const mView=modelConfigView(modelsInfo,modelsErr,ready?.models??null)
 const platformBase=(ready?.platform?.base_url??'').trim()
 const tokenSource=ready?.token_source??view?.token_source
 const handoffTokenLabel=(view?.has_token&&view?.token_source==='handoff')?'更换本交接专用令牌':'设置本交接专用令牌（可选）'
 const crossOrigin=(()=>{
   if(!platformBase)return false
   try{return new URL(platformBase).origin!==window.location.origin}catch{return false}
 })()
 const readyExpected=cfg?.event_revision??config?.event_revision??revision
 const slots=slotCapOf(ready)
 const dispatched=tasks?tasks.filter(t=>t.handoff?.state==='dispatched').length:null

 useEffect(()=>{
   let dead=false
   api<View>('handoff-view',contest,task.task).then(v=>{if(!dead)setView(v)}).catch(()=>{if(!dead)setView(undefined)})
   return()=>{dead=true}
 },[contest,task.task,task.revision])
 useEffect(()=>{
   let dead=false
   api<HandoffReady>('handoff-ready',JSON.stringify({contest})).then(r=>{
     if(dead)return
     setReady(r);setReadyError('');setLegacy(false)
   }).catch(e=>{
     if(dead)return
     const msg=errText(e)
     setReadyError(msg)
     if(isArityError(e)||/未知操作|unsupported|not supported|未知的/i.test(msg))setLegacy(true)
   })
   return()=>{dead=true}
 },[contest,task.task,task.revision,revision])

 useEffect(()=>{
   if(!cfg)return
   setOptions(optionsOf(cfg))
 },[cfg?.event_revision,cfg?.bridge,cfg?.platform,cfg?.auto,cfg?.auto_start_btfly,cfg?.timeout_minutes,cfg?.retry_max,cfg?.retry_backoff_seconds])

 const last=view?.handoffs.at(-1)
 const refreshView=async()=>{try{setView(await api<View>('handoff-view',contest,task.task))}catch{}}
 const loadReady=async()=>{
   try{
     const r=await api<HandoffReady>('handoff-ready',JSON.stringify({contest}))
     setReady(r);setReadyError('');setLegacy(false)
     return r
   }catch(e){
     const msg=errText(e)
     setReadyError(msg)
     if(isArityError(e)||/未知操作|unsupported|not supported|未知的/i.test(msg))setLegacy(true)
     return undefined
   }
 }
 const refreshAll=async()=>{await Promise.all([refreshView(),loadReady()])}
 const saveConfig=async(br:string,pl:string,au:boolean,opt:Options,expected:number)=>{
   const key=crypto.randomUUID()
   const exp=String(expected)
   const args=[contest,br.trim(),pl.trim(),au?'true':'false',key,exp]
   if(legacy){await api('handoff-config',...args);return}
   try{
     await api('handoff-config',...args,JSON.stringify(opt))
   }catch(e){
     if(!isArityError(e))throw e
     setLegacy(true)
     await api('handoff-config',...args)
   }
 }
 const act=(op:string,args:string[],msg:string)=>void run(async()=>{await api(op,contest,task.task,...args);await reload();await refreshAll();notify(msg)})
 const openSetup=()=>{
   const o=cfg?optionsOf(cfg):newOptions
   setBridge(cfg?.bridge??config?.bridge??'')
   setPlatform(cfg?.platform??config?.platform??'')
   setAuto(autoOf(cfg??config))
   setFormAutoStart(o.auto_start_btfly)
   setFormTimeout(String(o.timeout_minutes))
   setFormRetryMax(String(o.retry_max))
   setFormBackoff(String(o.retry_backoff_seconds))
   setFormError('')
   setReuseHint(false)
   setSetup(true)
 }
 const reusePlatform=async()=>{
   if(!platformBase||reuseBusy)return
   if(!cfg){
     const o=newOptions
     setBridge('')
     setPlatform(platformBase)
     setAuto(true)
     setFormAutoStart(o.auto_start_btfly)
     setFormTimeout(String(o.timeout_minutes))
     setFormRetryMax(String(o.retry_max))
     setFormBackoff(String(o.retry_backoff_seconds))
     setFormError('')
     setReuseHint(true)
     setSetup(true)
     return
   }
   setReuseBusy(true);setCardError('')
   try{
     await saveConfig(cfg.bridge,platformBase,autoOf(cfg),options,cfg.event_revision)
     setPlatform(platformBase)
     await reload()
     await refreshAll()
     notify('已复用平台配置：平台地址与令牌生效。')
   }catch(e){setCardError(errText(e))}
   finally{setReuseBusy(false)}
 }
 const startBtfly=async()=>{
   if(btflyBusy)return
   setBtflyBusy(true);setCardError('')
   try{
     const r=await api<{ok?:boolean;started?:boolean;already?:boolean;summary?:string;error?:string}>('handoff-btfly-start','{}')
     if(r&&r.ok===false)throw new Error(r.error||r.summary||'启动 BTFLy 失败')
     notify(r?.summary||(r?.already?'BTFLy 已在运行。':'已请求启动 BTFLy。'))
     await loadReady()
   }catch(e){setCardError(errText(e))}
   finally{setBtflyBusy(false)}
 }
 const toggleAutoStart=async(next:boolean)=>{
   if(!cfg||autoBusy)return
   setAutoBusy(true);setCardError('')
   try{
     const opt={...options,auto_start_btfly:next}
     await saveConfig(cfg.bridge,cfg.platform,autoOf(cfg),opt,cfg.event_revision)
     setOptions(opt)
     await reload()
     await refreshAll()
     notify(next?'已开启自动启动 BTFLy。':'已关闭自动启动 BTFLy。')
   }catch(e){setCardError(errText(e))}
   finally{setAutoBusy(false)}
 }
 const saveSetup=()=>{
   setFormError('')
   const timeout=Number(formTimeout)
   const retryMax=Number(formRetryMax)
   const backoff=Number(formBackoff)
   if(formTimeout.trim()===''||!Number.isInteger(timeout)||timeout<0||timeout>1440){setFormError('超时未解分钟数须为 0–1440 的整数（0 表示关闭）。');return}
   if(formRetryMax.trim()===''||!Number.isInteger(retryMax)||retryMax<0||retryMax>5){setFormError('额外重试次数须为 0–5 的整数。');return}
   if(formBackoff.trim()===''||!Number.isInteger(backoff)||backoff<0||backoff>3600){setFormError('重试间隔须为 0–3600 的整数秒。');return}
   const opt:Options={auto_start_btfly:formAutoStart,timeout_minutes:timeout,retry_max:retryMax,retry_backoff_seconds:backoff}
   void run(async()=>{
     await saveConfig(bridge,platform,auto,opt,readyExpected)
     setOptions(opt)
     setSetup(false)
     await reload()
     await refreshAll()
     notify('已保存交接设置。')
   })
 }
 if(!view)return <section><h2>困难题交接</h2><p className="hint">交接信息尚未读取。</p></section>
 const showTokenHint=(view.token_source==='platform'||ready?.token_source==='platform')&&!reuseHint
 const delivery=deliveryChecklist(task)
 const wpLayers=wpLayerOf(task.wp)
 const deliveryOk=delivery.filter(d=>d.state==='ok').length
 const deliveryUnknown=delivery.filter(d=>d.state==='unknown').length
 return <section className="handoff">
  <h2>困难题交接</h2>
  <div className="handoff-ready" data-testid="handoff-ready" data-state={readyOk?'ready':'blocked'}>
   <div className="handoff-ready-head">
    <h3>自动交接就绪状态</h3>
    <span className={'handoff-ready-badge '+(readyOk?'ok':'warn blocked')} data-state={readyOk?'ready':'blocked'}>{readyOk?'就绪':'未就绪'}</span>
    {ready&&<span className="handoff-ready-meta">{ready.configured?'已配置':'未配置'} · 自动值守{(typeof ready.enabled==='boolean'?ready.enabled:autoOn)?'已开启':'未开启'}</span>}
    {!ready&&<span className="handoff-ready-meta">自动值守默认开启</span>}
   </div>
   {!ready&&!readyError&&<p className="hint">正在读取自动交接就绪状态…（交接设置默认开启自动值守，配置齐全后自动生效）</p>}
   {!ready&&readyError&&<p className="handoff-ready-error" role="alert">无法读取自动交接就绪状态：{readyError}</p>}
   {ready&&<>
    {missing.length>0?<ul className="handoff-ready-missing" aria-label="自动交接缺项">{missing.map((item,i)=><li key={i}>{item}</li>)}</ul>:<p className="hint">当前没有缺项。</p>}
    {ready.last_error&&<p className="handoff-ready-error" role="alert">最近错误：{ready.last_error}</p>}
    {ready.last_auto?.error&&ready.last_auto.error!==ready.last_error&&<p className="handoff-ready-error">最近巡检错误：{ready.last_auto.error}</p>}
    <p className="handoff-ready-line">最近巡检：{ready.last_auto?time(ready.last_auto.at_ms):'暂无记录'}{ready.last_auto?` · 本轮动作 ${ready.last_auto.actions_count}`:''} · 累计动作 {ready.actions_count}</p>
    <p className="handoff-ready-line">重试统计：未解回传 {ready.retries.returned_unsolved} / 重试上限 {ready.retries.retry_max} / 重试间隔 {ready.retries.retry_backoff_seconds} 秒{ready.retries.total_handoffs!=null?` · 累计交接 ${ready.retries.total_handoffs}`:''}</p>
    <p className="handoff-ready-line">交接单：总数 {ready.counts.total} · 未解 {ready.counts.unresolved} · 进行中 {ready.counts.active} · 未解回传 {ready.counts.returned_unsolved} · 超时候选 {ready.counts.timeout_candidates}</p>
   </>}
   <div className={'handoff-ready-models '+mView.tone} data-testid="handoff-ready-models" data-synced={mView.synced===true?'true':mView.synced===false?'false':'unknown'}>
    <div className="handoff-ready-models-head">
     <b>模型配置同步</b>
     <span className={'handoff-ready-models-badge '+mView.tone}>{mView.synced===true?'已同步':mView.synced===false?'未同步':'状态未知'}</span>
     <button type="button" className="plain handoff-goto-models" onClick={gotoModels}>去模型中心</button>
    </div>
    {mView.rows.length>0&&<ul className="handoff-ready-models-list" aria-label="模型配置环境状态">{mView.rows.map(r=>
     <li key={r.key} className={r.state}>
      <span className="handoff-models-label">{r.label}</span>
      <span className="handoff-models-text">{r.text}</span>
      {r.detail&&<small>{r.detail}</small>}
     </li>)}</ul>}
    <p className="handoff-ready-line">{mView.summary}</p>
   </div>
   {cardError&&<p className="handoff-ready-error" role="alert">{cardError}</p>}
   <div className="actions">
    <button type="button" onClick={()=>void refreshAll()}>刷新状态</button>
    {ready&&ready.btfly.reachable===false&&<button type="button" disabled={btflyBusy} onClick={()=>void startBtfly()}>{btflyBusy?'启动中…':'启动 BTFLy'}</button>}
    {platformBase&&<button type="button" disabled={reuseBusy} onClick={()=>void reusePlatform()}>{reuseBusy?'复用中…':'复用平台配置'}</button>}
    <button type="button" className="plain" onClick={()=>setToken(true)}>{handoffTokenLabel}</button>
   </div>
   {(!platformBase||crossOrigin)&&<p className="hint">{!platformBase?'尚未配置平台地址，暂无法复用平台配置；请先在平台设置或交接设置保存平台地址。':'平台地址与当前界面不同源：令牌由本机后台按平台配置加密保存与使用，界面无需重复录入。'}</p>}
   {showTokenHint&&<p className="hint">当前可复用平台配置令牌；未单独设置交接专用令牌时自动使用平台令牌，无需重复录入。</p>}
   <label className="handoff-ready-check"><span><input type="checkbox" checked={options.auto_start_btfly} disabled={!cfg||autoBusy} onChange={e=>void toggleAutoStart(e.target.checked)}/> 自动启动 BTFLy</span>{!cfg&&<small>请先保存交接设置后再设置自动启动。</small>}{autoBusy&&<small>保存中…</small>}</label>
  </div>
  <p className="hint">蜂群自报未解的高难题可生成交接提示词，写入本机交接目录交给 CTF-BTFLy 一类的单题解题方；回传 flag 与数据后由中控台统一提交。</p>
  <p className="hint">交接默认开启自动值守（赛事级）：「交接设置」中已默认勾选，保存后即自动建单、投递、收取并提交；可手动取消勾选关闭。旧配置缺少 auto 字段时按开启处理。</p>
  <p>{view.config?<>{view.config.bridge}<br/>{view.config.platform} · {autoOf(view.config)?'自动值守已开启（默认开启）':'自动值守未开启'}</>:<span className="hint">尚未配置交接目录与平台地址。</span>}</p>
  <div className="actions">
   <button type="button" onClick={openSetup}>交接设置</button>
   <button type="button" onClick={()=>setToken(true)}>{view.has_token?'更换平台令牌':'设置平台令牌'}</button>
  </div>
  <div className="handoff-statebar" data-testid="handoff-state">
  <span className={'handoff-state-badge '+(last?last.state:'none')} data-state={last?.state??'none'}>{last?(states[last.state]??last.state):'尚未发起交接'}</span>
  <span className="handoff-slot-hint">BTFLy 并行槽位：{dispatched!=null?`已占用 ${dispatched}/${slots}`:`最多 ${slots} 个并行`}（最多 {slots} 个并行题；已投递等回传占位）</span>
 </div>
 {last&&<div className="wallet" data-testid="handoff-latest" data-state={last.state}>
    <strong>{last.id} · {states[last.state]??last.state}{last.status?' · '+statuses[last.status]:''}{last.outcome?' · '+outcomes[last.outcome]:''}</strong>
    <p>{reasons[last.reason]??last.reason} · 更新于 {time(last.updated_ms)}{last.dir&&<><br/><span className="path">{last.dir}</span></>}</p>
    {last.flag&&<p>回传 flag　<code>{last.flag}</code></p>}
  </div>}
  {view.prompt&&<details><summary>交接提示词（r{last?.prompt_revision}）</summary><pre>{view.prompt}</pre></details>}
  <div className="actions">
   {(!last||last.state==='submitted'||last.state==='cancelled')&&<>
     <button type="button" onClick={()=>act('handoff-create',['swarm-unresolved',crypto.randomUUID(),String(task.revision)],'已生成交接提示词（蜂群未解）。')}>生成交接 · 蜂群未解</button>
     <button type="button" onClick={()=>act('handoff-create',['manual',crypto.randomUUID(),String(task.revision)],'已生成交接提示词（人工）。')}>生成交接 · 人工</button>
   </>}
   {last?.state==='queued'&&<button type="button" onClick={()=>act('handoff-dispatch',[crypto.randomUUID(),String(task.revision)],'已写入交接目录。')}>投递到交接目录</button>}
   {last?.state==='dispatched'&&<button type="button" onClick={()=>act('handoff-collect',[crypto.randomUUID(),String(task.revision)],'已收取回传并归档。')}>收取回传</button>}
   {last?.state==='returned'&&last.status==='solved'&&<button type="button" onClick={()=>act('handoff-submit',['-',crypto.randomUUID(),String(task.revision)],'已提交并保存平台回执。')}>提交到平台</button>}
   {last&&['queued','dispatched','returned'].includes(last.state)&&<button type="button" onClick={()=>act('handoff-cancel',['人工取消',crypto.randomUUID(),String(task.revision)],'已取消交接单。')}>取消交接</button>}
  </div>
  <details className="handoff-delivery" data-testid="handoff-delivery">
   <summary>赛后队内交付清单（已具备 {deliveryOk} / {delivery.length} 项{deliveryUnknown?' · 未知 '+deliveryUnknown:''}）</summary>
   <div className="dlv-panel">
    <p className="hint">只读自当前题目快照（材料来源计数、日志运行数、WP 标签与未登记类别），用于赛后队内交付逐项核对；快照未提供的字段显示未知，不猜测。</p>
    <ul className="dlv-list">{delivery.map(d=><li key={d.key} className="dlv-item" data-key={d.key} data-state={d.state}>
      <span className={'dlv-badge '+d.state}>{d.state==='ok'?'已具备':d.state==='unknown'?'未知':'缺失'}</span>
      <b>{d.label}</b><span className="dlv-detail">{d.detail}</span>
    </li>)}</ul>
    <p className="dlv-wpline">WP 分层：底稿 {wpLayers.known?(wpLayers.draftOk?'可用':'待核'):'无数据'} · 队员正式稿 {wpLayers.known?(wpLayers.formal?'有':'无'):'无数据'} · 已核验稿 无数据（快照未提供，不伪造）</p>
    <p className="hint">手写正式稿不会被系统覆盖：AI 只在正式稿不存在时生成，底稿更新另存到底稿历史。完整交付可结合「材料与导出 → 全场私人副本」与「设置 → 整库备份」。</p>
   </div>
  </details>
  {setup&&<Modal title="交接设置" close={()=>setSetup(false)}>
   <p>交接目录必须在工作区之外，只放提示词、附件副本与回传约定。平台只保存地址；令牌另行加密保存在当前 Windows 用户目录。</p>
   {reuseHint&&<p className="hint">已填入平台配置地址；平台令牌可在未单独设置交接专用令牌时复用平台配置令牌，无需重复录入。</p>}
   {showTokenHint&&<p className="hint">当前可复用平台配置令牌；未单独设置交接专用令牌时自动使用平台令牌，无需重复录入。</p>}
   <label>交接目录（本机绝对路径）<div className="field-with-button"><input value={bridge} onChange={e=>setBridge(e.target.value)} placeholder="D:\\CCB-BTFLy-交接" maxLength={512} autoComplete="off"/><button type="button" onClick={()=>setPicking(true)}><FolderOpen/>浏览文件夹</button></div></label>
   <label>平台地址<input value={platform} onChange={e=>setPlatform(e.target.value)} placeholder="https://ctf.example.com" maxLength={512} autoComplete="off"/></label>
   <label><span><input type="checkbox" name="auto" checked={auto} onChange={e=>setAuto(e.target.checked)}/> 自动值守（默认开启；后台自动建单、投递、收取并提交）</span></label>
   <p className="hint">默认开启：新赛事/未配置时已勾选，保存即生效，无需再手动开启；取消勾选可关闭该赛事的自动值守（手动生成交接与提交仍可用）。</p>
   <label><span><input type="checkbox" name="auto_start_btfly" checked={formAutoStart} onChange={e=>setFormAutoStart(e.target.checked)}/> 自动启动 BTFLy（默认关闭；BTFLy 未运行时由下一轮巡检尝试拉起）</span></label>
   <label>超时未解（分钟，0=关闭，0–1440）<input type="number" name="timeout_minutes" min={0} max={1440} step={1} value={formTimeout} onChange={e=>setFormTimeout(e.target.value)}/></label>
   <p className="hint">默认 0 关闭；达到设定分钟数仍未解决时按超时未解处理。</p>
   <label>额外重试次数（0–5）<input type="number" name="retry_max" min={0} max={5} step={1} value={formRetryMax} onChange={e=>setFormRetryMax(e.target.value)}/></label>
   <p className="hint">新表单默认 2；对未解回传追加的额外重试次数，0 表示不重试。</p>
   <label>重试间隔（秒，0–3600）<input type="number" name="retry_backoff_seconds" min={0} max={3600} step={1} value={formBackoff} onChange={e=>setFormBackoff(e.target.value)}/></label>
   <p className="hint">新表单默认 60 秒；两次重试之间的等待时间。</p>
   {formError&&<p className="handoff-form-error" role="alert">{formError}</p>}
   <footer><button type="button" onClick={()=>setSetup(false)}>取消</button><button type="button" className="primary" onClick={saveSetup}>保存设置</button></footer>
  </Modal>}
  {tokenOpen&&<Modal title="本交接专用令牌（可选）" close={()=>setToken(false)}>
   <p>令牌只以当前 Windows 用户可解密的 DPAPI 密文保存在本机用户目录，不写入工作区、档案或命令行历史。平台令牌可在未单独设置时复用平台配置令牌，无需重复录入。</p>
   {view.token_source&&<p className="hint">当前令牌来源：{view.token_source==='handoff'?'交接专用令牌':view.token_source==='platform'?'平台配置令牌':'尚未设置'}。</p>}
   <label>平台令牌<input type="password" value={token} onChange={e=>setTokenText(e.target.value)} maxLength={512} autoComplete="off"/></label>
   <footer><button type="button" onClick={()=>setToken(false)}>取消</button><button type="button" className="primary" disabled={token.trim().length<8} onClick={()=>void run(async()=>{await api('handoff-token',contest,token.trim());setTokenText('');setToken(false);await refreshAll();notify('已保存平台令牌。')})}>保存令牌</button></footer>
  </Modal>}
  {picking&&<FolderPicker title="选择交接目录" initial={bridge} confirmLabel="使用此文件夹" onCancel={()=>setPicking(false)} onPick={p=>{setBridge(p);setPicking(false)}}/>}
 </section>
}
