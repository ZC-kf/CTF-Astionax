import {useCallback,useEffect,useRef,useState} from 'react'
import {api,time} from './archive'
import './sandbox-center.css'

// 双沙箱中心：展示蜂群 / BTFLy 两套 Docker 沙箱镜像的就绪状态，并按需构建缺失镜像。
// 后端契约：sandbox-status => {ok,docker:{available,version,error?},swarm:{ready,image,image_present,
// sandbox_layer,detail},btfly:{ready,images:[{name,present}],missing,detail},all_ready,checked_ms}；
// sandbox-prepare(target) => {ok,target,already_ready,built,skipped,steps,log_tail,error?,message?,status}。

export type SandboxImage={name:string;present:boolean}
export type SandboxDocker={available:boolean;version?:string|null;error?:string|null}
export type SandboxSwarm={ready:boolean;image:string;image_present:boolean;sandbox_layer?:string;detail?:string}
export type SandboxBtfly={ready:boolean;images:SandboxImage[];missing:string[];detail?:string}
export type SandboxStatus={
 ok?:boolean;docker:SandboxDocker;swarm:SandboxSwarm;btfly:SandboxBtfly;all_ready:boolean;checked_ms?:number;
}
export type SandboxStep={
 target?:string;label?:string;images?:string[];ok?:boolean;exit?:number|null;timed_out?:boolean;seconds?:number;error?:string;
}
export type SandboxPrepareResult={
 ok:boolean;target?:string;already_ready?:boolean;built?:string[];skipped?:string[];
 steps?:SandboxStep[];log_tail?:string;error?:string|null;message?:string;status?:SandboxStatus;
}

type Target='swarm'|'btfly'|'all'
type NoteLevel='ok'|'bad'

const SWARM_FALLBACK_IMAGE='ctf-sandbox:latest'
const BTFLY_FALLBACK_IMAGES=[
 'ctf-agent-pi-base:0.1.0',
 'ctf-agent-pi-web:0.1.0',
 'ctf-agent-pi-crypto:0.1.0',
 'ctf-agent-pi-pwn:0.1.0',
 'ctf-agent-pi-reverse:0.1.0',
 'ctf-agent-pi-forensics:0.1.0',
 'ctf-agent-pi-misc:0.1.0',
]
const TARGET_LABEL:Record<Target,string>={swarm:'蜂群沙箱',btfly:'BTFLy 沙箱',all:'全部缺失镜像'}
const SANDBOX_FACTS=['每题临时容器','只挂载题目工作区','用完销毁','宿主网关 host.docker.internal']

const errText=(e:unknown)=>e instanceof Error?e.message:String(e??'未知错误')

function StateBadge({known,ready,dockerOk,loading}:{known:boolean;ready:boolean;dockerOk:boolean;loading:boolean}){
 if(!known)return <span className="sandbox-badge dim">{loading?'检查中':'未知'}</span>
 if(!dockerOk)return <span className="sandbox-badge bad">Docker 不可用</span>
 return <span className={'sandbox-badge '+(ready?'ok':'warn')}>{ready?'已就绪':'缺少镜像'}</span>
}

function Facts(){
 return <div className="sandbox-facts" aria-label="沙箱隔离说明">
  {SANDBOX_FACTS.map(f=><span key={f}>{f}</span>)}
 </div>
}

