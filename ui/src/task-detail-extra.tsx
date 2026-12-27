import {useEffect,useMemo,useRef,useState} from 'react'
import {time} from './archive'

// ---------- C23：复核编辑草稿（本机负责人 + 赛事 + 题号 隔离保存到 localStorage） ----------
// 草稿记录保存时的任务修订号；检测到任务 revision 更新时只提示，不覆盖草稿、不覆盖现有复核流程。
const OWNER_KEY='ccb.owner-alias'
const draftKey=(owner:string,contest:string,task:string)=>`ccb.review-draft.${owner||'local'}.${contest}.${task}`
type Draft={text:string;rev:number|null;at:number;owner:string}

function loadDraft(key:string):Draft|null{
 try{
  const raw=localStorage.getItem(key)
  if(!raw)return null
  const v=JSON.parse(raw) as Partial<Draft>
  if(!v||typeof v.text!=='string')return null
  return {text:v.text,rev:typeof v.rev==='number'?v.rev:null,at:typeof v.at==='number'?v.at:Date.now(),owner:typeof v.owner==='string'?v.owner:''}
 }catch{return null}
}

export function useOwnerAlias(){
 const [owner,setOwner]=useState(()=>{try{return localStorage.getItem(OWNER_KEY)||''}catch{return ''}})
 const update=(v:string)=>{
  setOwner(v)
  try{if(v.trim())localStorage.setItem(OWNER_KEY,v.trim());else localStorage.removeItem(OWNER_KEY)}catch{/* ignore */}
 }
 return [owner,update] as const
}

export function ReviewDraftPanel({contest,task,taskTitle,revision,owner,onOwner}:{
 contest:string;task:string;taskTitle?:string;revision:number;owner:string;onOwner:(v:string)=>void
}){
 const key=useMemo(()=>draftKey(owner.trim(),contest,task),[owner,contest,task])
 const [draft,setDraft]=useState<Draft|null>(()=>loadDraft(key))
 const [text,setText]=useState(()=>loadDraft(key)?.text??'')
 const [savedAt,setSavedAt]=useState<number|null>(()=>loadDraft(key)?.at??null)
 const [cleared,setCleared]=useState(false)
 const timer=useRef<number|undefined>(undefined)
 useEffect(()=>{
  const d=loadDraft(key)
  setDraft(d);setText(d?.text??'');setSavedAt(d?.at??null);setCleared(false)
 },[key])
 useEffect(()=>()=>{if(timer.current)window.clearTimeout(timer.current)},[])

 function persist(nextText:string,prev:Draft|null){
  const now=Date.now()
  const next:Draft={text:nextText,rev:revision,at:now,owner:owner.trim()||'local'}
  try{localStorage.setItem(key,JSON.stringify(next))}catch{/* 无 localStorage 时仅本页保留 */}
  setSavedAt(now);setDraft(prev&&prev.rev!=null&&prev.rev>revision?prev:next)
 }
 function change(value:string){
  setText(value);setCleared(false)
  if(timer.current)window.clearTimeout(timer.current)
  timer.current=window.setTimeout(()=>{persist(value,draft)},250)
 }
 function saveNow(){if(timer.current)window.clearTimeout(timer.current);persist(text,draft)}
 function clearDraft(){
  if(timer.current)window.clearTimeout(timer.current)
  try{localStorage.removeItem(key)}catch{/* ignore */}
  setText('');setDraft(null);setSavedAt(null);setCleared(true)
 }
 const stale=draft&&draft.rev!=null&&draft.rev<revision
 const dirty=draft?text!==draft.text:text.trim().length>0
 return <section className="review-draft" aria-label="复核草稿">
  <h4>复核草稿（本地保存）</h4>
  <div className="review-draft-owner">
   <label>本机负责人<input aria-label="本机负责人别名" value={owner} maxLength={40} placeholder="例如：队员甲（仅本机标记，不上传）" onChange={e=>onOwner(e.target.value)}/></label>
   <small>{owner.trim()?`负责人：${owner.trim()}`:'未设置负责人（默认 local）'}　·　{task}{taskTitle?' · '+taskTitle:''}</small>
  </div>
  <label className="review-draft-text">草稿内容<textarea aria-label="复核草稿内容" rows={4} maxLength={4000} value={text} onChange={e=>change(e.target.value)} placeholder="记录本次复核判断、待补充证据或下一步操作；草稿仅保存在本机浏览器存储，按 负责人+赛事+题号 隔离。"/></label>
  {stale&&<p className="review-draft-stale" role="alert">检测到题目已更新：草稿记录于 r{draft?.rev}，当前为 r{revision}。未覆盖草稿，请核对后继续编辑或清除。</p>}
  <div className="review-draft-meta">
   {savedAt?<span role="status" className="review-draft-saved">本地草稿已保存 · {time(savedAt)}{draft?.rev!=null?` · 基于 r${draft.rev}`:''}</span>:<span className="hint">尚未保存草稿。</span>}
   {dirty&&<span className="hint">有未保存更改</span>}
   {cleared&&<span className="hint" role="status">草稿已清除。</span>}
  </div>
  <div className="actions">
   <button type="button" onClick={saveNow} disabled={!text.trim()&&!draft}>保存草稿</button>
   <button type="button" className="plain" onClick={clearDraft} disabled={!text&&!draft}>清除草稿</button>
  </div>
  <p className="hint">草稿不替代人工复核记录；正式结论仍通过「登记复核」写入档案。</p>
 </section>
}
