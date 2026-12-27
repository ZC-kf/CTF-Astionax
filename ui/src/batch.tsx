import {useMemo,useState} from 'react'
import {FolderOpen} from 'lucide-react'
import {api,type AttachDirResult} from './archive'
import {Modal} from './forms'
import {FolderPicker} from './folder-picker'
import './delivery.css'

export type BatchRow={task:string;category:string;title:string}
export type BatchFailure={row:number;task:string;reason:string}
export type BatchResult={created:string[];existing:string[];failed:BatchFailure[];total:number}
type Problem={row:number;task:string;reason:string}
type DuplicateSkip={row:number;task:string}
type BatchHistory={batch:number;kind:'first'|'retry';submitted:number;created:string[];existing:string[];skipped:DuplicateSkip[];failed:BatchFailure[]}
type AttachRun={run:number;total:number;attached:number;duplicates:number;inboxed:number;skipped:number}

type Parsed={format:'csv'|'json'|'none';rows:unknown[];problems:Problem[];error:string}
const validId=(s:string)=>/^[a-z0-9_-]{1,48}$/.test(s)
const noCtrl=(s:string)=>!Array.from(s).some(c=>{const n=c.codePointAt(0)??0;return n<32||n===127})
const textOk=(s:string,max:number)=>typeof s==='string'&&s.trim().length>0&&s.length<=max&&noCtrl(s)
const header=/^(题号|task)\s*[,，]\s*(分类|category)\s*[,，]\s*(题名|title)$/i

// 后端对同批重复题号只登记首次出现并静默跳过；这里按同一规则（先校验行，再判重）把跳过项显式列出。
function duplicateRows(rows:unknown[],badRows:Set<number>):DuplicateSkip[]{
 const seen=new Set<string>(),out:DuplicateSkip[]=[]
 rows.forEach((raw,i)=>{
   const row=i+1
   if(badRows.has(row))return
   if(!raw||typeof raw!=='object'||Array.isArray(raw))return
   const task=(raw as Record<string,unknown>).task
   if(typeof task!=='string'||!validId(task))return
   if(seen.has(task))out.push({row,task})
   else seen.add(task)
 })
 return out
}

function checkRow(row:number,task:string,category:string,title:string):Problem|null{
 if(!validId(task))return {row,task,reason:'题号须为 1–48 位小写字母、数字、短横线或下划线'}
 if(!textOk(category,128))return {row,task,reason:'分类不能为空，不超过 128 字，且不含控制字符'}
 if(!textOk(title,768))return {row,task,reason:'题名不能为空，不超过 768 字，且不含控制字符'}
 return null
}

export function parseBatchInput(text:string):Parsed{
 const src=text.trim()
 if(!src)return {format:'none',rows:[],problems:[],error:''}
 if(src.startsWith('[')){
   let data:unknown
   try{data=JSON.parse(src)}catch{return {format:'json',rows:[],problems:[],error:'JSON 解析失败，请检查括号、引号和逗号。'}}
   if(!Array.isArray(data))return {format:'json',rows:[],problems:[],error:'批量登记 JSON 须为数组：[{"task":"题号","category":"分类","title":"题名"}]'}
   const problems:Problem[]=[]
   data.forEach((item,i)=>{
     const row=i+1
     if(!item||typeof item!=='object'||Array.isArray(item)){problems.push({row,task:'',reason:'每行须为 {task, category, title} 对象'});return}
     const rec=item as Record<string,unknown>
     const keys=Object.keys(rec)
     const task=typeof rec.task==='string'?rec.task:''
     if(keys.some(k=>!['task','category','title'].includes(k))||typeof rec.task!=='string'||typeof rec.category!=='string'||typeof rec.title!=='string'){
       problems.push({row,task,reason:'每行须为 {task, category, title} 对象（仅这三个字符串字段）'});return
     }
     const problem=checkRow(row,rec.task,rec.category,rec.title)
     if(problem)problems.push(problem)
   })
   return {format:'json',rows:data,problems,error:''}
 }
 const rows:BatchRow[]=[]
 const problems:Problem[]=[]
 let first=true
 for(const raw of src.split(/\r?\n/)){
   const line=raw.trim()
   if(!line)continue
   if(first&&header.test(line.replace(/，/g,','))){first=false;continue}
   first=false
   const parts=line.split(',')
   const row=rows.length+1
   if(parts.length<3){
     const task=(parts[0]??'').trim()
     rows.push({task,category:(parts[1]??'').trim(),title:(parts[2]??'').trim()})
     problems.push({row,task,reason:'列数不足，每行应为 题号,分类,题名'})
     continue
   }
   const task=parts[0].trim(),category=parts[1].trim(),title=parts.slice(2).join(',').trim()
   rows.push({task,category,title})
   const problem=checkRow(row,task,category,title)
   if(problem)problems.push(problem)
 }
 return {format:'csv',rows,problems,error:''}
}

