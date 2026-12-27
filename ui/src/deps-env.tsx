import {useCallback,useEffect,useRef,useState} from 'react'
import {RefreshCw,Wrench} from 'lucide-react'
import {invoke,isTauri} from '@tauri-apps/api/core'
import {pathName,time} from './archive'

// ---------- 第 37 条：运行环境自检（蜂群 / BTFLy / 运行时）+ 一键本机安装 ----------
// 字段契约（桌面 agent 实现）：deps_status => {ok,root,ready,components:[{id,label,ok,path,missing,hint}],
// installer:{path,found,source},repair_available,message}；deps_repair({dryRun:false}) =>
// {ok,launched,dry_run,installer,args,message}。非 Tauri 或后端未实现时降级提示，不抛错。
export type DepsComponent={id?:string;label?:string;ok?:boolean;path?:string;missing?:string|null;hint?:string|null}
export type DepsInstaller={path?:string|null;found?:boolean;source?:string|null}
export type DepsStatus={
 ok?:boolean;root?:string;ready?:boolean;components?:DepsComponent[];installer?:DepsInstaller|null;
 repair_available?:boolean;message?:string;error?:string
}
export type DepsRepairResult={
 ok?:boolean;launched?:boolean;dry_run?:boolean;installer?:DepsInstaller|string|null;args?:string[]|string|null;message?:string;error?:string
}

const errText=(e:unknown)=>e instanceof Error?e.message:String(e??'未知错误')

