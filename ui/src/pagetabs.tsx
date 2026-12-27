import {useRef,type KeyboardEvent,type ReactNode} from 'react'

// ---------- 第 11 批：通用页面二级子栏（语义化 tablist/tab，左右箭头可达） ----------
export type PageTab={id:string;label:string}

export type PageTabsProps={
 tabs:PageTab[];
 active:string;
 onChange:(id:string)=>void;
 right?:ReactNode;
 label?:string;
}

export function PageTabs({tabs,active,onChange,right,label}:PageTabsProps){
 const refs=useRef<Record<string,HTMLButtonElement|null>>({})
 function focusTab(index:number){
  const target=tabs[index]
  if(!target)return
  onChange(target.id)
  requestAnimationFrame(()=>refs.current[target.id]?.focus())
 }
 function onKeyDown(e:KeyboardEvent<HTMLButtonElement>,index:number){
  if(!tabs.length)return
  let next=index
  if(e.key==='ArrowRight'||e.key==='ArrowDown')next=(index+1)%tabs.length
  else if(e.key==='ArrowLeft'||e.key==='ArrowUp')next=(index-1+tabs.length)%tabs.length
  else if(e.key==='Home')next=0
  else if(e.key==='End')next=tabs.length-1
  else return
  e.preventDefault()
  focusTab(next)
 }
 return <div className="pagetabs-wrap">
  <div className="pagetabs" role="tablist" aria-label={label||'页面子栏'} data-testid="page-tabs">
   {tabs.map((tab,index)=>{
    const selected=tab.id===active
    return <button type="button" key={tab.id} id={`ccb-tab-${tab.id}`} role="tab" aria-selected={selected} tabIndex={selected?0:-1} data-tab={tab.id} className="pagetab" ref={el=>{refs.current[tab.id]=el}} onClick={()=>onChange(tab.id)} onKeyDown={e=>onKeyDown(e,index)}>{tab.label}</button>
   })}
  </div>
  {right&&<div className="pagetabs-right">{right}</div>}
 </div>
}
