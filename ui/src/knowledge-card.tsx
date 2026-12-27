import {useEffect,useRef,useState} from 'react'
import type {FormEvent} from 'react'
import {Check,Copy,Search} from 'lucide-react'
import {api} from './archive'
import {writeClipboard} from './clipboard'
import './knowledge-card.css'

// ---------- 内置 CTF 知识库（local op: knowledge-status / knowledge-search / knowledge-read） ----------
type KnowledgeFamily={name:string;count:number}
type KnowledgeStatus={
  available:boolean;
  root?:string;
  node_count?:number;
  family_count?:number;
  families?:KnowledgeFamily[];
  retrieval_mode?:string;
  schema_version?:number;
  error?:string;
}
type KnowledgeHit={id:string;title?:string;family?:string;summary?:string;score?:number;tags?:string[]}
type KnowledgeSearch={available:boolean;query?:string;count?:number;results?:KnowledgeHit[];error?:string}
type KnowledgeMeta={
  node_id?:string;
  title?:string;
  family?:string;
  confidence?:string|null;
  support?:number|null;
  truncated?:boolean;
  bytes?:number;
  fields?:string[];
}
type KnowledgeNode={
  available?:boolean;
  id:string;
  title?:string;
  family?:string;
  content?:string;
  meta?:KnowledgeMeta;
  error?:string;
}

const LIMIT='8'

function errText(err:unknown){
  if(typeof err==='string'&&err.trim())return err.trim()
  if(err&&typeof err==='object'&&'message' in err){
    const m=(err as {message?:unknown}).message
    if(typeof m==='string'&&m.trim())return m.trim()
  }
  return '未知错误'
}

