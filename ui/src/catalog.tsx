import {useEffect,useMemo,useRef,useState} from 'react'
import {ChevronDown,ChevronRight,RefreshCw,Search} from 'lucide-react'
import {api,time,type PlatformStatus,type Task} from './archive'

// ---------- C17 题目目录核对视图 / C19 列宽拖拽记忆（按赛事隔离） ----------
type PlatformTaskLite={external_id?:string|number|null;task?:string;title?:string|null;category?:string|null;solved?:boolean;error?:string|null;synced_ms?:number|null}
type PlatformInfoLite={ok?:boolean;error?:string;tasks?:PlatformTaskLite[];counts?:{challenges?:number;solved?:number}|null}
type ColKey='category'|'task'|'title'|'platform'|'review'|'missing'|'updated'
const COLS:[ColKey,string,number][]=[
 ['category','分类',90],['task','题号',110],['title','标题',240],['platform','平台状态',120],
 ['review','复核状态',150],['missing','材料缺项',160],['updated','最后更新',150],
]
const DEFAULTS:Record<ColKey,number>={category:90,task:110,title:240,platform:120,review:150,missing:160,updated:150}
const MIN_W:Record<ColKey,number>={category:60,task:70,title:140,platform:84,review:96,missing:96,updated:110}
const MAX_W=520
const storeKey=(cid:string)=>`ccb.catalog-cols.${cid||'none'}`
function loadWidths(cid:string):Record<ColKey,number>{
 try{
  const raw=localStorage.getItem(storeKey(cid))
  if(!raw)return {...DEFAULTS}
  const parsed=JSON.parse(raw) as Partial<Record<ColKey,number>>
  const out={...DEFAULTS}
  for(const [k] of COLS){const v=parsed?.[k];if(typeof v==='number'&&Number.isFinite(v))out[k]=Math.min(MAX_W,Math.max(MIN_W[k],Math.round(v)))}
  return out
 }catch{return {...DEFAULTS}}
}

