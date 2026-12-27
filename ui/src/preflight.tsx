import {useState} from 'react'
import {api,time,type Contest,type Watch} from './archive'
// 第 37 条：移除设备核验与手工钱包展示；赛前自检聚焦工作区/暂存/索引/录像/日志。
type Diagnostics={inbox_total:number|null;inbox_pending:number|null;workspace_id:string;write_ok:boolean;index_ok:boolean;checked_ms:number;available_bytes:number|null;staging:number;records:number|null;tasks:number|null;issues:string[];scope:string}
type Props={contest?:Contest;watchers:Watch[];recording:string;now:number;run:(action:()=>Promise<void>)=>Promise<void>}
export function Preflight({contest,watchers,recording,now,run}:Props){
 const [data,set]=useState<Diagnostics>()
 function check(){void run(async()=>{set(undefined);set(await api<Diagnostics>('preflight'))})}
 const unit=contest?watchers.filter(w=>w.contest===contest.id):watchers
 return <section>
   <header><h2>赛前自检</h2><button onClick={check}>{data?'重新自检':'检查工作区'}</button></header>
   {data?<>
    <p className="hint">整库检查于 {time(data.checked_ms)}。档案变化后请重新检查。</p>
    <div className="row"><b>暂存写入与读回</b><span>{data.write_ok?'通过':'失败'}</span></div>
    <div className="row"><b>归档盘可用空间</b><span>{data.available_bytes==null?'读取失败':(data.available_bytes/1073741824).toFixed(2)+' GiB'}</span></div>
    <div className="row"><b>目录与材料索引</b><span>{data.index_ok?'一致 · '+data.tasks+' 题，'+data.records+' 项材料':'需检查'}</span></div>
    <div className="row"><b>未登记暂存</b><span>{data.staging} 项</span></div>
    <div className="row"><b>全部赛事收件箱</b><span>{data.inbox_total==null?'待核对':'待归档 '+data.inbox_pending+' 件，共 '+data.inbox_total+' 件'}</span></div>
    {data.issues.map((message,i)=><p role="alert" key={i}>{message}</p>)}
    <p className="hint">{data.scope}</p>
   </>:<p>手动检查暂存目录与索引。会在暂存目录写入并移除一个临时文件。建议赛前执行。</p>}
   {contest&&<details>
    <summary>本场人工核对 · {contest.name}</summary>
    <p>本机录像　{recording}。请在录制窗口核对实际画面与原片目录空间。</p>
    <p>本地日志　{unit.length?'关联 '+unit.length+' 路，读取中断 '+unit.filter(w=>w.status.error).length+' 路。':'尚无关联。'}</p>
    <p>本机时间　{time(now)}。请与赛事时间手动核对。</p>
   </details>}
 </section>
}
