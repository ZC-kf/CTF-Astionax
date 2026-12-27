import {useEffect,useRef,useState} from 'react'
import {Search} from 'lucide-react'
import {api,sources,time,type Task} from './archive'
import {Modal} from './forms'
import {LogReader} from './log-reader'
import {writeClipboard} from './clipboard'

type Hit={column:number;rev:number;page:number;line:number;file:string;sha256:string;source:string;run:string|null;time:number;before:string;matched:string;after:string}
type Row=Hit&{task:string;title:string}
type Cursor={rev:number;line:number}
type Batch={items:Hit[];next:Cursor|null;unavailable:number}
type State={query:string;origin:string;scope:Task[];idx:number;cursor:Cursor|null;missing:number;rows:Row[]}
type Props={tasks:Task[];contest:string;saved:(msg:string)=>void;close:()=>void}
type LogPage={text:string;first:number;pages:number;page:number}
type Context={loading?:boolean;error?:string;rows?:{n:number;text:string}[];copied?:string}
const hitKey=(v:Row)=>v.task+'/'+v.rev+'/'+v.line
const hitTime=(ms:number|null|undefined)=>ms?new Date(ms).toLocaleString('zh-CN',{hour12:false}):'—'
function parseTime(value:string){
 if(!value)return null
 const ms=new Date(value).getTime()
 return Number.isFinite(ms)?ms:null
}
function markText(text:string,needle:string){
 if(!needle)return text
 const at=text.toLowerCase().indexOf(needle.toLowerCase())
 if(at<0)return text
 return <>{text.slice(0,at)}<mark>{text.slice(at,at+needle.length)}</mark>{text.slice(at+needle.length)}</>
}