export function CatalogCheck({contestId,tasks,platformStatus,platformStatusError}:{contestId:string;tasks:Task[];platformStatus?:PlatformStatus;platformStatusError?:string}){
 const [q,setQ]=useState('')
 const [filter,setFilter]=useState<'all'|'missing'|'unsynced'|'review'>('all')
 const [expanded,setExpanded]=useState<Record<string,boolean>>({})
 const [widths,setWidths]=useState<Record<ColKey,number>>(()=>loadWidths(contestId))
 const [info,setInfo]=useState<PlatformInfoLite>()
 const [infoErr,setInfoErr]=useState('')
 const [infoLoading,setInfoLoading]=useState(false)
 const dragRef=useRef<{key:ColKey;startX:number;startW:number}|null>(null)

 useEffect(()=>{setWidths(loadWidths(contestId))},[contestId])
 useEffect(()=>{setExpanded({})},[contestId])
 useEffect(()=>{setQ('');setFilter('all')},[contestId])

 const loadInfo=useMemo(()=>async()=>{
  if(!contestId)return
  setInfoLoading(true)
  try{
   const v=await api<PlatformInfoLite>('platform-info',JSON.stringify({contest:contestId}))
   if(v&&typeof v==='object'&&v.ok!==false){setInfo(v);setInfoErr('')}
   else{setInfo(undefined);setInfoErr(v?.error||'平台题单读取失败')}
  }catch(e){setInfo(undefined);setInfoErr(e instanceof Error?e.message:String(e))}
  finally{setInfoLoading(false)}
 },[contestId])
 useEffect(()=>{void loadInfo()
  const onRefresh=()=>{void loadInfo()}
  window.addEventListener('ccb-refresh',onRefresh)
  return ()=>window.removeEventListener('ccb-refresh',onRefresh)
 },[loadInfo])

 // 列宽拖拽
 useEffect(()=>{
  const move=(e:PointerEvent)=>{
   const d=dragRef.current
   if(!d)return
   const next=Math.min(MAX_W,Math.max(MIN_W[d.key],Math.round(d.startW+(e.clientX-d.startX))))
   setWidths(w=>({...w,[d.key]:next}))
  }
  const up=()=>{
   if(!dragRef.current)return
   dragRef.current=null
   setWidths(w=>{
    try{localStorage.setItem(storeKey(contestId),JSON.stringify(w))}catch{/* 无 localStorage 时仅本页生效 */}
    return w
   })
  }
  window.addEventListener('pointermove',move)
  window.addEventListener('pointerup',up)
  window.addEventListener('pointercancel',up)
  return ()=>{window.removeEventListener('pointermove',move);window.removeEventListener('pointerup',up);window.removeEventListener('pointercancel',up)}
 },[contestId])

 function resetWidths(){
  setWidths({...DEFAULTS})
  try{localStorage.removeItem(storeKey(contestId))}catch{/* ignore */}
 }

 const platformTasks=useMemo<PlatformTaskLite[]|null>(()=>{
  if(!info||!Array.isArray(info.tasks)||!info.tasks.length)return null
  return info.tasks
 },[info])
 const platformMap=useMemo(()=>{
  const map=new Map<string,PlatformTaskLite>()
  for(const p of platformTasks??[]){
   if(p.task)map.set(String(p.task),p)
   if(p.external_id!=null)map.set(String(p.external_id),p)
  }
  return map
 },[platformTasks])
 const platformOf=(t:Task):{text:string;tone:string}=>{
  if(infoLoading&&!info)return {text:'读取中…',tone:'muted'}
  if(!platformTasks)return {text:'无平台题单',tone:'muted'}
  const p=platformMap.get(t.task)
  if(!p)return {text:'平台未同步',tone:'warn'}
  if(p.error)return {text:'同步异常',tone:'bad'}
  if(p.solved)return {text:'已解出',tone:'ok'}
  return {text:'已同步',tone:'ok'}
 }

 const stats=useMemo(()=>{
  const missing=tasks.filter(t=>t.unregistered.length>0).length
  const synced=platformTasks?tasks.filter(t=>platformMap.has(t.task)).length:null
  const review=tasks.filter(t=>t.review&&t.review!=='done'&&t.review!=='unsolved').length
  return {total:tasks.length,missing,synced,review}
 },[tasks,platformTasks,platformMap])

 const filtered=useMemo(()=>{
  const needle=q.trim().toLowerCase()
  return tasks.filter(t=>{
   if(filter==='missing'&&!t.unregistered.length)return false
   if(filter==='unsynced'&&(!platformTasks||platformMap.has(t.task)))return false
   if(filter==='review'&&!(t.review&&t.review!=='done'&&t.review!=='unsolved'))return false
   if(!needle)return true
   return [t.category,t.task,t.title,t.review_label,t.unregistered.join(' ')].join(' ').toLowerCase().includes(needle)
  }).sort((a,b)=>a.task.localeCompare(b.task,undefined,{numeric:true}))
 },[tasks,q,filter,platformTasks,platformMap])

 const platformNote=!platformTasks?('未读取到平台题单'+(infoErr?'（'+infoErr+'）':'')+'：仅显示本地目录，不做平台对比，不伪造平台状态。'):''
 const tableWidth=COLS.reduce((n,[k])=>n+widths[k],0)

 return <section className="catalog-check" aria-label="题目目录核对">
  <header>
   <h2>题目目录核对</h2>
   <div className="actions">
    <button type="button" disabled={infoLoading} onClick={()=>void loadInfo()}><RefreshCw/>刷新平台题单</button>
    <button type="button" className="plain" onClick={()=>{setQ('');setFilter('all');resetWidths()}}>重置筛选与列宽</button>
   </div>
  </header>
  <p className="hint">本地目录与平台题单核对：列 分类 / 题号 / 标题 / 平台状态 / 复核状态 / 材料缺项 / 最后更新；可搜索筛选，点击行展开缺项。表头右侧手柄可拖拽调整列宽，按赛事记忆。</p>
  <div className="catalog-stats" role="status">
   <span>已建档 <b>{stats.total}</b> 题</span>
   <span>平台同步题数 <b>{stats.synced==null?'—':stats.synced}</b>{platformTasks?` / ${platformTasks.length} 平台题`:'（无平台题单）'}</span>
   <span>缺材料 <b>{stats.missing}</b> 题</span>
   <span>待人工复核 <b>{stats.review}</b> 题</span>
   {platformStatus?.status_label&&<span>平台自检 <b>{platformStatus.status_label}</b></span>}
  </div>
  {(platformStatusError||infoErr)&&<p className="hint" role="status">平台状态：{platformStatusError||infoErr}{platformNote?'　'+platformNote:''}</p>}
  {platformNote&&<p className="hint catalog-platform-note" role="status">{platformNote}</p>}
  <div className="toolbar">
   <label className="find"><Search/><input aria-label="搜索目录核对" placeholder="搜索分类、题号、标题、复核状态或材料缺项" value={q} onChange={e=>setQ(e.target.value)}/></label>
   <select aria-label="筛选目录核对" value={filter} onChange={e=>setFilter(e.target.value as typeof filter)}>
    <option value="all">全部题目</option>
    <option value="missing">仅看材料缺项</option>
    <option value="unsynced">仅看平台未同步</option>
    <option value="review">仅看需人工复核</option>
   </select>
   <span className="hint">命中 {filtered.length} / {tasks.length} 题</span>
  </div>
  {!filtered.length?<p>{tasks.length?'没有匹配的题目。':'本场尚未建档题目。'}</p>:
   <div className="catalog-table-wrap">
    <table className="catalog-table" style={{width:tableWidth,tableLayout:'fixed'}}>
     <colgroup>{COLS.map(([k])=><col key={k} style={{width:widths[k]}}/>)}</colgroup>
     <thead><tr>
      {COLS.map(([k,label])=><th key={k} style={{width:widths[k]}} scope="col">
       <span className="catalog-th">{label}</span>
       <span className="catalog-resizer" role="separator" aria-label={'拖动调整列宽：'+label} aria-orientation="vertical"
        onPointerDown={e=>{e.preventDefault();e.stopPropagation();dragRef.current={key:k,startX:e.clientX,startW:widths[k]}}}/>
      </th>)}
     </tr></thead>
     <tbody>
      {filtered.map(t=>{
       const open=!!expanded[t.task]
       const pstat=platformOf(t)
       const p=platformMap.get(t.task)
       return <FragmentRow key={t.task} task={t} open={open} pstat={pstat} p={p} onToggle={()=>setExpanded(m=>({...m,[t.task]:!m[t.task]}))}/>
      })}
     </tbody>
    </table>
   </div>}
 </section>
}

