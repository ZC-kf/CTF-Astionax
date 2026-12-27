import {useEffect,useState} from 'react'
import {RefreshCw} from 'lucide-react'
import {api,pathName,time} from './archive'
import {writeClipboard} from './clipboard'

// ---------- 总览：本机环境检查（读取 04-Setup/checker/last-report.json 的判定结果） ----------
export type EnvState='ok'|'warn'|'fail'|'missing'|'stale'|'corrupt'|'other_root'
export type EnvIssue={name:string;status:string;detail?:string;fix?:string}
export type EnvSummary={pass:number;warn:number;fail:number}
export type EnvReport={
 state:EnvState|string;label?:string;report_path?:string;exists?:boolean;
 checked_at?:string|null;checked_at_ms?:number|null;age_ms?:number|null;stale?:boolean;
 full?:boolean;root?:string;same_root?:boolean;
 summary?:EnvSummary;issues?:EnvIssue[];message?:string
}
export type EnvRunResult={run?:{ok?:boolean;exit?:number|null;seconds?:number|null;output_tail?:string};report?:EnvReport}
type PreflightSummary={write_ok?:boolean;index_ok?:boolean;staging?:number;issues?:string[];scope?:string;checked_ms?:number}

// ---------- C18 / C25 / C36：组件诊断状态与脱敏诊断包导出（字段防御式读取，失败降级不阻塞） ----------
export type DiagComponent={id?:string;name?:string;label?:string;state?:string;status?:string;source?:string;last_success_ms?:number|null;last_error_ms?:number|null;detail?:string;message?:string;error?:string}
const fmtBytes=(n:number)=>n<1024?n+' B':n<1048576?(n/1024).toFixed(1)+' KiB':n<1073741824?(n/1048576).toFixed(2)+' MiB':(n/1073741824).toFixed(2)+' GiB'
function normalizeDiagComponents(raw:unknown):DiagComponent[]{
 const pick=(v:unknown):DiagComponent[]=>{
  if(!Array.isArray(v))return []
  const out:DiagComponent[]=[]
  for(const item of v){
   if(item&&typeof item==='object'&&!Array.isArray(item))out.push(item as DiagComponent)
  }
  return out
 }
 if(Array.isArray(raw))return pick(raw)
 if(!raw||typeof raw!=='object')return []
 const o=raw as Record<string,unknown>
 const direct=pick(o.components);if(direct.length)return direct
 const items=pick(o.items);if(items.length)return items
 const diag=pick(o.diagnostics);if(diag.length)return diag
 if(o.diagnostics&&typeof o.diagnostics==='object'&&!Array.isArray(o.diagnostics)){
  const nested=pick((o.diagnostics as Record<string,unknown>).components);if(nested.length)return nested
 }
 const out:DiagComponent[]=[]
 for(const [id,v] of Object.entries(o)){
  if(v&&typeof v==='object'&&!Array.isArray(v)&&('state' in v||'last_success_ms' in v||'source' in v)){
   out.push({id,...(v as Omit<DiagComponent,'id'>)})
  }
 }
 return out
}
const diagStateNames:Record<string,string>={ok:'正常',ready:'就绪',healthy:'正常',running:'运行中',degraded:'降级',warn:'提示',error:'异常',fail:'失败',failed:'失败',down:'不可用',offline:'离线',unavailable:'不可用',unchecked:'未检测',unknown:'未知'}
function diagState(s?:string){const k=String(s||'').toLowerCase();return k||'unknown'}
function diagStateText(s?:string){const k=String(s||'').toLowerCase();return diagStateNames[k]||(s||'未知')}

const envStates=['ok','warn','fail','missing','stale','corrupt','other_root']
const envStateNames:Record<string,string>={ok:'检查通过',warn:'有提示项',fail:'有失败项',missing:'尚未检查',stale:'报告已过期',corrupt:'报告损坏',other_root:'报告来自旧安装位置'}
const envStateMessages:Record<string,string>={
 missing:'尚未运行环境检查',
 stale:'检查报告已过期（超过 24 小时），建议重新检查',
 corrupt:'检查报告损坏，请重新完整检查',
 other_root:'报告来自旧安装位置，请重新检查'
}
const envBadgeClass=(s:string)=>'envcheck-badge level-'+(envStates.includes(s)?s:'missing')
const envLevel=(s:string)=>envStates.includes(s)?s:'missing'
const issueLevel=(s:string)=>{const k=String(s||'').toUpperCase();return k==='FAIL'?'fail':k==='WARN'?'warn':'other'}
const issueStatusName=(s:string)=>{const k=String(s||'').toUpperCase();return k==='FAIL'?'失败':k==='WARN'?'提示':(s||'提示')}
const checkedLabel=(r:EnvReport)=>{
 const ms=r.checked_at_ms
 if(typeof ms==='number'&&Number.isFinite(ms))return time(ms)
 return r.checked_at?r.checked_at:'暂无记录'
}
const ISSUE_LIMIT=5

