import {useEffect,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'

type Trace={task:string;model:string;age_s:number;lines?:number;step?:number|null;last_type?:string|null;tool?:string|null}
type Active={task:string;latest_age_s:number;models:Trace[]}
type Plan={phase?:string;stage_label?:string;reason?:string;swarm_tasks_count?:number;human_tasks_count?:number;candidate_queue_count?:number}
type Platform={total?:number;solved?:number;solved_by_me?:number;unsolved?:string[];solved_titles?:string[];online_unsolved?:string[];offline_unsolved?:string[];scene_running?:string[];recent_solved?:{title:string;solved_ms?:number|null;by_me?:boolean;blood?:string|null}[]}
type Live={ok?:boolean;plan?:Plan;active?:Active[];traces?:Trace[];platform?:Platform;error?:string}

function ageText(s:number){
 if(s<3)return '刚刚'
 if(s<60)return `${Math.round(s)} 秒前`
 return `${Math.round(s/60)} 分钟前`
}
function actionText(t:Trace){
 if(t.last_type==='tool_call')return `调用 ${t.tool||'工具'}`
 if(t.last_type==='tool_result')return `返回 ${t.tool||'结果'}`
 if(t.last_type==='bump')return '协调提示'
 return t.last_type||'—'
}
function norm(s:string){return s.replace(/_/g,' ').replace(/\s+/g,' ').trim().toLowerCase()}

export function SwarmLiveCard({solved,total}:{solved?:number;total?:number}){
 const [live,setLive]=useState<Live|null>(null)
 const [err,setErr]=useState('')
 useEffect(()=>{
  let alive=true
  const load=async()=>{
   try{
    const r=await invoke<Live>('swarm_live_status')
    if(alive){setLive(r);setErr('')}
   }catch(e){
    if(alive)setErr(String(e))
   }
  }
  void load()
  const timer=setInterval(()=>{void load()},2500)
  return ()=>{alive=false;clearInterval(timer)}
 },[])
 const plan=live?.plan??{}
 const platform=live?.platform??{}
 const active=live?.active??[]
 const solvedSet=new Set((platform.solved_titles??[]).map(norm))
 const activeOpen=active.filter(a=>!solvedSet.has(norm(a.task)))
 const activeClosing=active.filter(a=>solvedSet.has(norm(a.task)))
 const solvedCount=platform.solved??solved??0
 const totalCount=platform.total??total
 const onlineUnsolved=platform.online_unsolved??[]
 const offlineUnsolved=platform.offline_unsolved??[]
 const unsolved=platform.unsolved??[]
 const box={border:'1px solid rgba(255,255,255,0.10)',borderRadius:10,padding:'10px 12px',background:'rgba(255,255,255,0.02)'}
 const chip={display:'inline-block',border:'1px solid rgba(255,255,255,0.12)',borderRadius:999,padding:'2px 8px',fontSize:12,whiteSpace:'nowrap' as const}
 return <section style={{border:'1px solid rgba(255,255,255,0.12)',borderRadius:14,padding:'14px 16px',marginTop:14}} aria-label="蜂群解题实况">
  <div style={{display:'flex',alignItems:'center',gap:8,flexWrap:'wrap'}}>
   <h2 style={{margin:0,fontSize:16}}>蜂群解题实况</h2>
   <span style={chip}>每 2.5 秒刷新</span>
   {typeof totalCount==='number'&&<span style={chip}>平台已解 {solvedCount} / {totalCount} 题</span>}
   {typeof unsolved.length==='number'&&<span style={chip}>未解 {unsolved.length} 题</span>}
   {plan.stage_label&&<span style={chip}>{plan.stage_label}</span>}
   {!!plan.candidate_queue_count&&<span style={chip}>候选池 {plan.candidate_queue_count}</span>}
  </div>
  {err&&<p style={{margin:'8px 0 0',color:'#f0a0a0'}}>读取失败：{err}</p>}
  {!err&&unsolved.length>0&&<div style={{marginTop:8,fontSize:13,display:'flex',flexDirection:'column',gap:4}}>
   {onlineUnsolved.length>0&&<div><b>在线未解（{onlineUnsolved.length}）：</b>{onlineUnsolved.join('、')}
    <span style={{opacity:0.7}}>　在线题环境在平台“赛题→场景管理”启停；蜂群久攻不下时到「人工解题」接管。</span></div>}
   {offlineUnsolved.length>0&&<div><b>离线未解（{offlineUnsolved.length}）：</b>{offlineUnsolved.join('、')}</div>}
  </div>}
  {!err&&activeOpen.length===0&&<p style={{margin:'8px 0 0',opacity:0.72}}>暂无未解题的活跃 trace。{activeClosing.length?` ${activeClosing.length} 个已解题仍在收尾。`:''}</p>}
  {activeOpen.length>0&&<div style={{display:'flex',flexDirection:'column',gap:8,marginTop:10}}>
   {activeOpen.map(a=>{
    const isOnline=onlineUnsolved.some(t=>norm(t)===norm(a.task))
    return <div key={a.task} style={box}>
     <div style={{display:'flex',gap:8,alignItems:'baseline',flexWrap:'wrap'}}>
      <b>正在解：{a.task.replace(/_/g,' ')}</b>
      {isOnline&&<span style={chip}>在线题</span>}
      <span style={{opacity:0.75}}>{a.models.length} 路模型 · 最近 {ageText(a.latest_age_s)}</span>
     </div>
     <div style={{display:'flex',gap:6,flexWrap:'wrap',marginTop:6}}>
      {a.models.map(m=><span key={m.model} style={chip}>
       {m.model} · step {m.step??'—'} · {actionText(m)} · {ageText(m.age_s)}
      </span>)}
     </div>
    </div>
   })}
  </div>}
  {!err&&(platform.solved_titles?.length??0)>0&&<div style={{marginTop:10}}>
   <div style={{opacity:0.75,fontSize:12,marginBottom:4}}>平台已确认解出（{platform.solved_titles!.length}）</div>
   <div style={{display:'flex',gap:6,flexWrap:'wrap'}}>
    {platform.solved_titles!.map(t=><span key={t} style={chip}>{t}</span>)}
   </div>
   <div style={{opacity:0.55,fontSize:12,marginTop:4}}>这些题若未在本机账本留 flag，需在平台提交记录或队员处核对；蜂群新解出的题会自动提交并记入上方“已解出 FLAG”。</div>
  </div>}
  {activeClosing.length>0&&<p style={{margin:'8px 0 0',opacity:0.65,fontSize:12}}>已解题收尾中：{activeClosing.map(a=>a.task.replace(/_/g,' ')).join('、')}</p>}
  {plan.reason&&<p style={{margin:'8px 0 0',opacity:0.65,fontSize:12}}>{plan.reason}</p>}
 </section>
}