export function DepsEnvCard(){
 const [status,setStatus]=useState<DepsStatus>()
 const [problem,setProblem]=useState('')
 const [note,setNote]=useState<{level:'ok'|'warn'|'bad';text:string}>()
 const [loading,setLoading]=useState(false)
 const [repairing,setRepairing]=useState(false)
 const alive=useRef(true)
 const pollRef=useRef<number|undefined>(undefined)

 const load=useCallback(async(silent=false)=>{
  if(!isTauri()){
   setProblem('当前为浏览器预览环境，无法执行本机依赖自检。')
   setStatus(undefined)
   return
  }
  if(!silent)setLoading(true)
  try{
   const v=await invoke<DepsStatus>('deps_status').catch((e:unknown)=>{throw e})
   if(!alive.current)return
   if(!v||typeof v!=='object'){
    setStatus(undefined);setProblem('后台未返回依赖自检结果（桌面端依赖自检接口尚未就绪）。')
    return
   }
   setStatus(v);setProblem('')
  }catch(e){
   if(alive.current){setStatus(undefined);setProblem('无法读取依赖自检结果：'+errText(e))}
  }finally{
   if(alive.current)setLoading(false)
  }
 },[])

 useEffect(()=>{
  alive.current=true
  void load()
  const onRefresh=()=>{void load(true)}
  window.addEventListener('ccb-refresh',onRefresh)
  return ()=>{alive.current=false;window.removeEventListener('ccb-refresh',onRefresh);if(pollRef.current)window.clearTimeout(pollRef.current)}
 },[load])

 // 安装后轮询 deps_status 回读；最多约 30 秒，不伪造成功
 const pollAfterRepair=useCallback(()=>{
  if(pollRef.current)window.clearTimeout(pollRef.current)
  const started=Date.now()
  const step=async()=>{
   if(!alive.current)return
   try{
    const v=await invoke<DepsStatus>('deps_status')
    if(!alive.current)return
    if(v&&typeof v==='object'){
     setStatus(v);setProblem('')
     if(v.ready===true){setNote({level:'ok',text:'依赖已就绪：蜂群 / BTFLy / 运行时均通过自检。'});return}
    }
   }catch{/* 轮询期间读取失败不覆盖已有提示，继续等待 */ }
   if(Date.now()-started>30000){
    setNote({level:'warn',text:'安装程序已启动，但 30 秒内自检尚未显示就绪；请稍后点「刷新」重新检查。'})
    return
   }
   pollRef.current=window.setTimeout(()=>{void step()},1500)
  }
  pollRef.current=window.setTimeout(()=>{void step()},1200)
 },[setStatus])

 async function repair(){
  if(repairing)return
  if(!isTauri()){setNote({level:'warn',text:'当前为浏览器预览环境，无法调用本机安装程序。'});return}
  if(status?.repair_available===false){setNote({level:'warn',text:'未找到可用的安装程序，无法一键安装；请检查安装目录中的安装脚本/安装包后重试。'});return}
  setRepairing(true);setNote(undefined)
  try{
   const v=await invoke<DepsRepairResult>('deps_repair',{dryRun:false})
   if(!v||typeof v!=='object'){
    setNote({level:'warn',text:'后台未返回安装结果（桌面端安装接口尚未就绪）。'})
    return
   }
   if(v.ok===false){
    setNote({level:'bad',text:'启动安装失败：'+(v.error||v.message||'后台返回失败')})
    return
   }
   const installer=v.installer&&typeof v.installer==='object'?pathName(v.installer.path??''):pathName(typeof v.installer==='string'?v.installer:'')
   setNote({
    level:v.launched===false?'warn':'ok',
    text:(v.launched===false?'安装未启动：':'已启动本机安装：')+(v.message||'')+(installer&&!String(v.message||'').includes(installer)?'　安装器 '+installer:'')
   })
   if(v.launched!==false)pollAfterRepair()
   else void load(true)
  }catch(e){
   setNote({level:'bad',text:'调用一键安装失败：'+errText(e)})
  }finally{
   if(alive.current)setRepairing(false)
  }
 }

 const components=Array.isArray(status?.components)?status.components:[]
 const missing=components.filter(c=>c.ok===false)
 const ready=status?.ready===true||(components.length>0&&missing.length===0)
 const installer=status?.installer
 const canRepair=status?.repair_available!==false

 return <section className="deps-env" aria-label="运行环境自检">
  <header>
   <h2>运行环境（蜂群 / BTFLy / 运行时）</h2>
   <div className="deps-env-actions">
    <button type="button" disabled={loading||repairing} onClick={()=>void load()}>{loading?'检查中…':<><RefreshCw/>刷新检查</>}</button>
    {status&&!ready&&<button type="button" className="primary" disabled={repairing||!canRepair} onClick={()=>void repair()}>
     {repairing?'正在启动安装…':<><Wrench/>安装/修复蜂群与 BTFLy</>}
    </button>}
   </div>
  </header>
  <p className="hint">同目录自检：按当前安装目录读取蜂群、BTFLy 与运行时组件是否齐全，不依赖开发机路径；缺项时可一键调用本机安装程序修复（仅本机操作，不上传任何数据）。</p>
  {problem?<p className="deps-env-problem" role="status">{problem}</p>:
   !status&&loading?<p className="hint">正在检查运行环境…</p>:
   status&&<>
    <div className="deps-env-state">
     <span className={'deps-env-badge '+(ready?'ok':'missing')} data-deps-ready={ready?'true':'false'}>{ready?'已就绪':'缺项'}</span>
     {status.message&&<span className="deps-env-message">{status.message}</span>}
     {status.root&&<span className="deps-env-root">根目录 <b>{pathName(status.root)}</b></span>}
    </div>
    {components.length>0?<ul className="deps-env-list">
     {components.map((c,i)=>{
      const ok=c.ok!==false
      return <li key={c.id||c.label||i} className={ok?'ok':'missing'} data-deps-component={c.id||''}>
       <div className="deps-env-item-head"><b>{c.label||c.id||'组件'}</b><span className={'deps-env-chip '+(ok?'ok':'missing')}>{ok?'齐全':'缺失'}</span></div>
       {c.path&&<small>位置 {pathName(c.path)}</small>}
       {!ok&&c.missing&&<small className="deps-env-missing">缺项：{c.missing}</small>}
       {!ok&&c.hint&&<small className="deps-env-hint">建议：{c.hint}</small>}
      </li>
     })}
    </ul>:<p className="hint">后端未返回组件明细。</p>}
    {!ready&&<div className="deps-env-installer">
     {installer&&installer.found===false&&<p className="hint">未找到安装程序{installer.path?`（检查位置：${pathName(installer.path)}）`:''}；可先按缺项提示补齐或重新运行安装包。</p>}
     {installer&&installer.found===true&&installer.path&&<p className="hint">安装程序：{pathName(installer.path)}{installer.source?`（来源：${installer.source}）`:''}</p>}
     {status.repair_available===false&&<p className="hint">当前未检测到可用的安装程序，一键修复不可用。</p>}
    </div>}
   </>}
  {note&&<p className={'deps-env-note level-'+note.level} role="status">{note.text}</p>}
  {status&&<p className="hint deps-env-time">最近检查：{status.ok===false?'后台返回异常':'已完成'}（{time(Date.now())}）</p>}
 </section>
}