export function EnvCheckCard(){
 const [report,setReport]=useState<EnvReport>()
 const [problem,setProblem]=useState('')
 const [loaded,setLoaded]=useState(false)
 const [running,setRunning]=useState<''|'quick'|'full'>('')
 const [note,setNote]=useState<{level:'ok'|'warn'|'bad';text:string}>()
 const [expanded,setExpanded]=useState(false)
 const apply=(r:EnvReport)=>{setReport(r);setProblem('');setExpanded(false)}
 async function load(){
   try{apply(await api<EnvReport>('env-report'))}
   catch(e){setProblem(e instanceof Error?e.message:String(e));setReport(undefined)}
   finally{setLoaded(true)}
 }
 useEffect(()=>{void load()},[])
 async function quick(){
   if(running)return
   setRunning('quick');setNote(undefined)
   try{
     const v=await api<PreflightSummary>('preflight')
     const parts=[`写入与读回 ${v.write_ok?'通过':'失败'}`,`索引 ${v.index_ok?'一致':'需检查'}`]
     if(typeof v.staging==='number')parts.push(`未登记暂存 ${v.staging} 项`)
     const issues=(v.issues??[]).filter(Boolean)
     const ok=!!v.write_ok&&!!v.index_ok&&!issues.length
     setNote({
       level:ok?'ok':(v.write_ok&&v.index_ok?'warn':'bad'),
       text:(ok?'快速检查完成：':'快速检查需留意：')+parts.join('，')+(issues.length?'。问题：'+issues.join('；'):'。')
     })
     await load()
   }catch(e){
     setNote({level:'warn',text:'快速检查失败：'+(e instanceof Error?e.message:String(e))})
   }
   finally{setRunning('')}
 }
 async function full(){
   if(running)return
   setRunning('full');setNote(undefined)
   try{
     const v=await api<EnvRunResult>('env-run','1')
     const run=v.run
     if(run&&run.ok===false){
       const tail=(run.output_tail??'').trim()
       setNote({level:'warn',text:'完整检查未完成（退出码 '+(run.exit??'未知')+'）。'+(tail?'\n'+tail.slice(-400):'')})
     }else{
       const sec=typeof run?.seconds==='number'?run.seconds.toFixed(1):'—'
       const code=run?.exit??0
       setNote({level:code===0?'ok':'warn',text:'完整检查已完成（退出码 '+code+'，用时 '+sec+' 秒）。'})
     }
     if(v.report)apply(v.report)
     else await load()
   }catch(e){
     setNote({level:'warn',text:'完整检查未能运行：'+(e instanceof Error?e.message:String(e))})
   }
   finally{setRunning('')}
 }
 const state=report?.state??'missing'
 const issues=(report?.issues??[]).filter(i=>String(i.status||'').toUpperCase()!=='PASS')
 const visible=expanded?issues:issues.slice(0,ISSUE_LIMIT)
 const message=report?(report.message||envStateMessages[state]||''):''
 const summary=report?.summary
 return <section className="envcheck" aria-label="本机环境检查">
  <header>
   <h2>本机环境检查</h2>
   <div className="envcheck-actions">
    <button type="button" disabled={running!==''} onClick={()=>void quick()}>{running==='quick'?'快速检查中…':'快速检查'}</button>
    <button type="button" disabled={running!==''} onClick={()=>void full()}>{running==='full'?'完整检查中…':'完整检查'}</button>
   </div>
  </header>
  {problem?<p className="envcheck-problem">无法读取环境报告</p>:
   !loaded?<p className="envcheck-problem">正在读取环境报告…</p>:
   !report?<p className="envcheck-problem">无法读取环境报告</p>:<>
   <div className="envcheck-state">
    <span className={envBadgeClass(state)} data-env-state={state}>{report.label||envStateNames[state]||state}</span>
    {message&&<span className="envcheck-message">{message}</span>}
   </div>
   <div className="envcheck-meta">
    <span>检查时间 <b>{checkedLabel(report)}</b></span>
    {summary&&<span>通过 <b className="envcheck-pass">{summary.pass??0}</b><i>·</i>提示 <b className="envcheck-warn">{summary.warn??0}</b><i>·</i>失败 <b className="envcheck-fail">{summary.fail??0}</b></span>}
    <span className={'envcheck-full'+(report.full?'':' quick')}>{report.full?'完整检查':'快速检查'}</span>
   </div>
   {report.same_root===false&&report.root&&<p className="envcheck-root">报告目录 {pathName(report.root)}</p>}
   {issues.length>0&&<>
    <ul className="envcheck-issues">
     {visible.map((it,i)=><li key={(it.name||'item')+'-'+i} className={'envcheck-issue level-'+issueLevel(it.status)}>
      <div className="envcheck-issue-head"><strong>{it.name||'未命名检查项'}</strong><span className="envcheck-issue-tag">{issueStatusName(it.status)}</span></div>
      {it.detail&&<p>{it.detail}</p>}
      {it.fix&&<p className="envcheck-fix">建议：{it.fix}</p>}
     </li>)}
    </ul>
    {issues.length>ISSUE_LIMIT&&<button type="button" className="plain envcheck-more" onClick={()=>setExpanded(v=>!v)}>{expanded?'收起':'还有 '+(issues.length-ISSUE_LIMIT)+' 项'}</button>}
   </>}
   {note&&<p className={'envcheck-note level-'+note.level} role="status">{note.text}</p>}
  </>}
 </section>
}

