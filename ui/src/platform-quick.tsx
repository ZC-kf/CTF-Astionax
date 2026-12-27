import {useCallback,useEffect,useRef,useState} from 'react'
import {CheckCircle2,Globe,RefreshCw,ShieldAlert} from 'lucide-react'
import {api,time,type PlatformStatus} from './archive'

// ---------- 第 37 条（用户第 13 条）：总览运行总控 · 平台连接检测与快速设置 ----------
// 读取 platform-status / platform-info 的真实结果；未配置或未连通时显示明显错误态，可在此填写平台地址并保存/自检。
// 三层取题保底：1 官方 API 直读；2 平台桥 / 本机浏览器会话；3 内嵌登录 / 手动兜底。
type PlatformConfigMini={kind?:string;kind_label?:string;base_url?:string;has_token?:boolean;auto_sync?:boolean;}
type PlatformInfoMini={
 ok?:boolean;error?:string;config?:PlatformConfigMini|null;has_token?:boolean;sync_running?:boolean;
 last_run?:{ok?:boolean;at_ms?:number|null;finished_ms?:number|null;elapsed_ms?:number|null;error?:string|null;fetched?:number|null;[k:string]:unknown}|null;
 tasks?:unknown[];counts?:{challenges?:number;solved?:number;files?:number;bytes?:number};
}
type CheckResult={ok?:boolean;status?:string;checked_ms?:number;checks?:{id?:string;label?:string;ok?:boolean|null;detail?:string;required?:boolean}[];
 missing?:string[];message?:string;error?:string;gate?:{status?:string;message?:string;missing?:string[];checks?:{id?:string;label?:string;ok?:boolean|null;detail?:string}[]}}
type SyncResult={ok?:boolean;fetched?:number;created?:number;updated?:number;files_downloaded?:number;files_skipped?:number;solved?:number;errors?:{id?:string|number;error?:string}[];error?:string;message?:string}
type SaveResult={ok?:boolean;error?:string;message?:string;token_saved?:boolean;config?:PlatformConfigMini|null;gate?:{status?:string}}

const errText=(e:unknown)=>e instanceof Error?e.message:String(e??'未知错误')