export function KnowledgeCard(){
  const [statusData,setStatusData]=useState<KnowledgeStatus|null>(null)
  const [statusError,setStatusError]=useState('')
  const [statusLoading,setStatusLoading]=useState(true)
  const [statusTick,setStatusTick]=useState(0)

  const [query,setQuery]=useState('')
  const [family,setFamily]=useState('')

  const [busy,setBusy]=useState(false)
  const [hits,setHits]=useState<KnowledgeHit[]|null>(null)
  const [searchError,setSearchError]=useState('')
  const [searchInfo,setSearchInfo]=useState<{query:string;family:string}|null>(null)

  const [activeId,setActiveId]=useState('')
  const [reading,setReading]=useState<{id:string;title:string}|null>(null)
  const [open,setOpen]=useState<KnowledgeNode|null>(null)
  const [readError,setReadError]=useState('')
  const [copied,setCopied]=useState<''|'ok'|'fail'>('')

  const searchSeq=useRef(0)
  const readSeq=useRef(0)
  const copyTimer=useRef<number|undefined>(undefined)

  useEffect(()=>{
    let alive=true
    setStatusLoading(true)
    setStatusError('')
    api<KnowledgeStatus>('knowledge-status').then(res=>{
      if(!alive)return
      if(res&&res.available){
        setStatusData(res)
      }else{
        setStatusData(res??null)
        setStatusError((res&&res.error)||'知识库不可用')
      }
    }).catch(err=>{
      if(!alive)return
      setStatusData(null)
      setStatusError(errText(err))
    }).finally(()=>{
      if(alive)setStatusLoading(false)
    })
    return ()=>{alive=false}
  },[statusTick])

  useEffect(()=>()=>{
    searchSeq.current++
    readSeq.current++
    if(copyTimer.current!==undefined)window.clearTimeout(copyTimer.current)
  },[])

  const unavailable=!statusLoading&&(!!statusError||statusData?.available===false)
  const locked=unavailable||statusLoading
  const families=statusData&&statusData.available?statusData.families??[]:[]

  async function runSearch(e?:FormEvent<HTMLFormElement>){
    if(e)e.preventDefault()
    if(busy||locked)return
    const q=query.trim()
    if(!q){
      setSearchError('请输入机制或信号关键词')
      return
    }
    const seq=++searchSeq.current
    readSeq.current++
    setBusy(true)
    setSearchError('')
    setSearchInfo({query:q,family})
    setHits(null)
    setActiveId('')
    setReading(null)
    setOpen(null)
    setReadError('')
    setCopied('')
    try{
      const res=await api<KnowledgeSearch>('knowledge-search',q,family,LIMIT)
      if(seq!==searchSeq.current)return
      if(!res||res.available===false){
        setHits([])
        setSearchError((res&&res.error)||'知识库不可用')
        return
      }
      setHits((res.results||[]).slice(0,8))
    }catch(err){
      if(seq!==searchSeq.current)return
      setHits([])
      setSearchError(errText(err))
    }finally{
      if(seq===searchSeq.current)setBusy(false)
    }
  }

  async function openNode(hit:KnowledgeHit){
    if(locked||reading)return
    const seq=++readSeq.current
    setActiveId(hit.id)
    setOpen(null)
    setReadError('')
    setCopied('')
    setReading({id:hit.id,title:hit.title||hit.id})
    try{
      const res=await api<KnowledgeNode>('knowledge-read',hit.id)
      if(seq!==readSeq.current)return
      setReading(null)
      if(!res||res.available===false){
        setReadError((res&&res.error)||'知识库不可用')
        return
      }
      if(typeof res.content!=='string'){
        setReadError('未返回节点正文')
        return
      }
      setOpen(res)
    }catch(err){
      if(seq!==readSeq.current)return
      setReading(null)
      setReadError(errText(err))
    }
  }

  function collapse(){
    readSeq.current++
    setActiveId('')
    setReading(null)
    setOpen(null)
    setReadError('')
    setCopied('')
  }

  async function copyBody(text:string){
    if(!text)return
    const ok=await writeClipboard(text)
    setCopied(ok?'ok':'fail')
    if(copyTimer.current!==undefined)window.clearTimeout(copyTimer.current)
    copyTimer.current=window.setTimeout(()=>setCopied(''),1800)
  }

  return <section className="kc-card" aria-label="内置 CTF 知识库">
    <div className="kc-head">
      <h3>内置 CTF 知识库</h3>
      <span className="kc-stat" role="status" aria-live="polite" title={statusData?.root||undefined}>
        {statusLoading?'状态加载中…':statusError?'不可用':statusData?`原理节点 ${statusData.node_count??0} · ${statusData.family_count??0} 族`:'状态未知'}
      </span>
    </div>

    {statusError&&!statusLoading&&<p className="kc-state kc-bad" role="alert">
      知识库不可用：{statusError}
      <button type="button" className="kc-retry" onClick={()=>setStatusTick(n=>n+1)}>重新检测</button>
    </p>}

    <form className="kc-form" onSubmit={runSearch}>
      <input type="search" value={query} onChange={e=>setQuery(e.target.value)}
        placeholder="机制 / 信号关键词" aria-label="知识库搜索关键词"
        autoComplete="off" spellCheck={false} disabled={locked}/>
      <select value={family} onChange={e=>setFamily(e.target.value)}
        aria-label="原理族筛选" disabled={locked||busy}>
        <option value="">全部族</option>
        {families.map(f=><option key={f.name} value={f.name}>{f.name}（{f.count}）</option>)}
      </select>
      <button type="submit" className="kc-go" disabled={locked||busy}>
        <Search/>{busy?'搜索中…':'搜索'}
      </button>
    </form>

    {hits===null&&!busy&&!searchError&&!locked&&
      <p className="kc-hint">输入机制/信号关键词，例如 堆溢出 返回地址、RSA 共模</p>}

    {busy&&<p className="kc-state" role="status">正在检索…</p>}
    {searchError&&<p className="kc-state kc-bad" role="alert">{searchError}</p>}

    {hits!==null&&hits.length===0&&!busy&&!searchError&&
      <p className="kc-state kc-empty">无命中：知识库是机制/信号语言，试试换机制词</p>}

    {hits!==null&&hits.length>0&&<>
      <div className="kc-count">
        <span>命中 {hits.length} 条</span>
        {searchInfo&&<span>{searchInfo.query}{searchInfo.family?` · ${searchInfo.family}`:''}</span>}
      </div>
      <ul className="kc-list">
        {hits.map(hit=><li key={hit.id}>
          <button type="button" className="kc-hit" aria-pressed={activeId===hit.id} onClick={()=>openNode(hit)}>
            <span className="kc-hit-top">
              <b className="kc-hit-title">{hit.title||hit.id}</b>
              {hit.family&&<span className="kc-tag">{hit.family}</span>}
            </span>
            {hit.summary&&<span className="kc-hit-sum">{hit.summary}</span>}
          </button>
        </li>)}
      </ul>
    </>}

    {reading&&<div className="kc-reader kc-reader-loading" role="status">正在读取「{reading.title}」正文…</div>}
    {readError&&<p className="kc-state kc-bad" role="alert">读取失败：{readError}</p>}

    {open&&<section className="kc-reader" aria-label="知识节点正文">
      <div className="kc-reader-head">
        <div className="kc-reader-title">
          <b>{open.title||open.id}</b>
          {open.family&&<span className="kc-tag">{open.family}</span>}
        </div>
        <div className="kc-reader-actions">
          <button type="button" onClick={()=>copyBody(open.content||'')} disabled={!open.content}>
            {copied==='ok'?<Check/>:<Copy/>}{copied==='ok'?'已复制':copied==='fail'?'复制失败':'复制正文'}
          </button>
          <button type="button" onClick={collapse}>收起</button>
        </div>
      </div>
      <div className="kc-reader-meta">
        <span>
          {open.id}
          {open.meta?.bytes!=null?` · ${open.meta.bytes} 字节`:''}
          {open.meta?.confidence?` · 置信 ${open.meta.confidence}`:''}
          {open.meta?.support!=null?` · 支持度 ${open.meta.support}`:''}
        </span>
        {open.meta?.truncated&&<span className="kc-warn">正文超过 64KB，已截断</span>}
      </div>
      <pre className="kc-reader-body">{open.content||'（无正文）'}</pre>
    </section>}
  </section>
}

export default KnowledgeCard
