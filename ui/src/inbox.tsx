import {useEffect,useState} from 'react'
import {api,sources,time,type Task} from './archive'
import {Modal} from './forms'

type Letter={id:string;filename:string;source:string;bytes:number;sha256:string;saved_ms:number;count:number;assigned:{task:string;revision:number}[]}
type Batch={page:number;pages:number;total:number;pending:number;items:Letter[]}
type TimelineEntry={rev:number;file:string;sha256:string;source:string;label:string|null;bytes:number;withdrawn:boolean;withdrawal:boolean;time:number}
type Timeline={items:TimelineEntry[]}
type LogPage={text:string;first:number;pages:number;page:number}
type Cite={source:string;target:string;record:string;first:string;last:string}
type Props={contest:string;tasks:Task[];close:()=>void;refresh:()=>Promise<void>}
const excerptable=(r:TimelineEntry)=>['02-蜂群记录','03-BTFly记录','04-人工记录'].includes(r.source)
 &&(r.label==null||r.label.startsWith('日志 ·'))&&!r.withdrawn&&!r.withdrawal
const folderKey:Record<string,string>={'02-蜂群记录':'swarm','03-BTFly记录':'btfly','04-人工记录':'note'}
export function Inbox({contest,tasks,close,refresh}:Props){
 const [list,show]=useState<Batch>()
 const [origin,source]=useState('attachment')
 const [id,choose]=useState('')
 const [target,assign]=useState('')
 const [notice,tell]=useState('')
 const [error,warn]=useState('')
 const [busy,lock]=useState(false)
 const [cite,setCite]=useState<Cite|null>(null)
 const [citeRecords,setCiteRecords]=useState<TimelineEntry[]>([])
 const [citePage,setCitePage]=useState<{lines:{n:number;text:string}[];pages:number;total:number|null}>()
 const selected=list?.items.find(i=>i.id===id)
 const dest=tasks.find(t=>t.task===target)
 const cf=Number(cite?.first),cl=Number(cite?.last)
 const citeValid=!!cite&&!!cite.source&&!!cite.target&&!!cite.record&&cite.source!==cite.target
   &&Number.isSafeInteger(cf)&&Number.isSafeInteger(cl)&&cf>=1&&cl>=cf&&cl-cf<500
 useEffect(()=>{
   let live=true
   api<Batch>('inbox',contest,'0').then(v=>{if(live)show(v)}).catch(e=>{if(live)warn(String(e))})
   return ()=>{live=false}
 },[contest])
 async function action(work:()=>Promise<void>){
   if(busy)return
   lock(true);warn('');tell('')
   try{await work()}catch(e){warn(String(e))}finally{lock(false)}
 }
 async function load(page:number){
   const batch=await api<Batch>('inbox',contest,String(page))
   show(batch);choose('');assign('')
   setCite(null);setCiteRecords([]);setCitePage(undefined)
 }
 function receive(){void action(async()=>{
   const saved=await api<{duplicate:boolean;id:string}|null>('receive',contest,origin)
   if(!saved)return
   tell(saved.duplicate?'已有相同原件，未重复保存。':'已保存在本场收件箱。')
   await load(0)
   choose(saved.id)
 })}
 function file(){
   if(!selected||!dest)return
   void action(async()=>{
     const r=await api<{revision:number}>('file-material',contest,dest.task,selected.id,crypto.randomUUID(),String(dest.revision))
     tell('已归档到 '+dest.task+' · '+dest.title+'，修订 r'+r.revision+'。')
     choose('');assign('')
     await load(0)
     await refresh()
   })
 }
 async function loadCitePage(src:string,rev:number){
   try{
     const page=await api<LogPage>('log-page',contest,src,String(rev),'0')
     const lines=page.text.split('\n')
     if(!lines.at(-1))lines.pop()
     setCitePage({lines:lines.slice(0,6).map((text,i)=>({text,n:page.first+i})),pages:page.pages,total:page.pages===1?lines.length:null})
   }catch{setCitePage(undefined)}
 }
 async function loadRecords(src:string){
   setCiteRecords([]);setCitePage(undefined)
   if(!src){setCite(c=>c?{...c,source:'',record:'',first:'1',last:'1'}:c);return}
   try{
     const tl=await api<Timeline>('timeline',contest,src,'0')
     const records=[...tl.items].filter(excerptable).sort((a,b)=>b.rev-a.rev)
     setCiteRecords(records)
     if(records.length){
       setCite(c=>c?{...c,record:String(records[0].rev),first:'1',last:'1'}:c)
       await loadCitePage(src,records[0].rev)
     }else{
       setCite(c=>c?{...c,record:'',first:'1',last:'1'}:c)
     }
   }catch(e){warn(String(e))}
 }
 function openCite(){
   if(!selected)return
   const src=selected.assigned[0]?.task??''
   setCite({source:src,target:'',record:'',first:'1',last:'1'})
   setCitePage(undefined)
   void loadRecords(src)
 }
 function unfile(a:{task:string;revision:number}){
   const owner=tasks.find(t=>t.task===a.task)
   void action(async()=>{
     if(!owner)throw Error('未找到题目 '+a.task+'，请刷新后重试。')
     await api('unfile',contest,a.task,String(a.revision),crypto.randomUUID(),String(owner.revision))
     tell('已撤销归档 '+a.task+' r'+a.revision+'，原件仍保留在收件箱。')
     await refresh()
     await load(0)
   })
 }
 function saveCite(){
   if(!selected||!cite||!citeValid)return
   const record=citeRecords.find(r=>String(r.rev)===cite.record)
   const owner=tasks.find(t=>t.task===cite.target)
   if(!record||!owner)return
   void action(async()=>{
     const r=await api<{revision:number}>('excerpt',contest,owner.task,JSON.stringify({task:cite.source,revision:record.rev,sha256:record.sha256,first:cf,last:cl}),crypto.randomUUID(),String(owner.revision))
     tell('已引用到 '+owner.task+' · '+owner.title+'，修订 r'+r.revision+'。')
     setCite(null);setCiteRecords([]);setCitePage(undefined)
     await refresh()
     await load(0)
   })
 }
 return <Modal title="待归档材料" close={()=>{if(!busy)close()}}>
  <div className="mailbox">
   <p>仅保存在本场收件箱，确认题号后再复制。整库备份包含收件箱，全场导出只含已归题的副本及历史。</p>
   {notice&&<p role="status">{notice}</p>}
   {error&&<p role="alert">{error}</p>}
   <fieldset disabled={busy}>
    <div className="actions">
     <select aria-label="收件类型" value={origin} onChange={e=>source(e.target.value)}>
      {['attachment','swarm','btfly','note','artifact','screenshot'].map(s=><option key={s} value={s}>{sources[s]}</option>)}
     </select>
     <button className="primary" disabled={!list} onClick={receive}>选择文件暂存</button>
     <button onClick={()=>void action(async()=>{await refresh();await load(0)})}>刷新收件箱</button>
    </div>
    {list&&<>
     <p>待归档 {list.pending} 件　共 {list.total} 件</p>
     {selected&&<section className="mailpick">
       <b>{selected.filename}</b>　{sources[selected.source]} · {selected.bytes.toLocaleString()} 字节
       <small>SHA-256　{selected.sha256}</small>
       <small>来源 {sources[selected.source]}　·　题号 {selected.assigned.length?selected.assigned.map(a=>a.task).join('、'):'未归档'}　·　入箱时间 {time(selected.saved_ms)}</small>
       {!!selected.count&&<p>已归档至 {selected.assigned.map(a=>a.task+' r'+a.revision).join('、')}{selected.count>10?' 等 '+selected.count+' 题':''}</p>}
       <p>将完整复制原件，可能包含敏感内容。撤销归档仍保留历史。</p>
       <div className="actions">
        <select aria-label="归档题号" value={target} onChange={e=>assign(e.target.value)}>
         <option value="">{tasks.length?'选择题号':'请先登记题目'}</option>
         {tasks.map(t=><option key={t.task} disabled={selected.assigned.some(a=>a.task===t.task)} value={t.task}>{t.task} · {t.title}</option>)}
        </select>
        <button disabled={!dest} className="primary" onClick={file}>确认归档</button>
        <button onClick={()=>choose('')}>取消选择</button>
       </div>
       {selected.assigned.length>0&&<div className="assignedbox">
         <strong>已归档记录（原件仍留在收件箱）</strong>
         {selected.assigned.map(a=><div className="assignedrow" key={a.task+'/'+a.revision}>
           <span>{a.task} · r{a.revision}</span>
           <button onClick={()=>unfile(a)}>纠正归档</button>
         </div>)}
       </div>}
       <div className="actions">
         <button aria-expanded={!!cite} onClick={()=>{if(cite)setCite(null);else openCite()}}>引用到其它题</button>
       </div>
       {cite&&<div className="citeform">
         <p>从来源题选择可摘录的文本记录（蜂群 / BTFly / 人工文本或日志记录），按行引用到另一题。收件箱归档记录当前不能直接作为摘录来源。</p>
         <label>来源题<select aria-label="引用来源题" value={cite.source} onChange={e=>{
           const src=e.target.value
           setCite(c=>c?{...c,source:src,target:c.target===src?'':c.target,record:'',first:'1',last:'1'}:c)
           void loadRecords(src)
         }}>
           <option value="">选择来源题</option>
           {tasks.map(t=><option key={t.task} value={t.task}>{t.task} · {t.title}</option>)}
         </select></label>
         <label>来源记录<select aria-label="引用来源记录" value={cite.record} disabled={!citeRecords.length} onChange={e=>{
           const rev=e.target.value
           setCite(c=>c?{...c,record:rev}:c)
           const record=citeRecords.find(r=>String(r.rev)===rev)
           if(record)void loadCitePage(cite.source,record.rev)
         }}>
           <option value="">{cite.source?(citeRecords.length?'选择来源记录':'来源题没有可摘录的文本记录'):'请先选择来源题'}</option>
           {citeRecords.map(r=><option key={r.rev} value={String(r.rev)}>r{r.rev} · {r.file} · {r.label??('原始文本 · '+(sources[folderKey[r.source]??'']??r.source))}</option>)}
         </select></label>
         <label>目标题<select aria-label="引用目标题" value={cite.target} onChange={e=>setCite(c=>c?{...c,target:e.target.value}:c)}>
           <option value="">选择目标题</option>
           {tasks.filter(t=>t.task!==cite.source).map(t=><option key={t.task} value={t.task}>{t.task} · {t.title}</option>)}
         </select></label>
         <div className="citerange">
           <label>起始行<input aria-label="引用起始行" type="number" min={1} value={cite.first} onChange={e=>setCite(c=>c?{...c,first:e.target.value}:c)}/></label>
           <label>结束行<input aria-label="引用结束行" type="number" min={1} value={cite.last} onChange={e=>setCite(c=>c?{...c,last:e.target.value}:c)}/></label>
         </div>
         {citePage&&<div className="citepreview">
           <small>该记录第 1 页共 {citePage.total!=null?citePage.total+' 行':'多页（共 '+citePage.pages+' 页）'}，以下为前 {citePage.lines.length} 行预览：</small>
           {citePage.lines.map(l=><div key={l.n}><span>{l.n}</span><code dir="auto">{l.text}</code></div>)}
         </div>}
         <div className="actions">
           <button className="primary" disabled={!citeValid} onClick={saveCite}>保存引用</button>
           <button onClick={()=>{setCite(null);setCiteRecords([]);setCitePage(undefined)}}>取消引用</button>
         </div>
       </div>}
     </section>}
     <div className="mailrows">{list.items.map(i=><button key={i.id} aria-pressed={i.id===id} onClick={()=>{choose(i.id);assign('');setCite(null);setCiteRecords([]);setCitePage(undefined);warn('');tell('')}}>
      <span>{i.filename}<small>来源 {sources[i.source]} · 题号 {i.assigned.length?i.assigned.map(a=>a.task).join('、'):'未归档'} · {i.sha256.slice(0,12)}</small></span>
      <small>{time(i.saved_ms)}</small>
      <span>{i.count?'已归档 '+i.count+' 题':'待归档'}</span>
     </button>)}</div>
     {list.pages>1&&<div className="actions"><button disabled={!list.page} onClick={()=>void action(()=>load(list.page-1))}>上一页</button>
     {list.page+1} / {list.pages}<button disabled={list.page+1>=list.pages} onClick={()=>void action(()=>load(list.page+1))}>下一页</button></div>}
    </>}
   </fieldset>
  </div>
 </Modal>
}
