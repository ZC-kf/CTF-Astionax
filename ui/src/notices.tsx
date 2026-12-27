import {useEffect,useMemo,useRef,useState} from 'react'
import {Bell,X} from 'lucide-react'
import {api,time,pathName,type Contest,type StorageInfo,type Task,type Watch} from './archive'
import type {RecoverySummary} from './contest'

// ---------- 第 05 批剩余 R06：顶栏通知中心（统一告警、合并、首次出现/已解除、跳转） ----------
export const severityOrder=['data_loss','recording','storage','review','low'] as const
export type NoticeSeverity=typeof severityOrder[number]
export type NoticeTarget={page:number;anchor?:string}
type Draft={key:string;severity:NoticeSeverity;title:string;detail?:string;target:NoticeTarget}
type NoticeEntry=Draft&{first_ms:number;resolved_ms:number|null}
const rank:Record<NoticeSeverity,number>={data_loss:0,recording:1,storage:2,review:3,low:4}
const severityLabels:Record<NoticeSeverity,string>={data_loss:'数据丢失风险',recording:'录像异常',storage:'存储不足',review:'复核待办',low:'低额'}
const LOW_FREE_BYTES=512*1024*1024
const pretty=(n:number)=>n<1024?n+' B':n<1048576?(n/1024).toFixed(1)+' KiB':n<1073741824?(n/1048576).toFixed(2)+' MiB':(n/1073741824).toFixed(2)+' GiB'
const severityOf=(s:string):NoticeSeverity=>(severityOrder as readonly string[]).includes(s)?s as NoticeSeverity:'review'
const targetKey=(t:NoticeTarget)=>t.page+'|'+(t.anchor??'')
const RECORDING_TROUBLE=['状态失联','需要复核','状态未知']
type AutoRule={id?:string;enabled?:boolean;state?:string;missing?:string[];error?:string|null;detail?:string}
type AutoStatus={ok?:boolean;rules?:AutoRule[];error?:string}

export type NoticeInput={
 active:boolean;offline:boolean;contest?:Contest;tasks:Task[];watchers:Watch[];
 recording:{label:string;alert?:boolean;remaining?:number|null};
 onOpen:(target:NoticeTarget)=>void;
 workspaceId?:string;
}
type SeenEntry={fingerprint:string;seen_ms:number}
const STORE_PREFIX='ccb.notice.seen.v2:'
function fingerprint(n:{key:string;title:string;detail?:string}){
 const raw=n.key+'\u0001'+n.title+'\u0001'+(n.detail??'')
 let h=2166136261
 for(let i=0;i<raw.length;i++){h^=raw.charCodeAt(i);h=Math.imul(h,16777619)}
 return raw.length.toString(36)+':'+h.toString(16)
}
function loadSeen(storeKey:string):Record<string,SeenEntry>{
 try{
  const raw=localStorage.getItem(storeKey)
  if(!raw)return {}
  const parsed=JSON.parse(raw)
  if(!parsed||typeof parsed!=='object'||Array.isArray(parsed))return {}
  const out:Record<string,SeenEntry>={}
  for(const [k,v] of Object.entries(parsed)){
   if(v&&typeof v==='object'&&typeof (v as SeenEntry).fingerprint==='string'&&typeof (v as SeenEntry).seen_ms==='number')out[k]=v as SeenEntry
  }
  return out
 }catch{return {}}
}
function saveSeen(storeKey:string,value:Record<string,SeenEntry>){
 try{localStorage.setItem(storeKey,JSON.stringify(value))}catch{/* 无 localStorage 时仅保留内存态 */}
}

