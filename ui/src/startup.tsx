import {useEffect,useState} from 'react'
import {api} from './archive'

const stages={scan:'扫描题目目录',verify:'核对题目和材料',links:'检查跨题引用和收件箱',index:'建立本地索引',confirm:'确认归档记录',ready:'等待后台就绪'}
type Progress={phase:keyof typeof stages;done:number;total:number}

export function Startup({snapshot}:{snapshot:boolean}){
 const [status,setStatus]=useState<Progress|null>(null)
 const [slow,setSlow]=useState(false)
 useEffect(()=>{
   const timer=setTimeout(()=>setSlow(true),3000)
   return ()=>clearTimeout(timer)
 },[])
 useEffect(()=>{
   if(snapshot)return
   let done=false, timer:ReturnType<typeof setTimeout>
   async function poll(){
     const value=await api<Progress|null>('startup-status').catch(()=>null)
     if(done)return
     setStatus(value)
     timer=setTimeout(poll,350)
   }
   timer=setTimeout(poll,250)
   return ()=>{done=true;clearTimeout(timer)}
 },[snapshot])
 const current=snapshot?null:status
 const count=current&&current.total>0&&['verify','confirm'].includes(current.phase)?current:null
 return <section role="status" className="startup">
   <h2>{snapshot?'读取赛事和题目':current?stages[current.phase]:'等待选择目录或连接归档后台'}</h2>
   <progress aria-label="工作区读取进度" max={count?.total} value={count?.done}/>
   {count&&<p>已{count.phase==='verify'?'核对':'确认'} {count.done} / {count.total} 题，剩余 {count.total-count.done} 题</p>}
   {slow&&<p className="hint">材料较多时需要更长时间，请保持档案目录可用。</p>}
 </section>
}