// ---------- 设置：运行状态（各组件版本/位置/状态；运行中仅当后端明确返回 running） ----------
export type RuntimeState='running'|'installed'|'unresponsive'|'offline'|'unchecked'|'not_installed'|string
export type RuntimeComponent={id:string;label:string;version?:string|null;path?:string;state:RuntimeState;detail?:string;checked_ms?:number|null}
export type RuntimeReport={checked_ms?:number|null;install_root?:string;install_version?:string|null;layout?:string;components?:RuntimeComponent[]}

const runtimeNames:Record<string,string>={running:'运行中',installed:'已安装（未验证运行）',unresponsive:'无响应',offline:'离线',unchecked:'未检查',not_installed:'未安装'}
const runtimeLabel=(s:string)=>runtimeNames[s]??(s||'未知')
const runtimeLevel=(s:string)=>runtimeNames[s]?s:'unchecked'
const layoutName=(l:string)=>l==='installed'?'安装版':l==='dev'?'开发版':(l||'未知')

export function RuntimeStatus(){
 const [data,setData]=useState<RuntimeReport>()
 const [problem,setProblem]=useState('')
 const [loaded,setLoaded]=useState(false)
 const [loading,setLoading]=useState(false)
 const [diagNote,setDiagNote]=useState('')
 const [diag,setDiag]=useState<DiagComponent[]|null>(null)
 const [diagProblem,setDiagProblem]=useState('')
 const [diagLoaded,setDiagLoaded]=useState(false)
 const [diagLoading,setDiagLoading]=useState(false)
 const [exporting,setExporting]=useState(false)
 const [exportInfo,setExportInfo]=useState<{ok:boolean;text:string}>()
 async function load(){
   setLoading(true)
   try{setData(await api<RuntimeReport>('runtime-status'));setProblem('')}
   catch(e){setProblem(e instanceof Error?e.message:String(e))}
   finally{setLoaded(true);setLoading(false)}
 }
 async function loadDiag(){
   setDiagLoading(true)
   try{
     const raw=await api<unknown>('diagnostics-status')
     const comps=normalizeDiagComponents(raw)
     const meta=raw&&typeof raw==='object'&&!Array.isArray(raw)?raw as {ok?:boolean;error?:string}:{}
     if(meta.error&&!comps.length)setDiagProblem(String(meta.error))
     else setDiagProblem('')
     setDiag(comps)
   }catch(e){setDiag(null);setDiagProblem(e instanceof Error?e.message:String(e))}
   finally{setDiagLoaded(true);setDiagLoading(false)}
 }
 async function exportDiag(){
   if(exporting)return
   setExporting(true);setExportInfo(undefined)
   try{
     const raw=await api<unknown>('diagnostics-export')
     const o=raw&&typeof raw==='object'&&!Array.isArray(raw)?raw as Record<string,unknown>:{}
     if(o.ok===false||typeof o.path!=='string'||!o.path){
       setExportInfo({ok:false,text:'导出失败：'+String(o.error||o.message||'后台未返回诊断包路径（该功能可能尚未启用）')})
     }else{
       const bytes=typeof o.bytes==='number'?o.bytes:null
       const sha=typeof o.sha256==='string'&&o.sha256?o.sha256:''
       setExportInfo({ok:true,text:'已导出脱敏诊断包：'+o.path+(bytes!=null?' · '+fmtBytes(bytes):'')+(sha?' · SHA-256 '+sha:'')})
     }
   }catch(e){
     setExportInfo({ok:false,text:'导出失败：'+(e instanceof Error?e.message:String(e))})
   }finally{setExporting(false)}
 }
 useEffect(()=>{void load();void loadDiag()},[])
 const components=data?.components??[]
 const layout=data?.layout??''
 const copyDiag=async()=>{
  const diag={
   schema:'astionax-diagnostics/1',
   exported_at:new Date().toISOString(),
   install_version:data?.install_version??null,
   layout:data?.layout??null,
   checked_ms:data?.checked_ms??null,
   components:components.map(c=>({id:c.id,label:c.label,version:c.version??null,state:c.state,detail:typeof c.detail==='string'?c.detail.replace(/[A-Za-z]:\\[^\s"']+/g,'<path>').replace(/\/(?:home|Users)\/[^\s"']+/g,'<path>'):''})),
   notes:'本摘要不含路径、凭据、API Key 或 Token；仅用于问题定位。',
  }
  const ok=await writeClipboard(JSON.stringify(diag,null,2))
  setDiagNote(ok?'已复制脱敏诊断摘要（不含路径与凭据）。':'复制失败，请手动选择文本。')
 }
 return <section className="runtime">
  <header>
   <h2>运行状态</h2>
   <div className="envcheck-actions">
    <button type="button" disabled={loading} onClick={()=>void load()}><RefreshCw/>刷新</button>
    <button type="button" disabled={!data} onClick={()=>void copyDiag()}>复制脱敏诊断摘要</button>
    <button type="button" disabled={exporting} onClick={()=>void exportDiag()}>{exporting?'正在导出…':'导出脱敏诊断包'}</button>
   </div>
  </header>
  <p className="hint">集中显示各组件版本、位置与状态。「运行中」仅在后端明确探测到时显示；文件存在只表示已安装（未验证运行）。</p>
  {problem&&<p className="runtime-problem" role="status">无法读取运行状态：{problem}</p>}
  {diagNote&&<p className="hint" role="status">{diagNote}</p>}
  {exportInfo&&<p className={exportInfo.ok?'hint':'runtime-problem'} role={exportInfo.ok?'status':'alert'} data-diagnostics-export={exportInfo.ok?'ok':'fail'}>{exportInfo.text}</p>}
  <section className="diag-status" aria-label="组件诊断状态">
   <h3>组件状态（诊断）</h3>
   <p className="hint">读取各组件最近成功/失败时间与数据来源；失败或未启用时降级显示，不影响上方运行状态。</p>
   {diagLoading&&!diagLoaded&&<p className="hint">正在读取组件诊断状态…</p>}
   {diagProblem&&!(diag&&diag.length)&&<p className="hint" role="status">组件诊断状态读取失败：{diagProblem}</p>}
   {diag&&diag.length>0&&<div className="diag-grid">
    {diag.map((c,i)=><div className="diag-card" key={(c.id||c.name||'c')+'-'+i} data-component={c.id||c.name||''} data-state={c.state||c.status||''}>
     <header><b>{c.label||c.name||c.id||'组件'}</b><span className={'diag-chip state-'+diagState(c.state||c.status)}>{diagStateText(c.state||c.status)}</span></header>
     <small className="diag-meta">来源 {c.source||'未提供'}{c.last_success_ms?` · 最近成功 ${time(c.last_success_ms)}`:' · 尚无成功记录'}{c.last_error_ms?` · 最近错误 ${time(c.last_error_ms)}`:''}</small>
     {(c.detail||c.message||c.error)&&<p className="hint diag-detail">{c.detail||c.message||c.error}</p>}
    </div>)}
   </div>}
   {diagLoaded&&!diagProblem&&!(diag&&diag.length)&&<p className="hint">后台未返回组件诊断状态。</p>}
  </section>
  {!loaded&&!problem&&<p>正在读取运行状态…</p>}
  {data&&<>
   <div className="runtime-meta">
    <span>安装版本 <b>{data.install_version||'未记录'}</b></span>
    <span>布局 <b>{layoutName(layout)}</b><span className="runtime-chip">{layout||'unknown'}</span></span>
    <span>检测时间 <b>{time(data.checked_ms??null)}</b></span>
   </div>
   <div className="runtime-scroll">
    <table className="runtime-table">
     <thead><tr><th>名称</th><th>版本</th><th>位置</th><th>状态</th><th>详情</th></tr></thead>
     <tbody>
      {components.map(c=><tr key={c.id} data-component={c.id}>
       <th scope="row" className="runtime-name">{c.label||c.id}<small>{c.id}</small></th>
       <td><span className="runtime-version">{c.version||'—'}</span></td>
       <td><span className="runtime-path">{pathName(c.path)||'—'}</span></td>
       <td><span className={'runtime-state state-'+runtimeLevel(c.state)} data-state={c.state}><i className="runtime-dot"/>{runtimeLabel(c.state)}</span></td>
       <td><span className="runtime-detail">{c.detail||'—'}</span></td>
      </tr>)}
     </tbody>
    </table>
   </div>
   {!components.length&&<p className="hint">后端未返回组件列表。</p>}
   {data.install_root&&<p className="hint runtime-root">安装根 {pathName(data.install_root)}</p>}
  </>}
 </section>
}
