import {useCallback,useEffect,useMemo,useRef,useState,type ReactNode} from 'react'

// ---------- C40：大列表窗口化渲染（按滚动位置只渲染可视区 + 缓冲） ----------
// 小列表不走本组件，保持既有行为与测试稳定；大列表（如 >120 条）才启用，真实减少 DOM 节点。
export type VirtualListProps<T>={
 items:T[];
 itemHeight?:number;
 maxHeight?:string;
 overscan?:number;
 renderItem:(item:T,index:number)=>ReactNode;
 getKey?:(item:T,index:number)=>string|number;
 className?:string;
 ariaLabel?:string;
 emptyHint?:ReactNode;
}
const DEFAULT_HEIGHT=116

export function VirtualList<T>({items,itemHeight=DEFAULT_HEIGHT,maxHeight='66vh',overscan=6,renderItem,getKey,className,ariaLabel,emptyHint}:VirtualListProps<T>){
 const ref=useRef<HTMLDivElement>(null)
 const [scrollTop,setScrollTop]=useState(0)
 const [viewport,setViewport]=useState(640)
 const measure=useCallback(()=>{
  const el=ref.current
  if(!el)return
  setViewport(el.clientHeight||640)
 },[])
 useEffect(()=>{
  measure()
  const el=ref.current
  if(!el)return
  let ro:ResizeObserver|undefined
  try{ro=new ResizeObserver(()=>measure());ro.observe(el)}catch{/* 无 ResizeObserver 时使用初始高度 */}
  window.addEventListener('resize',measure)
  return ()=>{try{ro?.disconnect()}catch{};window.removeEventListener('resize',measure)}
 },[measure])
 useEffect(()=>{if(ref.current)ref.current.scrollTop=0;setScrollTop(0)},[items])
 const total=items.length*itemHeight
 const {start,end}=useMemo(()=>{
  const first=Math.max(0,Math.floor(scrollTop/itemHeight)-overscan)
  const visible=Math.ceil(viewport/itemHeight)+1
  const last=Math.min(items.length,first+visible+overscan*2)
  return {start:first,end:last}
 },[scrollTop,itemHeight,viewport,overscan,items.length])
 return <div ref={ref} className={'vlist '+(className??'')} style={{maxHeight,overflowY:'auto',overflowX:'hidden'}} role="list"
   aria-label={ariaLabel} data-vlist="true" data-total={items.length} data-rendered={Math.max(0,end-start)} onScroll={e=>setScrollTop(e.currentTarget.scrollTop)}>
  {!items.length&&emptyHint}
  {items.length>0&&<div className="vlist-canvas" style={{height:total,position:'relative'}}>
   {items.slice(start,end).map((item,offset)=>{
    const index=start+offset
    const key=getKey?getKey(item,index):index
    return <div key={key} className="vlist-row" role="listitem" data-vlist-index={index}
      style={{position:'absolute',top:index*itemHeight,left:0,right:0,height:itemHeight}}>
     {renderItem(item,index)}
    </div>
   })}
  </div>}
 </div>
}