export function SandboxCenter({disabled=false}:{disabled?:boolean}){
 const [status,setStatus]=useState<SandboxStatus>()
 const [loadError,setLoadError]=useState('')
 const [loading,setLoading]=useState(false)
 const [busy,setBusy]=useState<Target|''>('')
 const [result,setResult]=useState<SandboxPrepareResult>()
 const [failure,setFailure]=useState('')
 const alive=useRef(true)

 const load=useCallback(async(silent=false)=>{
  if(!alive.current)return
  if(!silent)setLoading(true)
  try{
   const v=await api<SandboxStatus>('sandbox-status')
   if(!alive.current)return
   if(!v||typeof v!=='object'){setLoadError('后台未返回沙箱状态');return}
   setStatus(v);setLoadError('')
  }catch(e){
   if(alive.current)setLoadError(errText(e))
  }finally{
   if(alive.current)setLoading(false)
  }
 },[])

 useEffect(()=>{
  alive.current=true
  void load()
  return ()=>{alive.current=false}
 },[load])

 async function prepare(target:Target){
  if(disabled||busy)return
  setBusy(target);setFailure('');setResult(undefined)
  try{
   const r=await api<SandboxPrepareResult>('sandbox-prepare',target)
   if(!alive.current)return
   if(!r||typeof r!=='object'){setFailure('后台未返回构建结果');return}
   setResult(r)
   if(r.status)setStatus(r.status)
   else void load(true)
  }catch(e){
   if(alive.current)setFailure(errText(e))
  }finally{
   if(alive.current)setBusy('')
  }
 }

 const known=!!status
 const docker=status?.docker
 const dockerAvailable=docker?.available===true
 const dockerError=String(docker?.error||'')
 let dockerState='等待检查'
 let dockerReason=''
 if(status){
  if(dockerAvailable){
   dockerState=`已连接${docker?.version?` · 版本 ${docker.version}`:''}`
  }else{
   dockerState=/未安装|未找到/.test(dockerError)?'未安装':'未启动'
   dockerReason=dockerError
  }
 }
 const swarm=status?.swarm
 const swarmImage=swarm?.image||SWARM_FALLBACK_IMAGE
 const swarmReady=swarm?.ready===true
 const swarmPresent=swarm?.image_present===true
 const btfly=status?.btfly
 const btflyImages:SandboxImage[]=btfly?.images&&btfly.images.length?btfly.images:BTFLY_FALLBACK_IMAGES.map(name=>({name,present:false}))
 const btflyReady=btfly?.ready===true
 const presentBtfly=btflyImages.filter(i=>i.present).length
 const allReady=status?.all_ready===true
 const anyBusy=busy!==''
 const actionsDisabled=disabled||anyBusy
 const pendingText=(loading&&!known)?'正在检查 Docker 与镜像…':'等待检查结果'

 let resultNote:{level:NoteLevel;text:string}|undefined
 if(result){
  resultNote=result.ok
   ?{level:'ok',text:result.already_ready?'目标镜像已齐备，无需构建。':(result.message||'构建完成，沙箱已就绪。')}
   :{level:'bad',text:'构建未完成：'+(result.error||result.message||'后台返回失败')}
 }

 return <section className={'sandbox-center'+(anyBusy?' is-busy':'')} aria-label="双沙箱中心" aria-busy={anyBusy}>
  <header className="sandbox-head">
   <div className="sandbox-head-title">
    <h2>双沙箱中心</h2>
    <p className="sandbox-sub">蜂群与 BTFLy 的解题都在独立 Docker 沙箱容器中运行，与宿主机环境隔离。</p>
   </div>
   <div className="sandbox-head-actions">
    <button type="button" onClick={()=>void load()} disabled={disabled||anyBusy||loading}>{loading?'检查中…':'重新检查'}</button>
    {known&&dockerAvailable&&!allReady&&<button type="button" className="primary" onClick={()=>void prepare('all')} disabled={actionsDisabled}>{busy==='all'?'构建中…':'准备全部缺失镜像'}</button>}
   </div>
  </header>

  <div className={'sandbox-docker '+(known?(dockerAvailable?'ok':'bad'):'')}>
   <span className="sandbox-docker-dot" aria-hidden="true"/>
   <b>Docker</b>
   <span className="sandbox-docker-state">{dockerState}</span>
   {dockerReason&&<span className="sandbox-docker-reason" title={dockerReason}>{dockerReason}</span>}
   {status?.checked_ms?<span className="sandbox-checked">检查于 {time(status.checked_ms)}</span>:null}
  </div>

  {loadError&&<p role="alert" className="sandbox-alert">读取沙箱状态失败：{loadError}</p>}

  <div className="sandbox-cards">
   <article className={'sandbox-card '+(known?(swarmReady?'ready':'missing'):'')} aria-label="蜂群沙箱">
    <div className="sandbox-card-head">
     <h3>蜂群沙箱</h3>
     <span className="sandbox-layer">Docker</span>
     <StateBadge known={known} ready={swarmReady} dockerOk={dockerAvailable} loading={loading}/>
    </div>
    <div className="sandbox-chips">
     <span className={'sandbox-chip '+(known?(swarmPresent?'ok':'missing'):'dim')}
      title={swarmPresent?'镜像已存在':'镜像未构建'}
      aria-label={swarmImage+(swarmPresent?'：已存在':'：未构建')}>{swarmImage}</span>
    </div>
    <p className="sandbox-detail">{swarm?.detail||pendingText}</p>
    <Facts/>
    <div className="sandbox-card-foot">
     <span className="sandbox-count">{known?`镜像 ${swarmPresent?1:0} / 1 已存在`:'等待检查'}</span>
     {known&&dockerAvailable&&!swarmReady&&<button type="button" onClick={()=>void prepare('swarm')} disabled={actionsDisabled}>{busy==='swarm'?'构建中…':'构建缺失镜像'}</button>}
     {known&&!dockerAvailable&&<span className="sandbox-foot-hint">请先启动 Docker Desktop</span>}
    </div>
   </article>

   <article className={'sandbox-card '+(known?(btflyReady?'ready':'missing'):'')} aria-label="BTFLy 沙箱">
    <div className="sandbox-card-head">
     <h3>BTFLy 沙箱</h3>
     <span className="sandbox-layer">Docker</span>
     <span className="sandbox-layer">按题型 7 镜像</span>
     <StateBadge known={known} ready={btflyReady} dockerOk={dockerAvailable} loading={loading}/>
    </div>
    <div className="sandbox-chips">
     {btflyImages.map(img=><span key={img.name}
      className={'sandbox-chip '+(known?(img.present?'ok':'missing'):'dim')}
      title={img.present?'镜像已存在':'镜像未构建'}
      aria-label={img.name+(img.present?'：已存在':'：未构建')}>{img.name}</span>)}
    </div>
    <p className="sandbox-detail">{btfly?.detail||pendingText}</p>
    <Facts/>
    <div className="sandbox-card-foot">
     <span className="sandbox-count">{known?`镜像 ${presentBtfly} / ${btflyImages.length} 已存在`:'等待检查'}</span>
     {known&&dockerAvailable&&!btflyReady&&<button type="button" onClick={()=>void prepare('btfly')} disabled={actionsDisabled}>{busy==='btfly'?'构建中…':'构建缺失镜像'}</button>}
     {known&&!dockerAvailable&&<span className="sandbox-foot-hint">请先启动 Docker Desktop</span>}
    </div>
   </article>
  </div>

  {busy&&<p className="sandbox-busy" role="status">正在构建 {TARGET_LABEL[busy]}，首次构建需下载依赖，可能持续数分钟；请保持 Docker Desktop 运行。</p>}
  {failure&&<p role="alert" className="sandbox-alert">构建请求失败：{failure}</p>}
  {resultNote&&<div className={'sandbox-result '+resultNote.level} role={resultNote.level==='bad'?'alert':'status'}>
   <p className="sandbox-result-text">{resultNote.text}</p>
   {result?.steps&&result.steps.length>0&&<ul className="sandbox-steps">
    {result.steps.map((s,i)=><li key={i} className={s.ok?'ok':'bad'} title={s.error||undefined}>
     <span className="sandbox-step-name">{s.label||(s.images&&s.images.join('、'))||'构建步骤'}</span>
     <span className="sandbox-step-state">{s.timed_out?'超时':s.ok?'成功':'失败'}{typeof s.seconds==='number'?` · ${s.seconds}s`:''}</span>
    </li>)}
   </ul>}
   {result?.log_tail&&<pre className="sandbox-log" aria-label="构建日志尾部">{result.log_tail}</pre>}
  </div>}
 </section>
}
