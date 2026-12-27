import {useState} from 'react'
import {ChevronDown,ChevronRight} from 'lucide-react'
import {api,time,type Task} from './archive'

type Item={
 revision:number;label:string;filename:string;sha256:string;path:string;saved_ms:number
 kind:'tool-report'|'receipt'|'unclassified'|'review';official_ms?:number
}
type Page={items:Item[];next:number|null}

export function Evidence({task}:{task:Task}){
 const [expanded,show]=useState(false)
 const [page,set]=useState<Page>()
 const [fetching,lock]=useState(false)
 const [error,warn]=useState('')
 async function load(before:number){
   lock(true);warn('')
   try{
     const data=await api<Page>('evidence',task.contest,task.task,String(before))
     if(!before&&data.items[0]?.revision!==task.evidence_revision)throw Error('核对记录已更新，请刷新题目。')
     set(previous=>({items:before?[...(previous?.items??[]),...data.items]:data.items,next:data.next}))
   }catch(e){warn(String(e))}
   finally{lock(false)}
 }
 return <div className="evidence">
   <button className="plain" aria-expanded={expanded} onClick={()=>{
     if(!expanded&&!page&&!fetching)void load(0)
     show(!expanded)
   }}>{expanded?<ChevronDown/>:<ChevronRight/>}核对记录　·　工具自报 {task.tool_report_count} 条</button>
   {expanded&&<>
     <p className="hint">按入档顺序排列。工具自报与人工复核均不计作回执。凭证来源和时间由队员登记，时间按本机时区显示。</p>
     {page?.items.map(r=><details key={r.revision}>
       <summary>{r.label}<small>r{r.revision}　入档 {time(r.saved_ms)}</small></summary>
       {r.kind==='receipt'&&<p>凭证时间　{r.official_ms?<time dateTime={new Date(r.official_ms).toISOString()} title={new Date(r.official_ms).toISOString()}>{time(r.official_ms)}.{String(r.official_ms%1000).padStart(3,'0')}</time>:'未登记'}</p>}
       <p>原件　{r.filename}</p>
       <p className="path">{r.path}</p>
       <small>SHA-256　{r.sha256}</small>
     </details>)}
     {fetching&&<p role="status">读取中…</p>}
     {error&&<p role="alert">{error}</p>}
     {!fetching&&(page?.next!=null||error)&&<button onClick={()=>void load(page?.next??0)}>{error?'重新读取':'加载更早核对记录'}</button>}
   </>}
 </div>
}
