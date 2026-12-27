import {useEffect,useMemo,useRef,useState} from 'react'
import {api,time,type Task,type Timeline,type Watch} from './archive'
import {Sequence} from './sequence'
import {Modal} from './forms'
import {writeClipboard} from './clipboard'

type LogPage={withdrawn?:boolean;can_excerpt:boolean;partial_end:boolean;text:string;page:number;first:number;pages:number;hidden:number;sha256:string;continued:boolean}
type LogRecord={rev:number;file:string;sha256:string;source?:string;run?:string|null}
type Props={tasks:Task[];saved:(msg:string)=>void;contest:string;task:string;target?:{line:number;page:number;column:number;title:string;matched:string};record:LogRecord;close:()=>void}
const originOf=(source?:string)=>{
 if(source==='02-蜂群记录')return 'swarm'
 if(source==='03-BTFly记录')return 'btfly'
 if(source==='04-人工记录')return 'note'
 return source??''
}
export function LogReader({contest,task,record,close,tasks,saved,target}:Props){
 const [range,pick]=useState<{first:string;last:string;target:string}>()
 const [pending,lock]=useState(false)
 const [message,report]=useState('')
 const [cur,setCur]=useState<LogRecord>({rev:record.rev,file:record.file,sha256:record.sha256,source:record.source,run:record.run})
 const [num,setNum]=useState(target?.page??0)
 const [data,setData]=useState<LogPage>()
 const [error,setError]=useState('')
 const [q,filter]=useState('')
 const [paused,setPaused]=useState(false)
 const [pendingNew,setPendingNew]=useState(0)
 const [copyFirst,setCopyFirst]=useState('')
 const [copyLast,setCopyLast]=useState('')
 const [copied,setCopied]=useState('')
 const [jump,setJump]=useState(0)
 const [watch,setWatch]=useState<{lastSync:number|null;pendingBytes:number|null;latestRev:number|null;error?:string}>()
 const highlighted=useRef<HTMLElement>(null)
 const logbox=useRef<HTMLDivElement>(null)
 const followRef=useRef(0)
 useEffect(()=>{
   setCur({rev:record.rev,file:record.file,sha256:record.sha256,source:record.source,run:record.run})
   setNum(target?.page??0);setData(undefined);setError('');filter('');pick(undefined)
   setPaused(false);setPendingNew(0);setCopyFirst('');setCopyLast('');setCopied('');report('');lock(false);followRef.current=0
 },[record.rev,record.sha256,contest,task,target?.page,target?.line])
 useEffect(()=>{
   if(!range&&!q&&target&&num===target.page)highlighted.current?.scrollIntoView({block:'center'})
 },[data,num,range,q,target])
 useEffect(()=>{
   let cancelled=false
   setData(undefined);setError('')
   api<LogPage>('log-page',contest,task,String(cur.rev),String(num)).then(v=>{
     if(cancelled)return
     if(v.sha256!==cur.sha256||v.page!==num)throw Error('修订已改变，请关闭并重新读取。')
     if(target&&v.withdrawn)throw Error('此记录已撤销，请重新搜索。')
     setData(v)
   }).catch(e=>{if(!cancelled)setError(String(e))})
   return()=>{cancelled=true}
 },[contest,task,cur.rev,cur.sha256,num,target])
 const lines=useMemo(()=>{
   if(!data||!data.text)return []
   const arr=data.text.split('\n')
   if(!arr.at(-1))arr.pop()
   return arr.map((text,i)=>({text,n:data.first+i}))
 },[data])
 const rows=useMemo(()=>{
   if(!data||!data.text)return []
   const key=q.toLowerCase()
   return lines.filter(v=>v.text.toLowerCase().includes(key))
 },[data,q,lines])
 const targets=tasks.filter(t=>t.contest===contest&&t.task!==task)
 const dest=targets.find(t=>t.task===range?.target)
 const from=(data?.first??1)+(data?.continued?1:0)
 const to=(data?.first??1)+(data?.text.split('\n').length??1)-1-(data?.text.endsWith('\n')?1:0)-(data?.partial_end?1:0)
 const a=Number(range?.first),b=Number(range?.last)
 const valid=Number.isSafeInteger(a)&&Number.isSafeInteger(b)&&a>=from&&b<=to&&b>=a
 const shown=range?rows.filter(row=>valid&&row.n>=a&&row.n<=b):rows
 const cf=copyFirst===''?String(from):copyFirst,cl=copyLast===''?String(to):copyLast
 const ca=Number(cf),cb=Number(cl)
 const copyValid=!!data&&Number.isSafeInteger(ca)&&Number.isSafeInteger(cb)&&ca>=from&&cb<=to&&cb>=ca
 async function follow(rev:number){
   try{
     const tl=await api<Timeline>('timeline',contest,task,'0')
     const item=tl.items.find(r=>r.rev===rev)
     if(!item||item.rev<=cur.rev)return
     const first=await api<LogPage>('log-page',contest,task,String(item.rev),'0')
     if(first.sha256!==item.sha256)return
     const last=first.pages>1?await api<LogPage>('log-page',contest,task,String(item.rev),String(first.pages-1)):first
     setCur({rev:item.rev,file:item.file,sha256:item.sha256,source:item.source,run:item.run})
     setNum(last.page);setData(last);setJump(v=>v+1)
   }catch{}
 }
 useEffect(()=>{
   if(data&&jump>0&&!paused){
     const handle=requestAnimationFrame(()=>{const box=logbox.current;if(box)box.scrollTop=box.scrollHeight})
     return()=>cancelAnimationFrame(handle)
   }
 },[data,jump,paused])
 useEffect(()=>{
   let cancelled=false
   async function poll(){
     try{
       const list=await api<Watch[]>('watch-status')
       if(cancelled)return
       const origin=originOf(cur.source??record.source)
       const matched=list.filter(w=>w.contest===contest&&w.task===task&&(
         w.filename===cur.file||w.filename===record.file||
         (!!cur.run&&w.run===cur.run)||(!!record.run&&w.run===record.run)))
       const hit=matched.find(w=>w.filename===cur.file)||matched.find(w=>w.filename===record.file)||(origin?matched.find(w=>w.source===origin):undefined)
       if(!hit){setWatch(undefined);return}
       const st=hit.status??{}
       const latest=typeof st.revision==='number'?st.revision:null
       const bytes=typeof st.pending_bytes==='number'?st.pending_bytes:null
       setWatch({lastSync:hit.last_sync_ms??null,pendingBytes:bytes,latestRev:latest,error:st.error})
       if(latest!=null&&latest>cur.rev){
         if(paused)setPendingNew(v=>Math.max(v,latest-cur.rev))
         else if(followRef.current<latest){followRef.current=latest;void follow(latest)}
       }
     }catch{if(!cancelled)setWatch(undefined)}
   }
   void poll()
   const timer=setInterval(()=>{void poll()},700)
   return()=>{cancelled=true;clearInterval(timer)}
 },[contest,task,cur.rev,cur.file,cur.source,cur.run,record.rev,record.file,record.source,record.run,paused])
 async function save(){
   if(!valid||!dest||pending||!data||q)return
   lock(true);report('')
   try{
     const source={task,revision:cur.rev,sha256:cur.sha256,first:a,last:b}
     const v=await api<{revision:number}>('excerpt',contest,dest.task,JSON.stringify(source),crypto.randomUUID(),String(dest.revision))
     saved('第 '+a+'–'+b+' 行已保存至 '+dest.task+' · '+dest.title+'，修订 r'+v.revision+'。')
   }catch(e){report(String(e)+' 如目标题有更新，请刷新后重选。')}
   finally{lock(false)}
 }
 async function copySelection(){
   if(!copyValid)return
   const text=lines.filter(row=>row.n>=ca&&row.n<=cb).map(row=>row.text).join('\n')
   const ok=await writeClipboard(text)
   setCopied(ok?'已复制第 '+ca+'–'+cb+' 行':'复制失败，请手动选择文本复制。')
 }
 function resume(){
   setPaused(false);setPendingNew(0);setJump(v=>v+1)
   const latest=watch?.latestRev
   if(latest!=null&&latest>cur.rev){followRef.current=latest;void follow(latest)}
 }
 function display(n:number,text:string){
    if(!target||target.line!==n||target.page!==num)return text
    const start=target.column,end=start+target.matched.length
    return <>{text.slice(0,start)}<mark ref={highlighted}>{text.slice(start,end)}</mark>{text.slice(end)}</>
 }
 return <Modal title={(target?task+' · '+target.title:'查看日志')+' · r'+cur.rev} close={()=>{if(!pending)close()}}>
   <div className="logreader">
    <p>{cur.file}　·　只读副本，常见敏感行已隐藏，仍需人工核对。</p>
    <p className="logwatch" role="status">最近成功读取 {watch?(watch.lastSync?time(watch.lastSync):'—'):'—'}　·　积压 {watch&&watch.pendingBytes!=null?watch.pendingBytes+' 字节':'—'}{watch?.error?'　·　读取中断：'+watch.error:''}</p>
    {error?<p role="alert">{error}</p>:!data?<p role="status">正在校验并读取…</p>:<>
     {!range&&!data.withdrawn&&<Sequence contest={contest} task={task} record={{rev:cur.rev,sha256:cur.sha256}}/>}
     {!range?<div className="logtools">
       <input autoComplete="off" aria-label="查找本页日志" placeholder="查找本页日志" value={q} onChange={e=>filter(e.target.value)} maxLength={128}/>
       <small>{q?'匹配 '+rows.length+' 行':'本修订隐藏 '+data.hidden+' 行'}</small>
       <button disabled={!num} onClick={()=>setNum(num-1)}>上一页</button>
       <span>{num+1} / {data.pages}</span>
       <button disabled={num+1>=data.pages} onClick={()=>setNum(num+1)}>下一页</button>
       {data.can_excerpt&&targets.length>0&&from<=to&&<button onClick={()=>{filter('');report('');pick({first:String(from),last:String(from),target:''})}}>跨题摘录</button>}
     </div>:<>
       <fieldset className="excerpt" disabled={pending}>
         <label>保存到<select aria-label="保存到" value={range.target} onChange={e=>pick({...range,target:e.target.value})}><option value="">选择同场题目</option>
          {targets.map(t=><option key={t.task} value={t.task}>{t.task} · {t.title}</option>)}
         </select></label>
         <label>起始行<input type="number" min={from} max={to} value={range.first} onChange={e=>pick({...range,first:e.target.value})}/></label>
         <label>结束行<input type="number" min={from} max={to} value={range.last} onChange={e=>pick({...range,last:e.target.value})}/></label>
         <button onClick={()=>pick(undefined)}>返回</button>
         <button className="primary" disabled={!valid||!dest} onClick={()=>void save()}>保存摘录</button>
       </fieldset>
       <p>本页可选第 {from}–{to} 行。仅复制下方连续行及出处，原件留在 {task}。撤销仍保留历史。</p>
       {message&&<p role="alert">{message}</p>}
     </>}
     {!range&&<div className="logtools logfollow">
       <button aria-pressed={paused} onClick={()=>{if(paused)resume();else setPaused(true)}}>{paused?'继续滚动':'暂停滚动'}</button>
       {paused&&<small role="status">已暂停滚动 · 新到 +{pendingNew} 条</small>}
       <label>选段首行<input aria-label="选段首行" type="number" min={from} max={to} placeholder={String(from)} value={copyFirst} onChange={e=>{setCopyFirst(e.target.value);setCopied('')}}/></label>
       <label>选段末行<input aria-label="选段末行" type="number" min={from} max={to} placeholder={String(to)} value={copyLast} onChange={e=>{setCopyLast(e.target.value);setCopied('')}}/></label>
       <button disabled={!copyValid} onClick={()=>void copySelection()}>复制选段</button>
       {copied&&<small role="status">{copied}</small>}
     </div>}
     <div className="logtext" key={cur.rev+'-'+num} tabIndex={0} ref={logbox}>
      {!shown.length?<p>{range?'请填写本页内的完整行号范围。':q?'本页没有匹配行。':'此修订无内容。'}</p>:shown.map(({n,text})=><div key={n}>
       <span>{n}{n===data.first&&data.continued?'续':''}</span>
       <code dir="auto">{display(n,text)}</code>
      </div>)}
     </div>
    </>}
   </div>
 </Modal>
}