function FragmentRow({task:t,open,pstat,p,onToggle}:{task:Task;open:boolean;pstat:{text:string;tone:string};p?:PlatformTaskLite;onToggle:()=>void}){
 const missing=t.unregistered
 return <>
  <tr className={'catalog-row'+(open?' open':'')} data-task={t.task} data-open={open?'true':'false'} onClick={onToggle}>
   <td>{t.category||'—'}</td>
   <td><button type="button" className="plain catalog-toggle" aria-expanded={open} aria-label={(open?'收起':'展开')+'题目 '+t.task} onClick={e=>{e.stopPropagation();onToggle()}}>{open?<ChevronDown/>:<ChevronRight/>}{t.task}</button></td>
   <td className="catalog-title">{t.title}</td>
   <td><span className={'catalog-chip '+pstat.tone}>{pstat.text}</span></td>
   <td>{t.review_label||'—'}</td>
   <td>{missing.length?<span className="catalog-chip warn">缺 {missing.length} 项</span>:<span className="catalog-chip ok">齐全</span>}</td>
   <td>{t.last_ms?time(t.last_ms):'—'}</td>
  </tr>
  {open&&<tr className="catalog-detail-row" data-task-detail={t.task}>
   <td colSpan={7}>
    <div className="catalog-detail">
     <div>
      <b>材料缺项</b>
      {missing.length?<p role="status">{missing.join('、')}</p>:<p className="hint">无缺项。</p>}
     </div>
     <div>
      <b>已登记材料</b>
      {Object.keys(t.origins).length?<p>{Object.entries(t.origins).map(([k,n])=>k.replace(/^\d+-/,'')+' '+n).join('　')}</p>:<p className="hint">尚无登记材料。</p>}
     </div>
     <div>
      <b>平台核对</b>
      {p?<p>平台题 {p.external_id!=null?p.external_id:'—'} · {p.title||'—'} · {p.solved?'已解出':'未标记解出'}{p.error?` · 错误：${p.error}`:''}{p.synced_ms?` · 同步于 ${time(p.synced_ms)}`:''}</p>:<p className="hint">{pstat.text}</p>}
     </div>
     <div>
      <b>本地修订</b>
      <p>r{t.revision} · {t.source||'尚无材料'} · 回执 {t.receipt_label||'—'}</p>
      <p className="path">{t.path}</p>
     </div>
    </div>
   </td>
  </tr>}
 </>
}