function buildDrafts(input:{
 contest?:Contest;tasks:Task[];watchers:Watch[];
 recording:{label:string;alert?:boolean;remaining?:number|null};
 offline:boolean;recovery?:RecoverySummary;storage?:StorageInfo;automation?:AutoStatus;
}):Draft[]{
 const drafts:Draft[]=[]
 if(input.offline){
  drafts.push({key:'backend-offline',severity:'data_loss',title:'归档后台连接中断',detail:'当前显示上次读取的档案，请重新连接。',target:{page:0}})
 }
 const handoffRule=input.automation?.rules?.find(r=>r.id==='auto_handoff_btfly')
 if(handoffRule&&handoffRule.enabled===true&&(handoffRule.state==='blocked'||handoffRule.state==='error')){
  const missing=Array.isArray(handoffRule.missing)?handoffRule.missing.map(String).filter(Boolean):[]
  const detail=missing.length?missing.join('；'):(handoffRule.error||handoffRule.detail||'请检查自动交接设置与 BTFLy 状态。')
  drafts.push({key:'automation-handoff',severity:'review',title:handoffRule.state==='blocked'?'自动交接未就绪':'自动交接异常',detail,target:{page:6,anchor:'settings-agent'}})
 }
 for(const w of input.watchers){
  if(w.status.error){
   drafts.push({key:`watch-error:${w.contest}:${w.task}:${w.source}:${w.run}`,severity:'data_loss',title:`日志读取中断：${w.task} / ${w.run}`,detail:String(w.status.error),target:{page:1}})
  }else if(w.status.warning){
   drafts.push({key:`watch-warning:${w.contest}:${w.task}:${w.source}:${w.run}`,severity:'data_loss',title:`日志内容变化：${w.task} / ${w.run}`,detail:String(w.status.warning),target:{page:1}})
  }
 }
 const recovery=input.recovery
 if(recovery&&!recovery.index_ok){
  drafts.push({key:'recovery-index',severity:'data_loss',title:'归档索引校验异常',detail:'索引缺失、损坏或与档案不一致，请在总览「启动恢复」重新检查。',target:{page:0}})
 }
 if(recovery&&recovery.verify_bad!=null&&recovery.verify_bad>0){
  drafts.push({key:'recovery-verify',severity:'data_loss',title:`有 ${recovery.verify_bad} 题档案校验失败`,detail:'材料摘要或修订记录可能损坏，请核对原件与备份。',target:{page:0}})
 }
 const storage=input.storage
 if(storage?.migration){
  drafts.push({key:'storage-migration',severity:'data_loss',title:'数据迁移尚未完成',detail:`目标 ${pathName(storage.migration.target)}（${storage.migration.state==='deferred'?'录制结束后执行':'下次启动时执行'}）`,target:{page:6}})
 }
 if(storage&&storage.free_bytes!=null&&storage.free_bytes<LOW_FREE_BYTES){
  drafts.push({key:'storage-low-disk',severity:'storage',title:'磁盘可用空间不足',detail:`可用 ${pretty(storage.free_bytes)}，低于录制封段保留的 512 MiB。`,target:{page:6}})
 }
 if(input.recording.alert){
  drafts.push({key:'recording-alert',severity:'recording',title:'录像状态需要核查',detail:'请打开独立录制窗口检查录制状态。',target:{page:5}})
 }
 if(input.recording.remaining!=null){
  drafts.push({key:'recording-expiring',severity:'recording',title:'录制授权即将到期',detail:`预计剩余 ${input.recording.remaining} 秒，到时自动停止并封段。`,target:{page:5}})
 }
 if(RECORDING_TROUBLE.includes(input.recording.label)){
  drafts.push({key:'recording-state',severity:'recording',title:`录像服务${input.recording.label}`,detail:'请打开独立录制窗口确认现状。',target:{page:5}})
 }
 // 未解出（unsolved）不再进入待人工复核，也不生成待复核通知；仅异常项需复核。
 const todo=input.tasks.filter(t=>t.review&&t.review!=='done'&&t.review!=='unsolved')
 if(todo.length){
  drafts.push({key:'review-todo',severity:'review',title:`有 ${todo.length} 题待人工复核`,detail:todo.slice(0,3).map(t=>t.task+' '+t.title).join('、')+(todo.length>3?' 等':''),target:{page:2}})
 }
 const receipts=input.tasks.filter(t=>t.needs_receipt_review)
 if(receipts.length){
  drafts.push({key:'review-receipt',severity:'review',title:`有 ${receipts.length} 题回执待核`,detail:receipts.slice(0,3).map(t=>t.task+' '+t.title).join('、')+(receipts.length>3?' 等':''),target:{page:3}})
 }
 // 第 37 条：预算告警与低额手工钱包通知已移除（不再设置/提醒预算）。
 return drafts
}

