import {useState} from 'react'
import {api,time,type Usage,type Contest} from './archive'
import {Modal} from './forms'

const sources={vendor:'服务商账单',organization:'组织账单',harness:'外部客户端汇总'}
const states={matched:'相符',unallocated:'未分摊',excess:'本地实付较高',pending:'待核对',withdrawn:'已撤回'}
type Statement={id:string;source:keyof typeof sources;account:string;provider:string;currency:string;amount:string;start_ms:number;end_ms:number;enabled:boolean}
export type Comparison={history:{version:number;saved_ms:number;amount:string}[];statement:Statement;version:number;saved_ms:number;matched_amount:string|null;difference:string|null;status:keyof typeof states;matched_requests:number;overlap:boolean;estimates:number;unknown:number;undated:number;time_conflicts:number;disputed:number;unstructured:number}
type Editor={previous?:Statement;withdraw:boolean;key:string;rev:number}
type Props={contest:Contest;usage:Usage;refresh:()=>void;saveCsv:()=>void}

export function Statements({contest,usage,refresh,saveCsv}:Props){
 const rows=usage.statements??[]
 const [editor,edit]=useState<Editor>()
 const [search,filter]=useState('')
 const [busy,lock]=useState(false)
 const [error,warn]=useState('')
 const [provider,setProvider]=useState('')
 const [account,setAccount]=useState('')
 const visible=rows.filter(r=>{
    const s=r.statement
    const text=[s.id,s.provider,s.account,s.currency,sources[s.source],states[r.status],time(s.start_ms),time(s.end_ms)].join(' ').toLowerCase()
    return search.trim().toLowerCase().split(/\s+/).every(v=>text.includes(v))
 })
 const accounts=Array.from(new Map(usage.breakdown.map(r=>[r.provider+' / '+r.account,r])).entries())
 function open(previous?:Statement,withdraw=false){
    edit({previous,withdraw,rev:contest.event_revision,key:crypto.randomUUID()})
    setProvider('');setAccount('');warn('')
 }
 const prior=editor?.previous
 async function submit(form:HTMLFormElement){
    if(!editor||busy)return
    const data=new FormData(form)
    const field=(name:string)=>String(data.get(name)??'').trim()
    const amount=field('amount')
    const item=prior?{...prior,enabled:!editor.withdraw,amount:editor.withdraw?prior.amount:amount}:{
        id:field('id'),provider,account,currency:field('currency'),amount,source:field('source'),enabled:true,
        start_ms:new Date(field('start')).getTime(),end_ms:new Date(field('end')).getTime()
    }
    if(!prior&&rows.some(r=>r.statement.id===item.id)){warn('编号已使用。请修订原记录或更换编号。');return}
    if(!(item.start_ms<item.end_ms&&item.end_ms<=Date.now())){warn('请填写已结束的账期，结束时刻需晚于开始时刻。');return}
    lock(true);warn('')
    try{
       await api('statement',contest.id,JSON.stringify(item),editor.key,String(editor.rev))
       edit(undefined);filter('');refresh()
    }catch(e){warn(String(e))}finally{lock(false)}
 }
 return <section className="statements">
   <header><h2>账期核对</h2><div className="actions">
    {rows.length>0&&<button onClick={saveCsv}>导出账期 CSV</button>}
    <button onClick={()=>open()}>登记汇总账单</button>
   </div></header>
   <p className="hint">汇总金额只用于核对，不计入本场实付或官方 API 自动计费。差额为汇总金额减去同账户、同币种、账期内可匹配的逐题实付，可能包含场外费用。</p>
   {rows.length>1&&<div className="toolbar"><input aria-label="筛选账期" placeholder="编号、账户、来源、币种、日期、状态" value={search} onChange={e=>filter(e.target.value)}/><small>显示 {visible.length} / {rows.length} 份，导出包含全部</small></div>}
   {visible.map(r=>{
     const s=r.statement
     const gaps=[r.overlap&&'与其他账期重叠',r.undated>0&&r.undated+' 次缺计费时间',r.time_conflicts>0&&r.time_conflicts+' 次计费时间不一致',
       r.estimates>0&&r.estimates+' 次只有估算',r.unknown>0&&r.unknown+' 次费用未知',r.disputed>0&&r.disputed+' 次请求冲突',r.unstructured>0&&'全场 '+r.unstructured+' 份原件未对账'].filter(Boolean)
     return <div key={s.id} className="wallet">
       <header><strong>{s.id}　{s.provider} / {s.account} · {sources[s.source]}</strong>
        <b className={r.status==='pending'||r.status==='excess'?'trouble':''}>{states[r.status]}</b></header>
       <small>{time(s.start_ms)} 至 {time(s.end_ms)}（不含）　版本 {r.version} · 登记于 {time(r.saved_ms)}</small>
       <p>账单 {s.currency} {s.amount}{s.enabled&&<>　已匹配 {r.matched_requests} 次实付 {r.matched_amount}　差额 <strong>{r.difference}</strong></>}</p>
       {!!r.history?.length&&<details><summary>查看历史金额（{r.history.length}）</summary>
         {r.history.map(v=><p key={v.version}>版本 {v.version}　{time(v.saved_ms)}　{s.currency} {v.amount}</p>)}
       </details>}
       {s.enabled&&<>
         {gaps.length>0&&<p className="trouble">差额仅供核对。{gaps.join('，')}。</p>}
         <div className="actions"><button aria-label={'修订金额 '+s.id} onClick={()=>open(s)}>修订金额</button>
         <button aria-label={'撤回账单 '+s.id} onClick={()=>open(s,true)}>撤回</button></div>
       </>}
     </div>
   })}
   {editor&&<Modal title={editor.withdraw?'撤回汇总账单':prior?'修订汇总金额':'登记汇总账单'} close={()=>{if(!busy)edit(undefined)}}>
    <form className="statementform" onSubmit={e=>{e.preventDefault();void submit(e.currentTarget)}}>
     <fieldset disabled={busy}>
     {prior?<><p>{prior.id}　{prior.provider} / {prior.account}　{prior.currency} {prior.amount}</p>
      <p>{time(prior.start_ms)} 至 {time(prior.end_ms)}（不含）</p>
      <p>{editor.withdraw?'撤回后停止核对，历史保留。再次登记需换新编号。':'只更新汇总金额。账期或账户有误时请撤回后重新登记。'}</p></>:<>
       <p className="hint">手工抄录同一账户的总额，覆盖所有模型。请仅填短别名，勿填真实账号、网址或凭据。</p>
       {accounts.length>0&&<label>从本地用量填入<select defaultValue="" onChange={e=>{
         const r=accounts.find(([name])=>name===e.target.value)?.[1]
         setProvider(r?.provider??'');setAccount(r?.account??'')
       }}><option value="">手动填写</option>{accounts.map(([name])=><option key={name}>{name}</option>)}</select></label>}
       <div className="profilefields">
        <label>账单编号<input name="id" required maxLength={48} pattern={'[a-z0-9_\\-]{1,48}'}/></label>
        <label>汇总来源<select name="source">{Object.entries(sources).map(([v,k])=><option value={v} key={v}>{k}</option>)}</select></label>
        <label>服务商编号<input required maxLength={48} pattern={'[a-z0-9_\\-]{1,48}'} value={provider} onChange={e=>setProvider(e.target.value)}/></label>
        <label>账户别名<input required maxLength={48} pattern={'[a-z0-9_\\-]{1,48}'} value={account} onChange={e=>setAccount(e.target.value)}/></label>
        <label>账期开始（含）<input required type="datetime-local" step="1" name="start"/></label>
        <label>账期结束（不含）<input required type="datetime-local" step="1" name="end"/></label>
       </div>
      </>}
      {!editor.withdraw&&<div className="profilefields">
       <label>账单币种<input name="currency" defaultValue={prior?.currency??'CNY'} readOnly={!!prior} required pattern="[A-Z]{3}" maxLength={3}/></label>
       <label>汇总金额<input name="amount" inputMode="decimal" defaultValue={prior?.amount} required pattern="[0-9]+([.][0-9]{1,6})?" placeholder="最多六位小数"/></label>
      </div>}
      {!prior&&<p className="hint">按本机时区填写。逐次请求需有 billed_ms 计费时间，导入时间不参与匹配。</p>}
      {error&&<p role="alert">{error}</p>}
      <footer><button type="button" onClick={()=>edit(undefined)}>取消</button><button className="primary">{editor.withdraw?'确认撤回账单':'保存汇总账单'}</button></footer>
     </fieldset>
    </form>
   </Modal>}
 </section>
}