export function LogSearch({tasks,contest,saved,close}:Props){
 const [word,type]=useState(''),[origin,source]=useState(''),[task,limit]=useState('')
 const [fromTime,setFrom]=useState(''),[toTime,setTo]=useState('')
 const [view,show]=useState<State>(),[busy,lock]=useState(false),[error,warn]=useState('')
 const [focus,open]=useState<Row>()
 const [contexts,setContexts]=useState<Record<string,Context>>({})
 const generation=useRef(0)
 useEffect(()=>()=>{generation.current++},[])
 const dirty=view&&view.scope.some(v=>tasks.find(t=>t.task===v.task)?.head!==v.head)
 const ready=!!word.trim()&&!busy
 const start=parseTime(fromTime),end=parseTime(toTime)
 const shown=view?view.rows.filter(v=>(start==null||v.time>=start)&&(end==null||v.time<=end)):[]
 function clear(){show(undefined);warn('');setContexts({})}
 function stop(){generation.current++;lock(false)}
 function resetHits(){stop();clear()}
 async function scan(state:State){
    const ticket=++generation.current
    lock(true);warn('')
    let s=state
    const previous=s.rows.length
    show(s)
    try{
       while(s.idx<s.scope.length&&s.rows.length-previous<40){
         const t=s.scope[s.idx]
         const arg=JSON.stringify({text:s.query,source:s.origin||null,revision:t.revision,head:t.head,cursor:s.cursor})
         const result=await api<Batch>('search-logs',contest,t.task,arg)
         if(ticket!==generation.current)return
         const rows=s.rows.concat(result.items.map(v=>({...v,task:t.task,title:t.title})))
         s={...s,idx:s.idx+(result.next?0:1),cursor:result.next,missing:s.missing+result.unavailable,rows}
         show(s)
       }
    }catch(e){if(ticket===generation.current)warn(String(e))}
    finally{if(ticket===generation.current)lock(false)}
 }
 function begin(){
   if(!ready)return
   const scope=tasks.filter(t=>t.contest===contest&&(!task||t.task===task)&&t.revision>0)
      .sort((a,b)=>(b.last_ms??0)-(a.last_ms??0))
   setContexts({})
   void scan({query:word.trim(),origin,scope,idx:0,cursor:null,missing:0,rows:[]})
 }
 async function expand(v:Row){
   const key=hitKey(v)
   setContexts(c=>{const cur=c[key];if(cur?.rows||cur?.loading)return c;return {...c,[key]:{loading:true}}})
   try{
     const page=await api<LogPage>('log-page',contest,v.task,String(v.rev),String(v.page))
     const lines=page.text.split('\n')
     if(!lines.at(-1))lines.pop()
     const rows=lines.map((text,i)=>({text,n:page.first+i})).filter(r=>r.n>=v.line-2&&r.n<=v.line+2)
     setContexts(c=>({...c,[key]:{rows}}))
   }catch(e){setContexts(c=>({...c,[key]:{error:String(e)}}))}
 }
 async function copyContext(v:Row,rows:{n:number;text:string}[]){
   const key=hitKey(v)
   const ok=await writeClipboard(rows.map(r=>r.text).join('\n'))
   setContexts(c=>({...c,[key]:{...c[key],copied:ok?'已复制上下文':'复制失败，请手动选择文本复制。'}}))
 }
 if(focus)return <LogReader record={focus} contest={contest} task={focus.task} tasks={tasks}
    target={focus} saved={saved} close={()=>open(undefined)}/>
 return <Modal title="搜索日志全文" close={()=>{stop();close()}}>
    <div className="logsearch">
     <form onSubmit={e=>{e.preventDefault();begin()}}>
       <input autoFocus autoComplete="off" aria-label="日志关键词" value={word} maxLength={128} placeholder="输入本场日志关键词" onChange={e=>{resetHits();type(e.target.value)}}/>
       <select aria-label="搜索题号" value={task} onChange={e=>{resetHits();limit(e.target.value)}}>
         <option value="">所有题目</option>
         {tasks.map(t=><option key={t.task} value={t.task}>{t.task} · {t.title}</option>)}
       </select>
       <select aria-label="搜索来源" value={origin} onChange={e=>{resetHits();source(e.target.value)}}>
         <option value="">全部来源</option>
         {['swarm','btfly','note'].map(k=><option key={k} value={k}>{sources[k]}</option>)}
       </select>
       <button className="primary" disabled={!ready}><Search/>搜索</button>
     </form>
     <div className="logfilters">
       <label>起始时间<input type="datetime-local" aria-label="起始时间" value={fromTime} onChange={e=>setFrom(e.target.value)}/></label>
       <label>结束时间<input type="datetime-local" aria-label="结束时间" value={toTime} onChange={e=>setTo(e.target.value)}/></label>
       {(fromTime||toTime)&&<button type="button" onClick={()=>{setFrom('');setTo('')}}>清除时间筛选</button>}
       <small>后端不支持按时间条件搜索，时间范围只过滤当前搜索结果。</small>
     </div>
     <p>仅查本场已入档的蜂群、BTFly 和人工文本。按行匹配，隐藏行和已撤销记录不参与搜索。</p>
     {error&&<p role="alert">{error}</p>}
     {view&&<>
        <div className="searchstatus">
          <span role="status">{busy?'正在查找':view.idx<view.scope.length?'部分结果':'搜索完成'} · {view.rows.length} 行　已查 {view.idx} / {view.scope.length} 题{(start!=null||end!=null)?'　时间筛选后 '+shown.length+' 行':''}</span>
          {busy&&<button onClick={stop}>停止查找</button>}
          {dirty&&<small>档案有更新，重新搜索可查看最新结果。</small>}
        </div>
        {!!view.missing&&<p role="alert">{view.missing} 项原件未能读取。请核对内容摘要、UTF-8 编码和 32 MiB 限制。</p>}
        <div className="hits">
        {shown.map(v=>{
          const key=hitKey(v)
          const ctx=contexts[key]
          return <div className="hitrow" key={key}>
           <button className="hitmain" onClick={()=>{stop();open(v)}}>
             <span><strong>{v.task} · {v.title}</strong>　{sources[v.source]}{v.run?' · '+v.run:''}　r{v.rev} · 第 {v.line} 行</span>
             <code dir="auto">{v.before}<mark>{v.matched}</mark>{v.after}</code>
             <small>{v.file}　{hitTime(v.time)}</small>
           </button>
           <details className="hitctx" onToggle={e=>{if(e.currentTarget.open&&!contexts[key])void expand(v)}}>
             <summary>展开上下文</summary>
             {ctx?.loading&&<small role="status">正在读取上下文…</small>}
             {ctx?.error&&<small role="alert">{ctx.error}</small>}
             {ctx?.rows&&<div className="hitcontext">
               {ctx.rows.map(r=><div key={r.n} className={r.n===v.line?'hitline hitmatch':'hitline'}>
                 <span>{r.n}</span><code dir="auto">{r.n===v.line?markText(r.text,v.matched):r.text}</code>
               </div>)}
               <div className="hitctxactions">
                 <small>第 {ctx.rows[0]?.n}–{ctx.rows.at(-1)?.n} 行，命中行已高亮</small>
                 <button type="button" onClick={()=>void copyContext(v,ctx.rows!)}>复制上下文</button>
                 {ctx.copied&&<small role="status">{ctx.copied}</small>}
               </div>
             </div>}
           </details>
          </div>
        })}
        </div>
        {!busy&&!error&&!shown.length&&view.idx===view.scope.length&&<p>{(start!=null||end!=null)&&view.rows.length?'当前时间范围内没有匹配行。':'已查范围内没有匹配行。'}</p>}
        {!busy&&view.idx<view.scope.length&&<button onClick={()=>void scan(view)}>继续查找</button>}
     </>}
    </div>
 </Modal>
}