export function NotificationCenter({active,offline,contest,tasks,watchers,recording,onOpen,workspaceId}:NoticeInput){
 const [open,setOpen]=useState(false)
 const [notices,setNotices]=useState<Record<string,NoticeEntry>>({})
 const storeKey=STORE_PREFIX+(workspaceId||'default')
 const [seen,setSeen]=useState<Record<string,SeenEntry>>(()=>loadSeen(storeKey))
 useEffect(()=>{setSeen(loadSeen(storeKey))},[storeKey])
 const [recovery,setRecovery]=useState<RecoverySummary>()
 const [storage,setStorage]=useState<StorageInfo>()
 const [automation,setAutomation]=useState<AutoStatus>()
 function probe(){
  if(!active)return
  api<RecoverySummary>('recovery-summary').then(setRecovery).catch(()=>{})
  api<StorageInfo>('storage-info').then(setStorage).catch(()=>{})
  api<AutoStatus>('automation-status','{}').then(setAutomation).catch(()=>{})
 }
 useEffect(()=>{
  if(!active)return
  let alive=true
  const load=()=>{
   api<RecoverySummary>('recovery-summary').then(v=>{if(alive)setRecovery(v)}).catch(()=>{})
   api<StorageInfo>('storage-info').then(v=>{if(alive)setStorage(v)}).catch(()=>{})
   api<AutoStatus>('automation-status','{}').then(v=>{if(alive)setAutomation(v)}).catch(()=>{})
  }
  load()
  const timer=setInterval(load,20000)
  return ()=>{alive=false;clearInterval(timer)}
 },[active,contest?.id])
 useEffect(()=>{
  if(!open)return
  const esc=(e:KeyboardEvent)=>{if(e.key==='Escape')setOpen(false)}
  window.addEventListener('keydown',esc)
  return ()=>window.removeEventListener('keydown',esc)
 },[open])
 const drafts=buildDrafts({contest,tasks,watchers,recording,offline,recovery,storage,automation})
 const signature=drafts.map(d=>[d.key,d.severity,d.title,d.detail??'',d.target.page,d.target.anchor??''].join('\u0001')).join('\u0002')
 const latest=useRef(drafts)
 latest.current=drafts
 useEffect(()=>{
  const current=latest.current
  setNotices(prev=>{
   const now=Date.now()
   const next:Record<string,NoticeEntry>={...prev}
   let changed=false
   const seen=new Set<string>()
   for(const d of current){
    seen.add(d.key)
    const old=next[d.key]
    if(!old){
     next[d.key]={...d,first_ms:now,resolved_ms:null}
     changed=true
    }else if(old.resolved_ms!=null||old.severity!==d.severity||old.title!==d.title||(old.detail??'')!==(d.detail??'')||old.target.page!==d.target.page||(old.target.anchor??'')!==(d.target.anchor??'')){
     next[d.key]={...d,first_ms:old.first_ms,resolved_ms:null}
     changed=true
    }
   }
   for(const k of Object.keys(next)){
    if(!seen.has(k)&&next[k].resolved_ms==null){
     next[k]={...next[k],resolved_ms:now}
     changed=true
    }
   }
   return changed?next:prev
  })
 },[signature])
 const sorted=useMemo(()=>Object.values(notices).sort((a,b)=>
  rank[severityOf(a.severity)]-rank[severityOf(b.severity)]
  ||Number(a.resolved_ms!=null)-Number(b.resolved_ms!=null)
  ||a.first_ms-b.first_ms
  ||a.key.localeCompare(b.key)
 ),[notices])
 const isUnread=(n:NoticeEntry)=>n.resolved_ms==null&&seen[n.key]?.fingerprint!==fingerprint(n)
 const unreadCount=sorted.filter(isUnread).length
 const activeCount=unreadCount
 const hasResolved=sorted.some(n=>n.resolved_ms!=null)
 function markSeen(entries:NoticeEntry[]){
  if(!entries.length)return
  setSeen(prev=>{
   const now=Date.now()
   const next={...prev}
   for(const n of entries)next[n.key]={fingerprint:fingerprint(n),seen_ms:now}
   saveSeen(storeKey,next)
   return next
  })
 }
 function toggle(){
  const next=!open
  setOpen(next)
  if(next)probe()
 }
 function clearResolved(){
  setNotices(prev=>{
   const next:Record<string,NoticeEntry>={}
   let changed=false
   for(const [k,v] of Object.entries(prev)){
    if(v.resolved_ms==null)next[k]=v
    else changed=true
   }
   return changed?next:prev
  })
 }
 return <div className="notify">
  <button type="button" className={'plain notify-btn'+(activeCount>0?' has-alerts':'')} aria-label="通知中心" aria-expanded={open} title={activeCount>0?`通知中心（${activeCount} 条未读）`:'通知中心'} onClick={toggle}>
   <Bell/>
   {activeCount>0&&<span className="notify-count" data-count={activeCount}>{activeCount>99?'99+':activeCount}</span>}
  </button>
  {open&&<>
   <div className="notify-backdrop" onClick={()=>setOpen(false)}/>
   <div className="notify-pop" role="dialog" aria-label="通知中心">
    <header>
     <h2>通知中心</h2>
     <button type="button" className="plain" aria-label="关闭通知中心" onClick={()=>setOpen(false)}><X/></button>
    </header>
    <p className="hint">按 数据丢失风险 &gt; 录像异常 &gt; 存储不足 &gt; 复核待办 排序。重复告警自动合并，并保留首次出现与解除时间；点击条目标记已读并跳转。</p>
    {!sorted.length?<p className="notify-empty">暂无通知。</p>:
     <div className="notify-list">{sorted.map(n=>{
      const sev=severityOf(n.severity)
      const resolved=n.resolved_ms!=null
      const unread=isUnread(n)
      return <button type="button" key={n.key} className={'notify-item'+(resolved?' resolved':'')+(unread?' unread':'')} data-key={n.key} data-severity={sev} data-resolved={resolved?'true':'false'} data-unread={unread?'true':'false'} onClick={()=>{markSeen([n]);onOpen(n.target);setOpen(false)}}>
       <span className="notify-sev">{severityLabels[sev]}</span>
       <span className="notify-body">
        <strong>{unread&&<i className="notify-dot" aria-label="未读"/>}{n.title}</strong>
        {n.detail&&<small>{n.detail}</small>}
        <small className="notify-meta">首次出现 {time(n.first_ms)}{resolved?` · 已解除 ${time(n.resolved_ms)}`:' · 持续中'}{unread?' · 未读':n.resolved_ms==null?' · 已读':''}</small>
       </span>
      </button>
     })}</div>}
    <div className="actions">
     {unreadCount>0&&<button type="button" className="plain" onClick={()=>markSeen(sorted.filter(isUnread))}>全部标为已读</button>}
     {hasResolved&&<button type="button" className="plain" onClick={clearResolved}>清除已解除</button>}
    </div>
   </div>
  </>}
 </div>
}