export function BatchTasks({contest,close,reload,notify}:{contest:string;close:()=>void;reload:()=>Promise<void>;notify:(msg:string)=>void}){
 const [text,setText]=useState('')
 const [result,setResult]=useState<BatchResult>()
 const [busy,lock]=useState(false)
 const [error,warn]=useState('')
 const [dir,setDir]=useState('')
 const [target,setTarget]=useState('')
 const [attached,setAttached]=useState<AttachDirResult>()
 const [dirBusy,lockDir]=useState(false)
 const [dirError,warnDir]=useState('')
 const [picking,setPicking]=useState(false)
 const [history,setHistory]=useState<BatchHistory[]>([])
 const [skipped,setSkipped]=useState<DuplicateSkip[]>([])
 const [sentRows,setSentRows]=useState<unknown[]>([])
 const [attachRuns,setAttachRuns]=useState<AttachRun[]>([])
 const parsed=useMemo(()=>parseBatchInput(text),[text])
 const rows=parsed.rows
 const bad=parsed.problems.length
 const ok=rows.length-bad
 const badRows=useMemo(()=>new Set(parsed.problems.map(p=>p.row)),[parsed.problems])
 const dups=useMemo(()=>duplicateRows(rows,badRows),[rows,badRows])
 async function submit(){
   if(busy||!rows.length||parsed.error)return
   lock(true);warn('')
   try{
     const payload=rows
     const out=await api<BatchResult>('batch-tasks',contest,JSON.stringify(payload))
     const sk=duplicateRows(payload,badRows)
     setResult(out);setSkipped(sk);setSentRows(payload)
     setHistory(prev=>[...prev,{batch:prev.length+1,kind:'first',submitted:payload.length,created:out.created,existing:out.existing,skipped:sk,failed:out.failed}])
     try{await reload()}catch{}
     notify('批量登记完成：新建 '+out.created.length+'，已存在 '+out.existing.length+'，跳过（同批重复） '+sk.length+'，失败 '+out.failed.length+'。')
   }catch(e){warn(String(e))}
   finally{lock(false)}
 }
 // 只重提上一批失败行：按失败行号从上次提交的原样行取回，不重复提交成功/已存在/跳过行。
 async function retryFailed(){
   if(busy||!result||!result.failed.length)return
   const items:unknown[]=[]
   for(const f of result.failed){
     const row=sentRows[f.row-1]
     if(row!==undefined)items.push(row)
   }
   if(!items.length){warn('没有可重试的失败行：原提交行已变更，请重新粘贴内容。');return}
   lock(true);warn('')
   try{
     const out=await api<BatchResult>('batch-tasks',contest,JSON.stringify(items))
     const sk=duplicateRows(items,new Set())
     setResult(out);setSkipped(sk);setSentRows(items)
     setHistory(prev=>[...prev,{batch:prev.length+1,kind:'retry',submitted:items.length,created:out.created,existing:out.existing,skipped:sk,failed:out.failed}])
     try{await reload()}catch{}
     notify('重试失败行完成：本次提交 '+items.length+' 行，新建 '+out.created.length+'，已存在 '+out.existing.length+'，失败 '+out.failed.length+'。')
   }catch(e){warn(String(e))}
   finally{lock(false)}
 }
 function change(value:string){setText(value);setResult(undefined);setHistory([]);setSkipped([]);setSentRows([]);warn('')}
 async function importDirectory(){
   if(dirBusy||busy||!dir.trim())return
   lockDir(true);warnDir('')
   try{
     const payload:Record<string,string>={dir:dir.trim()}
     if(target.trim())payload.task=target.trim()
     const out=await api<AttachDirResult>('batch-attach-dir',contest,JSON.stringify(payload))
     setAttached(out)
     setAttachRuns(prev=>[...prev,{run:prev.length+1,total:out.total,attached:out.attached.length,duplicates:out.duplicates.length,inboxed:out.inboxed.length,skipped:out.skipped.length}])
     try{await reload()}catch{}
     notify('附件目录导入完成：入档 '+out.attached.length+'，重复 '+out.duplicates.length+'，进收件箱 '+out.inboxed.length+'，跳过 '+out.skipped.length+'。')
   }catch(e){warnDir(String(e))}
   finally{lockDir(false)}
 }
 return <><Modal title="批量登记题目" close={()=>{if(!busy)close()}}>
  <div className="batchbox">
   <p>粘贴 CSV（每行：题号,分类,题名，可含表头）或 JSON 数组（如 [&#123;"task":"t1","category":"web","title":"题名"&#125;]）。先预览解析行数与非法行，再开始登记。</p>
   <label>批量内容<textarea aria-label="批量登记内容" className="batchinput" rows={8} value={text} maxLength={1024*1024} spellCheck={false} onChange={e=>change(e.target.value)} placeholder={'a1,web,测试题一\na2,crypto,测试题二'}/></label>
   {parsed.error&&<p role="alert">{parsed.error}</p>}
   {!result&&!parsed.error&&!!text.trim()&&
     <div className="batchpreview">
       <p role="status">解析 {rows.length} 行（{parsed.format==='json'?'JSON 数组':'CSV'}），可登记 {ok} 行，非法 {bad} 行。</p>
       {dups.length>0&&<p className="dlv-warn">同批重复题号 {dups.length} 行：{dups.map(d=>'第 '+d.row+' 行 · '+d.task).join('；')}（登记时只处理首次出现，其余记为跳过，不重复建题）。</p>}
       {bad>0&&<div className="batchproblems"><b>非法行预览（最终以登记结果为准）：</b>
         <ul>{parsed.problems.map(p=><li key={p.row}>第 {p.row} 行{p.task?' · '+p.task:''}：{p.reason}</li>)}</ul>
       </div>}
     </div>}
   {result&&<div className="batchresult">
     <p role="status">登记结果：共 {result.total} 行，新建 {result.created.length}，已存在 {result.existing.length}，失败 {result.failed.length}。</p>
     <p className="dlv-summary">本批汇总：实际登记 {result.created.length} · 冲突/已存在 {result.existing.length} · 跳过（同批重复） {skipped.length} · 失败 {result.failed.length}</p>
     <table>
       <thead><tr><th>结果</th><th>数量</th><th>题号</th></tr></thead>
       <tbody>
         <tr><td>新建（created）</td><td>{result.created.length}</td><td>{result.created.length?result.created.join('、'):'—'}</td></tr>
         <tr><td>已存在（existing）</td><td>{result.existing.length}</td><td>{result.existing.length?result.existing.join('、'):'—'}</td></tr>
         <tr><td>跳过（skipped · 同批重复）</td><td>{skipped.length}</td><td>{skipped.length?skipped.map(s=>'第 '+s.row+' 行 · '+s.task).join('、'):'—'}</td></tr>
       </tbody>
     </table>
     {result.failed.length>0&&<table className="batchfailed">
       <thead><tr><th>失败（failed）行号</th><th>题号</th><th>原因</th></tr></thead>
       <tbody>{result.failed.map(f=><tr key={f.row}><td>{f.row}</td><td>{f.task||'—'}</td><td>{f.reason}</td></tr>)}</tbody>
     </table>}
     {history.length>0&&<div className="dlv-panel">
       <b>批次差异（本窗口内 {history.length} 批）</b>
       <table className="dlv-table">
         <thead><tr><th>批次</th><th>方式</th><th>提交</th><th>新建</th><th>已存在</th><th>跳过</th><th>失败</th></tr></thead>
         <tbody>{history.map(h=><tr key={h.batch}><td>第 {h.batch} 批</td><td>{h.kind==='retry'?'重试失败行':'首次登记'}</td><td>{h.submitted}</td><td>{h.created.length}</td><td>{h.existing.length}</td><td>{h.skipped.length}</td><td>{h.failed.length}</td></tr>)}</tbody>
       </table>
       <p className="hint">重试只提交上一批失败行，不重复提交已成功/已存在/跳过的行；已存在题目的修订历史不变，新建题目从修订 0 起。</p>
     </div>}
   </div>}
   <section className="attachdir">
     <h3>或从附件目录导入</h3>
     <p className="hint">读取本机工作区之外的附件目录顶层普通文件：文件名可推断为本题赛事题号的直接入档为附件，其余送入收件箱待归档；相同内容的文件不会重复建档。</p>
     <div className="attachgrid">
       <label>附件目录路径<div className="field-with-button"><input aria-label="附件目录路径" value={dir} spellCheck={false} onChange={e=>{setDir(e.target.value);setAttached(undefined);setAttachRuns([]);warnDir('')}} placeholder="例如 D:\资料\题面与附件"/><button type="button" onClick={()=>setPicking(true)}><FolderOpen/>浏览文件夹</button></div></label>
       <label>目标题号（可选）<input aria-label="附件目标题号" value={target} spellCheck={false} onChange={e=>{setTarget(e.target.value);setAttached(undefined);setAttachRuns([]);warnDir('')}} placeholder="留空按文件名推断"/></label>
       <button type="button" disabled={dirBusy||busy||!dir.trim()} onClick={()=>void importDirectory()}>{dirBusy?'导入中…':'导入附件目录'}</button>
     </div>
     {dirError&&<p role="alert">{dirError}</p>}
     {attached&&<div className="attachresult">
       <p role="status">导入结果：共 {attached.total} 个文件，入档 {attached.attached.length}，重复 {attached.duplicates.length}，进收件箱 {attached.inboxed.length}，跳过 {attached.skipped.length}。</p>
       <table>
         <thead><tr><th>结果</th><th>数量</th><th>明细</th></tr></thead>
         <tbody>
           <tr><td>入档（attached）</td><td>{attached.attached.length}</td><td>{attached.attached.length?attached.attached.map(a=>a.file+' → '+a.task+' · r'+a.revision).join('；'):'—'}</td></tr>
           <tr><td>重复（duplicates）</td><td>{attached.duplicates.length}</td><td>{attached.duplicates.length?attached.duplicates.map(d=>d.file+' → '+d.task).join('；'):'—'}</td></tr>
           <tr><td>进收件箱（inboxed）</td><td>{attached.inboxed.length}</td><td>{attached.inboxed.length?attached.inboxed.map(i=>i.file+' · '+i.id.slice(0,12)).join('；'):'—'}</td></tr>
           <tr><td>跳过（skipped）</td><td>{attached.skipped.length}</td><td>{attached.skipped.length?attached.skipped.map(s=>s.file+' · '+s.reason).join('；'):'—'}</td></tr>
         </tbody>
       </table>
       {attached.attached.length>0&&<p className="hint">本次修订历史：{attached.attached.map(a=>a.task+' → 新增 r'+a.revision+'（'+a.file+'）').join('；')}。既有入档文件不改写，重复文件不新增修订。</p>}
       {attached.skipped.length>0&&<div className="dlv-actions">
         <button type="button" disabled={dirBusy||busy||!dir.trim()} onClick={()=>void importDirectory()}>{dirBusy?'重试中…':'重试跳过文件（重新扫描目录）'}</button>
         <small className="hint">重试会重新扫描同一目录：已入档文件记为重复、收件箱编号不变，仅上次未入档或仍跳过的文件会再次尝试。</small>
       </div>}
       {attached.skipped.length>0&&<table className="batchfailed">
         <thead><tr><th>跳过文件</th><th>原因</th></tr></thead>
         <tbody>{attached.skipped.map(s=><tr key={s.file}><td>{s.file}</td><td>{s.reason}</td></tr>)}</tbody>
       </table>}
       {attachRuns.length>0&&<div className="dlv-panel">
         <b>导入批次差异（本窗口内 {attachRuns.length} 批）</b>
         <table className="dlv-table">
           <thead><tr><th>批次</th><th>文件数</th><th>入档</th><th>重复</th><th>进收件箱</th><th>跳过</th></tr></thead>
           <tbody>{attachRuns.map(r=><tr key={r.run}><td>第 {r.run} 批</td><td>{r.total}</td><td>{r.attached}</td><td>{r.duplicates}</td><td>{r.inboxed}</td><td>{r.skipped}</td></tr>)}</tbody>
         </table>
       </div>}
     </div>}
   </section>
   {error&&<p role="alert">{error}</p>}
   <footer>
     {!result
       ?<><button type="button" disabled={busy} onClick={close}>取消</button>
         <button type="button" className="primary" disabled={busy||!rows.length||!!parsed.error} onClick={()=>void submit()}>{busy?'登记中…':'开始登记'}</button></>
       :<>
         {result.failed.length>0&&<button type="button" disabled={busy} onClick={()=>void retryFailed()}>{busy?'重试中…':'重试失败行（'+result.failed.length+'）'}</button>}
         <button type="button" className="primary" disabled={busy} onClick={close}>完成</button>
       </>}
   </footer>
  </div>
 </Modal>
 {picking&&<FolderPicker title="选择附件目录" initial={dir} confirmLabel="使用此文件夹" onCancel={()=>setPicking(false)} onPick={p=>{setDir(p);setAttached(undefined);setAttachRuns([]);warnDir('');setPicking(false)}}/>}
 </>
}
