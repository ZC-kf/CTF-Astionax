import {useState} from 'react'
import {api,type Entry} from './archive'

const types={duplicate:'相同行重复',conflict:'同号不同原文',late:'晚到',unknown:'无法识别'}
type Audit={
 first_rev:number;last_rev:number;sha256:string;run:string|null;generation:number|null;revisions:number;lines:number
 min:string|null;max:string|null;missing:string|null;unique:number;duplicates:number;conflicts:number;late:number
 unreadable:number;masked:number;gap_count:number;gaps:{from:string;to:string}[]
 examples:{revision:number;line:number;kind:keyof typeof types;number:string|null;original:[number,number]|null}[]
}
type Props={contest:string;task:string;record:Pick<Entry,'rev'|'sha256'>}
export function Sequence({contest,task,record}:Props){
 const [field,edit]=useState('seq')
 const [report,show]=useState<Audit>()
 const [pending,lock]=useState(false)
 const [error,warn]=useState('')
 async function check(){
   if(pending||!field)return
   lock(true);warn('');show(undefined)
   try{
     const v=await api<Audit>('log-sequence',contest,task,String(record.rev),field)
     if(v.sha256!==record.sha256)throw Error('修订已改变，请重新打开。')
     show(v)
   }catch(e){warn(String(e))}
   finally{lock(false)}
 }
 return <details className="seqcheck">
   <summary>核对 JSONL 序号</summary>
   <p>适用于每行一条 JSON、序号按 1 递增的日志。关联日志按同来源、同运行和同一代核对，导入文件只核对当前修订。</p>
   <form onSubmit={e=>{e.preventDefault();void check()}}>
     <label>顶层序号字段<input value={field} maxLength={64} placeholder="例如 seq" onChange={e=>{edit(e.target.value);show(undefined);warn('')}} disabled={pending}/></label>
     <button className="primary" disabled={pending||!field.trim()}>{pending?'核对中…':'开始核对'}</button>
   </form>
   {error&&<p role="alert">{error}</p>}
   {report&&<div className="seqresult">
    <p>{report.run?report.run+' · 第 '+report.generation+' 代 · r'+report.first_rev+' 至 r'+report.last_rev+' 中的 '+report.revisions+' 项':'单份记录 r'+record.rev}　共 {report.lines} 行，隐藏 {report.masked} 行，无法识别 {report.unreadable} 行。</p>
    {report.missing==null?<p role="status">没有可核对的序号，请检查字段名和文件格式。</p>:<>
      <strong>已识别 {report.unique} 个序号　区间内未见 {report.missing} 个</strong>
      <p>范围 {report.min} 至 {report.max}　晚到 {report.late} 行　重复 {report.duplicates} 行　同号不同原文 {report.conflicts} 行</p>
      {!!report.gaps.length&&<p>未见序号{report.gap_count>20?'（仅列前 20 段）':''}　{report.gaps.map(g=>g.from===g.to?g.from:g.from+'–'+g.to).join('、')}</p>}
      <small>只核对可读行之间的序号，无法推断开头和结尾是否完整。隐藏或无效的行也可能造成表面缺口。</small>
    </>}
    {!!report.examples.length&&<details>
      <summary>查看异常位置（最多 20 条）</summary>
      {report.examples.map(e=><div key={e.revision+'-'+e.line}>
       r{e.revision} · 第 {e.line} 行　{types[e.kind]}{e.number?' · '+e.number:''}{e.original?'　首次见于 r'+e.original[0]+' 第 '+e.original[1]+' 行':''}
      </div>)}
    </details>}
   </div>}
 </details>
}
