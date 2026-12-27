import {useState,useEffect,useRef} from 'react'
import {api,pathName,sources,time,type Entry,type Task,type Timeline} from './archive'
import {Modal} from './forms'
import './delivery.css'

type WpLayerInfo={known:boolean;draftOk:boolean;formal:boolean}
// 与后端 task.wp 四种标签对齐；未识别标签显示无数据，不伪造分层状态。
const wpLayerOf=(wp?:string):WpLayerInfo=>{
 const label=typeof wp==='string'?wp:''
 const known=label==='底稿可用'||label==='底稿待核'||label==='有正式稿文件，待本人确认'||label==='有正式稿，底稿待核'
 return {known,draftOk:known&&(label==='底稿可用'||label==='有正式稿文件，待本人确认'),formal:known&&label.startsWith('有正式稿')}
}

type Options={first:string;last:string;hide:string}
type Included={revision:number;source:string;first:number;last:number;lines:number;bytes:number;manual:number;automatic:number;sha256:string;original_sha256:string}
type Excluded={revision:number|null;reason:string;count:number;source:string}
type Plan={preview:string;expires_ms:number;manifest:{notice:string;revision:number;included:Included[];excluded:Excluded[]};texts:Record<number,string>}
type Props={task:Task;close:()=>void;saved:(message:string)=>void}
const labels:Record<string,string>={...sources,receipt:'回执',usage:'用量记录'}
const reasons:Record<string,string>={unselected:'未选择',restricted:'原件单独保管',withdrawn:'已撤销', 'not-text':'非可用 UTF-8 文本','too-large':'原件超过 32 MiB',hidden:'全部隐藏或没有可见文字'}
const restricted=(r:Entry)=>r.withdrawal||r.withdrawn?'已撤销':/^(06|07|08|09)-/.test(r.source)?'单独保管':r.bytes>33554432?'超出上限':''