export function PlatformQuickCard({contestId,disabled=false,notify,reload,onOpenPlatform}:{
 contestId:string;disabled?:boolean;notify:(m:string)=>void;reload?:()=>Promise<void>|void;onOpenPlatform:()=>void
}){
 const [status,setStatus]=useState<PlatformStatus>()
 const [info,setInfo]=useState<PlatformInfoMini>()
 const [problem,setProblem]=useState('')
 const [loading,setLoading]=useState(false)
 const [addr,setAddr]=useState('')
 const [token,setToken]=useState('')
 const [saving,setSaving]=useState(false)
 const [checking,setChecking]=useState(false)
 const [saveErr,setSaveErr]=useState('')
 const [result,setResult]=useState<{kind:'check'|'sync'|'save';ok:boolean;text:string;at:number}>()
 const alive=useRef(true)
 const addrPrefilled=useRef(false)

 const load=useCallback(async(silent=false)=>{
  if(!contestId)return
  if(!silent)setLoading(true)
  try{
   const payload=JSON.stringify({contest:contestId})
   const [st,inf]=await Promise.all([
    api<PlatformStatus>('platform-status',payload).catch(e=>{throw e}),
    api<PlatformInfoMini>('platform-info',payload).catch(()=>null),
   ])
   if(!alive.current)return
   if(!st||typeof st!=='object'||st.ok===false){
    setProblem(st?.error||'平台状态读取失败');setStatus(undefined)
   }else{
    setStatus(st);setProblem('')
   }
   if(inf&&typeof inf==='object')setInfo(inf)
  }catch(e){
   if(alive.current)setProblem(errText(e))
  }finally{
   if(alive.current)setLoading(false)
  }
 },[contestId])

 useEffect(()=>{
  alive.current=true
  addrPrefilled.current=false
  setStatus(undefined);setInfo(undefined);setProblem('');setAddr('');setToken('');setResult(undefined);setSaveErr('')
  void load()
  const onRefresh=()=>{void load(true)}
  window.addEventListener('ccb-refresh',onRefresh)
  return ()=>{alive.current=false;window.removeEventListener('ccb-refresh',onRefresh)}
 },[contestId,load])

 // 已保存平台地址回填（不写死任何地址）
 useEffect(()=>{
  if(addrPrefilled.current)return
  const saved=typeof info?.config?.base_url==='string'?info.config.base_url.trim():''
  if(saved){addrPrefilled.current=true;setAddr(prev=>prev||saved)}
 },[info])

 // 自动同步开启时每 8 秒轻量刷新状态
 useEffect(()=>{
  if(disabled||!contestId||status?.auto_sync!==true)return
  const timer=window.setInterval(()=>{void load(true)},8000)
  return ()=>window.clearInterval(timer)
 },[disabled,contestId,status?.auto_sync,load])

 const configured=status?.configured===true||status?.kind==='ctfd'||status?.kind==='chunqiu'
 const paused=status?.paused===true
 const gateOk=status?.gate?.status==='ok'
 const connected=status?.connected===true||gateOk
 const hasToken=status?.has_token===true||info?.has_token===true||info?.config?.has_token===true
 const kindLabel=status?.kind_label||info?.config?.kind_label||(status?.kind==='ctfd'?'CTFd':status?.kind==='chunqiu'?'春秋网页':info?.config?.kind==='ctfd'?'CTFd':'未配置')
 const gateMissing=(status?.gate?.missing??[]).filter(Boolean)
 const lastErr=status?.last_error||problem||''
 const lastRun=info?.last_run
 const layer1=!configured?'未配置':gateOk&&!paused?'官方 API 直读可用':paused?'已暂停':'未通过自检（待核验）'
 const layer2=connected?'备用待命':'备用待命（官方接口不可用时按需使用）'
 const layer3='兜底：内嵌登录或手动导入题面'

 async function saveAndConnect(){
  if(disabled||saving)return
  const base=addr.trim()
  if(!base){setSaveErr('请先填写平台地址（例如 http://127.0.0.1:8099）。');return}
  if(!/^https?:\/\//i.test(base)){setSaveErr('平台地址需以 http:// 或 https:// 开头。');return}
  setSaveErr('');setSaving(true)
  try{
   const payload:Record<string,unknown>={kind:'ctfd',base_url:base,auto_sync:true,sync_interval_ms:2000,apply_swarm:true,contest:contestId}
   const tok=token.trim()
   if(tok)payload.token=tok
   const sv=await api<SaveResult>('platform-save',JSON.stringify(payload))
   if(!sv||typeof sv!=='object')throw new Error('后台未返回保存结果')
   if(sv.ok===false){
    const msg=sv.error||sv.message||'平台配置保存失败'
    setSaveErr(msg);setResult({kind:'save',ok:false,text:'保存失败：'+msg,at:Date.now()});notify('平台配置保存失败：'+msg)
    return
   }
   setToken('')
   let checkMsg=''
   try{
    const cr=await api<CheckResult>('platform-check',JSON.stringify({contest:contestId}))
    if(cr&&typeof cr==='object'){
     checkMsg=cr.ok===false?('；连通性自检未通过：'+(cr.message||cr.error||'请检查平台地址与令牌')):('；连通性自检：'+(cr.status==='ok'?'已连通':cr.message||'已完成'))
    }
   }catch(e){checkMsg='；连通性自检失败：'+errText(e)}
   setResult({kind:'save',ok:true,text:'平台配置已保存'+checkMsg,at:Date.now()})
   notify('平台配置已保存'+checkMsg)
   await load(true)
   try{await reload?.()}catch{/* 档案刷新失败不覆盖已保存结果 */}
  }catch(e){
   const msg=errText(e)
   setSaveErr(msg);setResult({kind:'save',ok:false,text:'保存失败：'+msg,at:Date.now()});notify('平台配置保存失败：'+msg)
  }finally{
   if(alive.current)setSaving(false)
  }
 }

 async function verifyFetch(){
  if(disabled||checking)return
  if(!configured){
   const msg='平台尚未配置：请先填写平台地址并保存，或前往「平台连接器设置」。'
   setResult({kind:'check',ok:false,text:msg,at:Date.now()});notify(msg);return
  }
  setChecking(true);setSaveErr('')
  try{
   const cr=await api<CheckResult>('platform-check',JSON.stringify({contest:contestId}))
   if(!cr||typeof cr!=='object')throw new Error('后台未返回自检结果')
   const missing=(cr.missing??cr.gate?.missing??[]).filter(Boolean)
   if(cr.ok===false||(cr.status&&cr.status!=='ok')){
    const why=cr.message||cr.error||(missing.length?'缺少：'+missing.join('、'):'连通性自检未通过')
    setResult({kind:'check',ok:false,text:'核验未通过：'+why,at:Date.now()})
    notify('平台核验未通过：'+why)
    await load(true)
    return
   }
   let syncMsg=''
   let syncOk=true
   try{
    const sr=await api<SyncResult>('platform-sync',JSON.stringify({contest:contestId,include_files:false,mark_solved:true}))
    if(sr&&typeof sr==='object'){
     const errs=Array.isArray(sr.errors)?sr.errors.length:0
     syncOk=sr.ok!==false
     syncMsg=`抓取核验${syncOk?'完成':'未完全成功'}：读取 ${sr.fetched??0} 题 · 新增 ${sr.created??0} · 更新 ${sr.updated??0} · 已解 ${sr.solved??0}${errs?` · 错误 ${errs} 项`:''}${sr.error?`（${sr.error}）`:''}`
    }else{syncOk=false;syncMsg='抓取核验未返回结果'}
   }catch(e){
    syncOk=false;syncMsg='抓取核验失败：'+errText(e)
   }
   const text=(cr.status==='ok'?'连通性自检通过；':'连通性自检：'+(cr.message||'已完成')+'；')+syncMsg
   setResult({kind:'sync',ok:syncOk,text,at:Date.now()})
   notify(text)
   await load(true)
   try{await reload?.()}catch{/* 档案刷新失败不覆盖结果 */}
  }catch(e){
   const msg='核验抓取失败：'+errText(e)
   setResult({kind:'check',ok:false,text:msg,at:Date.now()});notify(msg)
  }finally{
   if(alive.current)setChecking(false)
  }
 }

 const statusTone=problem||(!configured)?'bad':paused||!gateOk?'warn':'ok'
 const badgeText=problem?'检测失败':!configured?'未连接':paused?'已暂停':gateOk?'已连通':'待自检'

 return <section className="platform-quick" aria-label="平台连接检测">
  <header>
   <h2>平台连接检测</h2>
   <div className="platform-quick-actions">
    <button type="button" disabled={loading||saving||checking} onClick={()=>void load()}>{loading?<><RefreshCw className="pq-spin"/>读取中…</>:'刷新状态'}</button>
    <button type="button" disabled={disabled||checking||saving} onClick={()=>void verifyFetch()}>{checking?<><RefreshCw className="pq-spin"/>核验中…</>:'核验抓取'}</button>
    <button type="button" className="plain" onClick={onOpenPlatform}><Globe/>去平台连接器设置</button>
   </div>
  </header>
  <p className="hint">平台连接用于自动取题、同步已解与血位；连接信息保存在本机，不写死平台地址。</p>
  <div className={'platform-quick-state tone-'+statusTone} role="status" data-platform-connected={configured&&gateOk?(paused?'paused':'true'):'false'}>
   {statusTone==='bad'?<ShieldAlert/>:statusTone==='ok'?<CheckCircle2/>:<ShieldAlert/>}
   <b>{badgeText}</b>
   <span>平台类型：{kindLabel}</span>
   <span>自动同步：{status?.auto_sync===true?(paused?'已暂停':'已开启'):'未开启'}</span>
   <span>令牌：{hasToken?'已保存（不回显）':'未保存'}</span>
   {lastErr&&<span className="pq-err">原因：{lastErr}</span>}
  </div>
  {problem&&<p className="platform-quick-problem" role="alert">平台状态读取失败：{problem}；请在下方填写平台地址保存，或前往「平台连接器设置」。</p>}
  <div className="platform-quick-layers">
   <h3>三层取题保底</h3>
   <ol>
    <li data-layer="1"><b>官方 API 直读</b><span className={layer1.includes('可用')?'pq-ok':layer1==='未配置'?'pq-bad':''}>{layer1}</span></li>
    <li data-layer="2"><b>平台桥 / 本机浏览器会话</b><span>{layer2}</span></li>
    <li data-layer="3"><b>内嵌登录 / 手动兜底</b><span>{layer3}</span></li>
   </ol>
  </div>
  <div className="platform-quick-meta">
   <span>最近成功 <b>{status?.last_ok_ms?time(status.last_ok_ms):'暂无'}</b></span>
   <span>最近同步 <b>{status?.last_sync_ms?time(status.last_sync_ms):'暂无'}</b></span>
   <span>最近核验 <b>{status?.last_check_ms?time(status.last_check_ms):'暂无'}</b></span>
   {status?.revision!=null&&<span>配置修订 <b>r{status.revision}</b></span>}
  </div>
  {gateMissing.length>0&&<p className="platform-quick-missing" role="alert">自检缺项：{gateMissing.join('、')}</p>}
  {(lastRun||info?.counts)&&<p className="hint platform-quick-last">最近抓取：{lastRun?`${lastRun.ok===false?'失败':'成功'}${lastRun.at_ms?' · '+time(lastRun.at_ms):''}${lastRun.error?` · ${lastRun.error}`:''}`:'暂无记录'}{info?.counts?`　平台题单 ${info.counts.challenges??0} 题 · 已解 ${info.counts.solved??0}`:''}{info?.tasks?` · 已同步 ${info.tasks.length} 题`:''}</p>}
  {(!configured||problem)&&<div className="platform-quick-setup">
   <h3>快速设置平台地址</h3>
   <p className="hint">在这里填写平台地址（CTFd 地址，例如 http://127.0.0.1:8099），保存后自动执行连通性自检；令牌只需在尚未保存时填写。</p>
   <label>平台地址<input aria-label="平台地址" value={addr} onChange={e=>{setAddr(e.target.value);setSaveErr('')}} disabled={saving||disabled} placeholder="例如 http://127.0.0.1:8099" spellCheck={false}/></label>
   {!hasToken&&<label>平台令牌（API Token）<input aria-label="平台令牌" type="password" value={token} onChange={e=>{setToken(e.target.value);setSaveErr('')}} disabled={saving||disabled} placeholder="仅本机保存，不回显" spellCheck={false} autoComplete="off"/></label>}
   {saveErr&&<p role="alert">{saveErr}</p>}
   <div className="actions">
    <button type="button" className="primary" disabled={saving||disabled} onClick={()=>void saveAndConnect()}>{saving?'正在保存并自检…':'保存并连接'}</button>
    <button type="button" className="plain" onClick={onOpenPlatform}>去平台连接器设置</button>
   </div>
  </div>}
  {result&&<p className={'platform-quick-result '+(result.ok?'ok':'bad')} role="status" data-result-kind={result.kind}>{result.text}</p>}
 </section>
}
