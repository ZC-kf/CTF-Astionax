import {useMemo,useState} from 'react'
import {Copy,Check,Crosshair,ExternalLink,Flag} from 'lucide-react'
import {time} from './archive'
import {writeClipboard} from './clipboard'

export type SolvedEntry={
  id?:string;
  task_id?:string;
  task?:string;
  checkpoint_id?:string;
  title?:string;
  category?:string;
  score?:number|null;
  flag?:string;
  solver?:string;
  source?:string;
  verified?:boolean|null;
  is_duplicate?:boolean|null;
  verified_at?:number|null;
  solved_at?:number|null;
  updated_ms?:number|null;
  submit_url?:string|null;
  [key:string]:unknown;
}

const solverLabel=(e:SolvedEntry)=>{
  const s=(e.solver||e.source||'').toLowerCase()
  if(s==='btfly')return 'BTFLy'
  if(s==='swarm')return '蜂群'
  if(s==='harness')return 'Harness'
  if(s==='manual')return '人工'
  return e.solver||e.source||'未知来源'
}

function Card({entry,onLocate,onCopy}:{entry:SolvedEntry;onLocate?:(e:SolvedEntry)=>void;onCopy:(text:string,label:string)=>void}){
  const flag=String(entry.flag||'')
  const when=entry.verified_at??entry.solved_at??entry.updated_ms??null
  const title=entry.title||entry.task_id||entry.task||entry.checkpoint_id||'未命名题目'
  return <div className="solved-card">
    <div className="solved-card-head">
      <span className="solved-cat">{entry.category||'已解出'}{entry.score!=null?` · ${entry.score} 分`:''}</span>
      <span className="solved-id">{entry.task_id||entry.task||entry.checkpoint_id||''}</span>
      <span className={'solved-verified '+(entry.verified===false?'pending':'')}>{entry.verified===false?'待平台确认':'已验证'}</span>
    </div>
    <b className="solved-name" title={title}>{title}</b>
    <div className="solved-flag-row">
      <code className="solved-flag" title={flag}>{flag||'（无 flag）'}</code>
      {flag&&<button type="button" className="plain solved-icon-btn" title="复制 FLAG" aria-label={'复制 '+title+' 的 FLAG'} onClick={()=>onCopy(flag,title)}><Copy/></button>}
    </div>
    <div className="solved-meta">
      <span>{solverLabel(entry)}{when?` · ${time(when)}`:''}</span>
      <span className="solved-actions">
        {onLocate&&<button type="button" className="plain" title="在题目档案中定位并跳到提交位置" onClick={()=>onLocate(entry)}><Crosshair/>定位</button>}
        {entry.submit_url&&<button type="button" className="plain" title="复制平台提交页地址" onClick={()=>onCopy(String(entry.submit_url),'提交页地址')}><ExternalLink/>提交页</button>}
      </span>
    </div>
  </div>
}

export function SolvedTicker({entries,onLocate}:{entries:SolvedEntry[];onLocate?:(e:SolvedEntry)=>void}){
  const [copied,setCopied]=useState('')
  const list=useMemo(()=>{
    const seen=new Set<string>()
    const out:SolvedEntry[]=[]
    for(const e of entries||[]){
      if(!e||!e.flag)continue
      if(e.verified===false||e.pending===true)continue
      const key=String(e.checkpoint_id||e.task_id||e.task||e.title||'')+'|'+String(e.flag)
      if(seen.has(key))continue
      seen.add(key);out.push(e)
    }
    return out
  },[entries])
  async function copy(text:string,label:string){
    const ok=await writeClipboard(text)
    if(ok){setCopied(label);window.setTimeout(()=>setCopied(''),1600)}
  }
  if(!list.length)return <div className="solved-ticker solved-empty" aria-label="已解出题目流动屏">
    <span className="solved-lead"><Flag/>已解出 FLAG</span>
    <span className="solved-empty-text">暂无已解出题目；平台确认成功后会实时出现在这里</span>
  </div>
  const cards=(clone:boolean)=>list.map((e,i)=><Card key={(clone?'c-':'m-')+(e.checkpoint_id||e.task_id||i)+i} entry={e}
    onLocate={clone?undefined:onLocate} onCopy={clone?()=>{}:copy}/>)
  const loop=list.length>3
 const duration=Math.max(18,Math.min(70,list.length*9))
  return <div className="solved-ticker" aria-label="已解出题目流动屏">
    <div className="solved-lead"><Flag/>已解出 <b>{list.length}</b>{copied&&<span className="solved-copied"><Check/>已复制{copied}</span>}</div>
    <div className="solved-viewport">
      <div className="solved-track" style={loop?{animationDuration:duration+'s'}:{animation:'none'}}>
        <div className="solved-set">{cards(false)}</div>
        {loop&&<div className="solved-set" aria-hidden="true" tabIndex={-1}>{cards(true)}</div>}
      </div>
    </div>
  </div>
}