export function ReviewExport({task,close,saved}:Props){
 const [rows,setRows]=useState<Entry[]>([])
 const [options,pick]=useState<Record<number,Options>>({})
 const [pending,wait]=useState(false)
 const [error,warn]=useState('')
 const [phase,setPhase]=useState<{request:string;plan:Plan}>()
 const [consent,approve]=useState(false)
 const [query,filter]=useState('')
 const area=useRef<HTMLDivElement>(null)
 const count=Object.keys(options).length
 const current=phase?.plan.manifest
 const last=rows.at(-1)?.rev
 const wp=wpLayerOf(task.wp)
 async function run(fn:()=>Promise<void>){
    wait(true);warn('')
    try{await fn()}catch(e){warn(String(e))}finally{wait(false)}
 }
 function load(before:number){
   void run(async()=>{
     const data=await api<Timeline>('timeline',task.contest,task.task,String(before))
     if(data.head!==task.head)throw Error('题目已更新，请关闭窗口并刷新。')
     setRows(old=>before?[...old,...data.items]:data.items)
   })
 }
 useEffect(()=>load(0),[])
 useEffect(()=>{area.current?.closest('dialog')?.scrollTo(0,0)},[phase])
 function change(rev:number,key:keyof Options,value:string){
    pick({...options,[rev]:{...options[rev],[key]:value}})
 }
 function select(rev:number,selected:boolean){
    const next={...options}
    if(selected)next[rev]={first:'',last:'',hide:''}
    else delete next[rev]
    pick(next)
 }
 function preview(){
   void run(async()=>{
     const items=Object.entries(options).map(([id,v])=>{
       const num=(s:string)=>{
         if(!/^[1-9]\d{0,8}$/.test(s.trim()))throw Error('r'+id+' 的行号应是正整数。')
         return Number(s)
       }
       return {revision:Number(id),first:v.first?num(v.first):null,last:v.last?num(v.last):null,hide:v.hide.trim()?v.hide.split(/[,，]/).map(num):[]}
     })
     const request=JSON.stringify({head:task.head,items})
     const plan=await api<Plan>('preview-review',task.contest,task.task,request)
     approve(false);setPhase({request,plan})
   })
 }
 function save(){
   if(!phase||!consent)return
   void run(async()=>{
     const result=await api<{path:string;manifest_sha256:string}|null>('export-review',task.contest,task.task,phase.request,phase.plan.preview)
     if(result)saved('复核材料已保存至 '+pathName(result.path)+'。请单独保存清单 SHA-256　'+result.manifest_sha256)
   })
 }
 return <Modal title={phase?'核对导出内容':'选择性导出'} close={()=>{if(!pending)close()}}>
  <div ref={area} className="reviewset">
   <p>{task.contest} / {task.task}　{task.title}　·　修订 {task.revision}</p>
   <p className="dlv-wpline" data-testid="review-wp-layers">WP 分层：底稿 {wp.known?(wp.draftOk?'可用':'待核'):'无数据'} · 队员正式稿 {wp.known?(wp.formal?'有':'无'):'无数据'} · 已核验稿 无数据（快照未提供，不伪造）</p>
   {current&&phase?<div>
     <p role="alert">{current.notice}</p>
     <p>保留 {current.included.length} 项，排除 {current.revision-current.included.length} 项。预览有效至 {time(phase.plan.expires_ms)}。</p>
     <p className="hint">清单还包含赛事和题号、修订、来源类别、时间、内容摘要和隐藏行数。请逐项核对下方实际输出文字。</p>
     {current.included.map(v=><section key={v.revision}>
       <b>r{v.revision}　{labels[v.source]}　·　第 {v.first}–{v.last} 行 / 共 {v.lines} 行</b>
       <small>自动隐藏 {v.automatic} 行　手工隐藏 {v.manual} 行　{v.bytes} 字节</small>
       <pre className="path">{phase.plan.texts[v.revision]}</pre>
       <details><summary>原件与复核文本摘要</summary><small>原件　{v.original_sha256}</small><small>文本　{v.sha256}</small></details>
     </section>)}
     <h3>未导出材料</h3>
     {current.excluded.length===0&&<p>所有登记项都生成了复核文本。</p>}
     {current.excluded.map((v,i)=><div className="row" key={i}><span>{v.revision?'r'+v.revision+'　':''}{labels[v.source]}</span><span>{reasons[v.reason]}　{v.count} 项</span></div>)}
     {current.included.length>0?<label className="reviewitem"><input type="checkbox" checked={consent} onChange={e=>approve(e.target.checked)}/>已逐项检查预览，仅保存到本机复核</label>:<p role="alert">没有可输出的文字，请调整选择。</p>}
   </div>:<>
     <p className="hint">只导出所选 UTF-8 文本。可按原件行号截取范围，留空表示全部。截图、回执、录像和账单原件单独保管。最多 100 项，输入合计 32 MiB，输出合计 96 KiB。</p>
     <input type="search" aria-label="筛选已加载材料" placeholder="在已加载的材料里查找" value={query} onChange={e=>filter(e.target.value)}/>
     <fieldset disabled={pending}>
     {rows.filter(r=>[r.file,r.source,r.label,'r'+r.rev].join(' ').toLowerCase().includes(query.trim().toLowerCase())).map(r=>{
       const v=options[r.rev],reason=restricted(r)
       return <div key={r.rev} className="pickrow">
        <label className="reviewitem"><input aria-label={'选择复核材料 r'+r.rev} type="checkbox" disabled={!!reason||(!v&&count>=100)} checked={!!v} onChange={e=>select(r.rev,e.target.checked)}/>
         <span>r{r.rev}　{r.file}<small>{r.label||r.source}　·　{r.bytes} 字节</small></span>{reason&&<small>{reason}</small>}
        </label>
        {v&&<div className="pickrange">
          <label>起始行<input inputMode="numeric" value={v.first} placeholder="1" onChange={e=>change(r.rev,'first',e.target.value)}/></label>
          <label>结束行<input inputMode="numeric" value={v.last} placeholder="末行" onChange={e=>change(r.rev,'last',e.target.value)}/></label>
          <label>额外隐藏的原件行号<input value={v.hide} placeholder="用逗号分隔，如 3,8" onChange={e=>change(r.rev,'hide',e.target.value)}/></label>
        </div>}
       </div>
     })}
     {last!=null&&last>1&&<button onClick={()=>load(last)}>加载更早材料</button>}
     </fieldset>
   </>}
   {error&&<p role="alert">{error}</p>}
   <footer>{phase?<><button disabled={pending} onClick={()=>{warn('');setPhase(undefined)}}>调整选择</button>
     <button className="primary" disabled={!consent||pending} onClick={save}>保存复核材料</button></>:<button className="primary" disabled={!count||pending} onClick={preview}>预览选中材料（{count}）</button>}</footer>
  </div>
 </Modal>
}
