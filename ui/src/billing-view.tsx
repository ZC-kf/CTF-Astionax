import {useCallback,useEffect,useMemo,useState} from 'react'
import {RefreshCw,Wallet as WalletIcon} from 'lucide-react'
import {api,time,type BillingOverview,BillingPricing,BillingOfficialInterface,BalanceWallet,ModelsBalance} from './archive'

// ---------- 第 37 条：官方接口余额聚合 / 自动计费 / 厂商参考价目 ----------
const errText=(e:unknown)=>e instanceof Error?e.message:String(e??'未知错误')
const microsText=(n:number)=>Number.isFinite(n)?(n/1e6).toLocaleString('zh-CN',{maximumFractionDigits:6}):'—'

function gotoModels(){
 window.dispatchEvent(new CustomEvent('ccb-goto',{detail:{page:'settings',tab:'models'}}))
}

const SCALE=1000000n
function parseAmount(raw:string|number|undefined|null):bigint|null{
 if(raw==null)return null
 const text=String(raw).trim()
 if(!/^-?\d+(\.\d+)?$/.test(text))return null
 const neg=text.startsWith('-')
 const [whole,frac='']=text.replace('-','').split('.')
 try{
  const n=BigInt(whole)*SCALE+BigInt((frac+'000000').slice(0,6))
  return neg?-n:n
 }catch{return null}
}
function formatScaled(n:bigint){
 const neg=n<0n;const abs=neg?-n:n
 const whole=abs/SCALE
 const frac=(abs%SCALE).toString().padStart(6,'0').replace(/0+$/,'')
 return (neg?'-':'')+whole.toString()+(frac?'.'+frac:'')
}
function sumAmounts(list:{total?:string|number;amount?:string|number}[]){
 let sum=0n;let ok=false
 for(const item of list){
  const raw=item.total??item.amount
  const n=parseAmount(raw)
  if(n!==null){sum+=n;ok=true}
 }
 return ok?formatScaled(sum):null
}

type Agg={currency:string;total:string;accounts:number;providers:string[];wallets:string[]}
type BalanceInterfaceRow={
 interface_id?:string;alias?:string;provider?:string;provider_label?:string;key_fp?:string;wallet_group_id?:string;
 status?:string;status_label?:string;detail?:string;balances?:{currency:string;total:string;granted?:string;topped_up?:string}[];
 low_balance?:boolean|null;shared_by?:number;shared?:boolean;stale?:boolean;cached?:boolean;[key:string]:unknown;
}
type BalanceWalletGroup={
 wallet_group_id?:string;provider?:string;provider_label?:string;dedupe?:string;aliases?:string[];interface_ids?:string[];
 merged_wallets?:number;merged_interfaces?:number;merged_reason?:string;status?:string;status_label?:string;
 balances?:{currency:string;total:string;granted?:string;topped_up?:string}[];low_balance?:boolean|null;counted?:boolean;[key:string]:unknown;
}
type BalanceDeduped={interfaces?:number;wallets?:number;wallet_groups?:number;merged_wallets?:number;merged_keys?:number;policy?:string;notes?:string[]}
type BalanceSummaryFields={
 total?:Record<string,string|number>|null;total_cny?:number|null;total_cny_text?:string|null;has_cny_balance?:boolean;low?:boolean;low_threshold_cny?:number;
 wallet_groups?:BalanceWalletGroup[];interfaces?:BalanceInterfaceRow[];deduped?:BalanceDeduped|null;
}
const balanceExtras=(data?:ModelsBalance):BalanceSummaryFields=>data&&typeof data==='object'?data as unknown as BalanceSummaryFields:{}
const balanceGroupKey=(w:BalanceWallet)=>{
 const id=(w as Record<string,unknown>).wallet_group_id
 return typeof id==='string'&&id?id:`wallet:${w.provider||''}`
}
function normalizeAggregates(data:ModelsBalance|undefined,wallets:BalanceWallet[]):Agg[]{
 const out=new Map<string,Agg>()
 const add=(currency:string,total:string,providers:string[]=[],walletNames:string[]=[],accounts?:number)=>{
  const key=currency||'—'
  const cur=out.get(key)??{currency:key,total:'0',accounts:0,providers:[],wallets:[]}
  cur.total=total||cur.total
  for(const p of providers)if(p&&!cur.providers.includes(p))cur.providers.push(p)
  for(const w of walletNames)if(w&&!cur.wallets.includes(w))cur.wallets.push(w)
  if(accounts!=null)cur.accounts=accounts
  out.set(key,cur)
 }
 const raw=data?.aggregates
 if(Array.isArray(raw)){
  for(const item of raw){
   if(!item||typeof item!=='object')continue
   const currency=String((item as {currency?:unknown}).currency??'—')
   const totalRaw=(item as {total?:unknown}).total??(item as {amount?:unknown}).amount
   const total=totalRaw==null?'':String(totalRaw)
   const providers=Array.isArray((item as {providers?:unknown}).providers)?((item as {providers?:unknown[]}).providers as unknown[]).map(String):[]
   const ws=Array.isArray((item as {wallets?:unknown}).wallets)?((item as {wallets?:unknown[]}).wallets as unknown[]).map(String):[]
   const accountsRaw=(item as {accounts?:unknown}).accounts
   // 新口径 accounts 为去重钱包账户数组（同厂商多 Key 已合并，只计一次）；旧口径为数字
   const accounts=Array.isArray(accountsRaw)?accountsRaw.length:(typeof accountsRaw==='number'?accountsRaw:undefined)
   add(currency,total,providers,ws,accounts)
  }
 }
 if(raw&&!Array.isArray(raw)&&typeof raw==='object'){
  for(const [currency,total] of Object.entries(raw)){
   if(total==null||typeof total==='object')continue
   add(currency,String(total))
  }
 }
 if(!out.size){
  // 后端未返回 aggregates 时按去重钱包组如实合计（同一钱包组只计一次，不伪造）
  const seen=new Set<string>()
  for(const w of wallets){
   if(!w||w.status!=='ok'||!Array.isArray(w.balances))continue
   const gk=balanceGroupKey(w)
   for(const b of w.balances){
    if(!b||!b.currency)continue
    const mark=gk+'|'+b.currency
    if(seen.has(mark))continue
    seen.add(mark)
    const key=b.currency
    const cur=out.get(key)??{currency:key,total:'0',accounts:0,providers:[],wallets:[]}
    const existing=parseAmount(cur.total)??0n
    const addN=parseAmount(b.total)??0n
    cur.total=formatScaled(existing+addN)
    out.set(key,cur)
   }
  }
  for(const cur of out.values()){
   const groups=new Map<string,BalanceWallet>()
   for(const w of wallets){
    if(!w||w.status!=='ok'||!(w.balances??[]).some(b=>b.currency===cur.currency))continue
    const gk=balanceGroupKey(w)
    if(!groups.has(gk))groups.set(gk,w)
   }
   const related=[...groups.values()]
   cur.accounts=related.length
   cur.providers=[...new Set(related.map(w=>w.provider_label||w.provider||'未知平台'))]
   cur.wallets=related.map(w=>`${w.provider_label||w.provider||'未知平台'}${w.aliases&&w.aliases.length?' / '+w.aliases.join('、'):''}`)
  }
 }
 // 补全展示用的来源信息（按钱包组去重，避免同厂商多 Key 重复计数）
 for(const cur of out.values()){
  if(!cur.accounts){
   const groups=new Map<string,BalanceWallet>()
   for(const w of wallets){
    if(!w||w.status!=='ok'||!(w.balances??[]).some(b=>b.currency===cur.currency))continue
    const gk=balanceGroupKey(w)
    if(!groups.has(gk))groups.set(gk,w)
   }
   const related=[...groups.values()]
   if(related.length){cur.accounts=related.length;cur.providers=[...new Set(related.map(w=>w.provider_label||w.provider||'未知平台'))];cur.wallets=related.map(w=>`${w.provider_label||w.provider||'未知平台'}${w.aliases&&w.aliases.length?' / '+w.aliases.join('、'):''}`)}
  }
 }
 return [...out.values()].sort((a,b)=>a.currency.localeCompare(b.currency))
}
function maskFp(fp?:string){
 if(!fp)return '—'
 if(fp.length<=8)return fp.slice(0,2)+'••••'
 return fp.slice(0,4)+'••••'+fp.slice(-4)
}
const statusBad=(s:string)=>!['ok'].includes(s)
const statusTextOf=(w:BalanceWallet)=>{
 if(w.status_label)return w.status_label
 switch(w.status){
  case 'ok':return '余额已更新'
  case 'no_key':return '未保存密钥'
  case 'unsupported':return '暂不支持自动查询'
  case 'auth':return '认证失败'
  case 'timeout':return '查询超时'
  case 'network':return '网络错误'
  default:return w.status||'未知状态'
 }
}

// ---------- 官方余额聚合（用量与费用 → 官方余额） ----------
export function BalancePane(){
 const [data,setData]=useState<ModelsBalance>()
 const [problem,setProblem]=useState('')
 const [loading,setLoading]=useState(false)
 const [note,setNote]=useState('')
 const load=useCallback(async(force=true)=>{
  setLoading(true);setNote('');setProblem('')
  try{
   const v=await api<ModelsBalance>('models-balance',JSON.stringify(force?{force:true}:{}))
   if(!v||typeof v!=='object'||v.ok===false){
    setData(undefined);setProblem(v?.error||'后台未返回官方余额结果')
    return
   }
   setData(v)
   if(force&&v.now_ms)setNote('已强制向官方接口查询（'+time(v.now_ms)+'）。')
  }catch(e){
   setData(undefined);setProblem(errText(e))
  }finally{setLoading(false)}
 },[])
 useEffect(()=>{void load(true)},[load])

 const wallets=useMemo(()=>Array.isArray(data?.wallets)?data!.wallets.filter((w):w is BalanceWallet=>!!w&&typeof w==='object'):[],[data])
 const aggregates=useMemo(()=>normalizeAggregates(data,wallets),[data,wallets])
 const extras=useMemo(()=>balanceExtras(data),[data])
 const walletGroups=useMemo(()=>Array.isArray(extras.wallet_groups)?extras.wallet_groups:[],[extras])
 const ifaceRows=useMemo(()=>Array.isArray(extras.interfaces)?extras.interfaces:[],[extras])
 const deduped=extras.deduped&&typeof extras.deduped==='object'?extras.deduped:undefined
 const totalCny=typeof extras.total_cny==='number'&&Number.isFinite(extras.total_cny)?extras.total_cny:null
 const hasCny=extras.has_cny_balance===true&&totalCny!=null
 const low=extras.low===true
 const lowEdge=typeof extras.low_threshold_cny==='number'?extras.low_threshold_cny:5
 const totalEntries=extras.total&&typeof extras.total==='object'&&!Array.isArray(extras.total)?Object.entries(extras.total):[]
 const failing=wallets.filter(w=>statusBad(w.status))
 const hasWallet=wallets.length>0

 return <section className="balance-pane" aria-label="官方接口余额">
  <header>
   <h2>官方接口余额聚合</h2>
   <div className="actions">
    <button type="button" disabled={loading} onClick={()=>void load(true)}>{loading?<><RefreshCw className="pq-spin"/>正在查询官方余额…</>:'刷新余额'}</button>
    <button type="button" className="plain" onClick={gotoModels}>去「设置 → 模型中心 → API 接入」</button>
   </div>
  </header>
  <p className="hint">实时查询各官方 API 接口余额（models-balance force）：逐接口列示各自余额；聚合总额按<b>去重钱包</b>口径计算——同一 Key 指纹只算 1 个钱包，同厂商不同 Key 无法区分钱包时按厂商并成 1 个钱包只计一次（取首个成功读数），绝不重复累加；失败/未知余额不按 0 计入，不伪造。</p>
  {problem
   ?<div className="notice" role="alert"><span>官方余额读取失败：{problem}</span><button type="button" onClick={()=>void load(true)}>重试读取余额</button></div>
   :!data&&loading?<p className="hint">正在查询官方接口余额…</p>
   :data&&!hasWallet?<div className="balance-empty">
     <p>尚未检测到可查询余额的官方 API 接口。请先到「设置 → 模型中心 → API 接入」保存官方接口与 API 密钥；DeepSeek 等官方接口保存后会自动在此聚合余额。</p>
     <div className="actions"><button type="button" className="primary" onClick={gotoModels}>打开设置 → 模型中心 → API 接入</button></div>
    </div>
   :data&&<>
    <div className={'balance-summary'+(low?' low':'')} data-low={low?'true':'false'} data-has-cny={hasCny?'true':'false'} style={{border:'1px solid var(--line)',borderRadius:6,padding:'8px 10px',margin:'10px 0',display:'flex',flexWrap:'wrap',gap:'6px 14px',alignItems:'baseline'}}>
     <span>去重后钱包合计</span>
     {hasCny&&totalCny!=null
      ?<strong style={low?{color:'var(--bad)'}:undefined}>CNY {totalCny.toFixed(2)}{low?`（低于 ¥${lowEdge}，余额偏低）`:''}</strong>
      :<strong>CNY 余额未知（未把失败/未知当 0 累加）</strong>}
     {totalEntries.length>0&&<small>{totalEntries.map(([c,v])=>`${c} ${String(v)}`).join(' ／ ')}</small>}
     <small>接口 {deduped?.interfaces??ifaceRows.length} 个 · 凭证钱包 {deduped?.wallets??wallets.length} 个 · 去重钱包组 {deduped?.wallet_groups??walletGroups.length} 个{(deduped?.merged_wallets??0)>0?` · 同厂商多 Key 已合并 ${deduped?.merged_wallets} 个钱包（只计一次）`:''}</small>
    </div>
    <div className="balance-agg" role="table" aria-label="按币种汇总余额">
     <div className="balance-agg-head" role="row">
      <span role="columnheader">币种</span><span role="columnheader">聚合总额</span><span role="columnheader">账户数</span><span role="columnheader">来源（厂商 / 账户）</span>
     </div>
     {aggregates.length?aggregates.map(a=><div className="balance-agg-row" role="row" key={a.currency} data-currency={a.currency}>
      <b role="cell">{a.currency}</b>
      <strong role="cell">{a.currency} {a.total||'—'}</strong>
      <span role="cell">{a.accounts??'—'}</span>
      <small role="cell">{a.providers.length?a.providers.join('、'):'—'}{a.wallets.length?'（'+a.wallets.join('；')+'）':''}</small>
     </div>):<p className="hint">暂无可汇总的余额读数（官方接口尚未返回成功余额）。</p>}
    </div>
    {walletGroups.length>0&&<div className="balance-groups" aria-label="钱包去重分组">
     <h3>钱包去重分组（聚合口径：每个去重钱包只计一次）</h3>
     {deduped?.policy&&<p className="hint">{deduped.policy}</p>}
     <div className="capabilities"><table>
      <thead><tr><th>厂商</th><th>去重方式</th><th>凭证钱包</th><th>接口数</th><th>代表余额（只计一次）</th><th>说明</th></tr></thead>
      <tbody>{walletGroups.map((g,i)=>{
       const bad=statusBad(g.status||'')
       const dedupeText=g.dedupe==='vendor'?'同厂商不同 Key 合并为 1 个钱包':(g.dedupe==='key_fp'?'同一 Key 计 1 个钱包':'—')
       const amountText=bad?'—':((g.balances??[]).map(b=>`${b.currency} ${b.total}`).join(' ／ ')||'—')
       return <tr key={(g.wallet_group_id||g.provider||'g')+'-'+i} data-wallet-group={g.provider||''} data-dedupe={g.dedupe||''}>
        <td>{g.provider_label||g.provider||'—'}</td>
        <td>{dedupeText}{g.counted===false?'（未计入）':''}</td>
        <td>{g.merged_wallets??1}</td>
        <td>{g.merged_interfaces??(g.aliases?.length??0)}</td>
        <td>{amountText}</td>
        <td>{g.merged_reason||(g.aliases&&g.aliases.length?`接口：${g.aliases.join('、')}`:'—')}</td>
       </tr>})}</tbody>
     </table></div>
     {deduped?.notes&&deduped.notes.length>0&&<ul className="hint">{deduped.notes.map((n,i)=><li key={i}>{n}</li>)}</ul>}
    </div>}
    {ifaceRows.length>0&&<div className="balance-interfaces" aria-label="接口级余额">
     <h3>接口级余额（{ifaceRows.length} 个接口，逐接口列示）</h3>
     <p className="hint">同厂商多 Key 仍逐接口列示、不合并接口列表；聚合总额按上方去重钱包口径计算，同一钱包只计一次。</p>
     <div className="capabilities"><table>
      <thead><tr><th>接口</th><th>厂商</th><th>状态</th><th>接口余额</th><th>钱包组</th><th>备注</th></tr></thead>
      <tbody>{ifaceRows.map((it,i)=>{
       const bad=statusBad(it.status||'')
       const amountText=bad?'—':((it.balances??[]).map(b=>`${b.currency} ${b.total}`).join(' ／ ')||'—')
       return <tr key={(it.interface_id||it.alias||'if')+'-'+i} data-interface-alias={it.alias||''} data-status={it.status||''}>
        <td>{it.alias||it.interface_id||'未命名'}{it.shared&&<small>（与 {Math.max(0,(it.shared_by??1)-1)} 个接口共用同一钱包）</small>}</td>
        <td>{it.provider_label||it.provider||'—'}</td>
        <td><span className={'balance-chip '+(bad?'bad':'ok')}>{it.status_label||(bad?'查询未成功':'余额已更新')}</span></td>
        <td>{amountText}{it.low_balance===true&&<em style={{color:'var(--bad)'}}> 余额偏低</em>}</td>
        <td><code>{it.wallet_group_id||'—'}</code></td>
        <td>{bad?(it.detail||'查询未成功'):(it.shared?'同 Key 接口共用钱包，聚合只计一次':(it.low_balance===true?'余额偏低（低于 ¥5）':'—'))}</td>
       </tr>})}</tbody>
     </table></div>
    </div>}
    {note&&<p className="hint" role="status">{note}</p>}
    {failing.length>0&&<p className="hint balance-fail-note" role="status">有 {failing.length} 个账号未返回可用余额（失败/未支持/未保存密钥），已在下方逐项标记，不计入汇总。</p>}
    <div className="balance-accounts">
     <h3>凭证钱包明细（{wallets.length}，每个 Key 一条；聚合时同厂商并成一个钱包只计一次）</h3>
     {wallets.map((w,idx)=>{
      const bad=statusBad(w.status)
      const official=w.is_official!==false
      return <div className={'wallet balance-account'+(bad?' bad':'')+(w.stale?' stale':'')} key={(w.key_fp||w.provider||'w')+'-'+idx} data-status={w.status}>
       <header>
        <strong>{w.provider_label||w.provider||'未知平台'}{w.aliases&&w.aliases.length?' · '+w.aliases.join('、'):''}</strong>
        <span className={'balance-chip '+(bad?'bad':'ok')}>{statusTextOf(w)}</span>
        {w.stale&&<span className="balance-chip stale">缓存已过期</span>}
        {w.cached&&!w.stale&&<span className="balance-chip">缓存</span>}
        {official?<span className="balance-chip official">官方 API</span>:<span className="balance-chip">非官方接口</span>}
       </header>
       <p>密钥指纹 <code>{maskFp(w.key_fp)}</code>　来源 {w.source||'自动查询'}　{!official&&'非官方接口：不自动计费、不查询官方余额'}
       </p>
       {Array.isArray(w.balances)&&w.balances.length>0&&<p>余额　{w.balances.map(b=>`${b.currency} ${b.total}`+(b.granted?`（赠送 ${b.granted}）`:'')+(b.topped_up?`（充值 ${b.topped_up}）`:'')).join('　')}</p>}
       {bad&&<p role="alert">查询未成功：{w.detail||statusTextOf(w)}{w.error?`（${String(w.error)}）`:''}</p>}
       {!bad&&w.detail&&<p className="hint">{w.detail}</p>}
       <small>检查 {w.checked_ms?time(w.checked_ms):'暂无'}{w.expires_ms?`　缓存有效至 ${time(w.expires_ms)}`:''}{w.age_ms!=null?`　距今 ${Math.max(0,Math.round(w.age_ms/1000))} 秒`:''}{w.low_balance===true?'　余额偏低':''}</small>
      </div>
     })}
    </div>
   </>}
  <p className="hint">手工登记的钱包与配额不再作为主显示（旧数据保留但不展示）；余额汇总只来自官方接口实时读数。</p>
 </section>
}

// ---------- 自动计费摘要（已归属用量页内卡片） ----------
type CostRow={currency:string;amount:string;micros:number|null;requests:number|null;tokens:number|null;provider:string;account:string;model:string;atMs:number|null}
function normalizeCosts(costs:unknown):CostRow[]{
 const out:CostRow[]=[]
 const pushItem=(raw:unknown,fallbackCurrency='CNY',fallbackProvider='')=>{
  if(raw==null)return
  if(typeof raw==='number'||typeof raw==='string'){
   const text=String(raw).trim()
   if(text&&Number.isFinite(Number(text))){
    out.push({currency:fallbackCurrency,amount:text,micros:null,requests:null,tokens:null,provider:fallbackProvider,account:'',model:'',atMs:null})
   }
   return
  }
  if(typeof raw!=='object')return
  const obj=raw as Record<string,unknown>
  const currency=typeof obj.currency==='string'&&obj.currency?obj.currency:fallbackCurrency
  const micros=typeof obj.micros==='number'?obj.micros:typeof obj.cost_micros==='number'?obj.cost_micros:null
  const amountRaw=obj.amount??obj.total??obj.cost
  const amount=micros!=null?microsText(micros):(amountRaw!=null?String(amountRaw):'—')
  out.push({
   currency,
   amount,
   micros,
   requests:typeof obj.requests==='number'?obj.requests:null,
   tokens:typeof obj.tokens==='number'?obj.tokens:null,
   provider:typeof obj.provider==='string'?obj.provider:(typeof obj.provider_label==='string'?obj.provider_label:fallbackProvider),
   account:typeof obj.account==='string'?obj.account:'',
   model:typeof obj.model==='string'?obj.model:'',
   atMs:typeof obj.at_ms==='number'?obj.at_ms:typeof obj.time==='number'?obj.time:null,
  })
 }
 if(Array.isArray(costs)){for(const item of costs)pushItem(item)}
 else if(costs&&typeof costs==='object'){
  for(const [k,v] of Object.entries(costs as Record<string,unknown>)){
   const looksCurrency=/^[A-Za-z]{3}$/.test(k)
   if(Array.isArray(v)){for(const item of v)pushItem(item,looksCurrency?k.toUpperCase():'CNY',looksCurrency?'':k)}
   else if(looksCurrency&&typeof v==='number'&&Number.isFinite(v)){out.push({currency:k.toUpperCase(),amount:microsText(v),micros:v,requests:null,tokens:null,provider:'',account:'',model:'',atMs:null})}
   else pushItem(v,looksCurrency?k.toUpperCase():'CNY',looksCurrency?'':k)
  }
 }
 return out
}
function costTotals(rows:CostRow[]){
 const map=new Map<string,{amount:string;micros:number|null;requests:number}>()
 for(const r of rows){
  const cur=map.get(r.currency)??{amount:'0',micros:0,requests:0}
  if(r.micros!=null&&cur.micros!=null)cur.micros+=r.micros
  else cur.micros=null
  if(r.requests!=null)cur.requests+=r.requests
  const parsed=cur.micros!=null?null:parseAmount(cur.amount)
  map.set(r.currency,{amount:parsed!=null?formatScaled(parsed+(parseAmount(r.amount)??0n)):cur.amount,micros:cur.micros,requests:cur.requests})
 }
 return [...map.entries()].map(([currency,t])=>({currency,amount:t.micros!=null?microsText(t.micros):t.amount,micros:t.micros,requests:t.requests}))
}

export function AutoBillingCard(){
 const [data,setData]=useState<BillingOverview>()
 const [problem,setProblem]=useState('')
 const [loading,setLoading]=useState(false)
 const load=useCallback(async()=>{
  setLoading(true)
  try{
   const v=await api<BillingOverview>('billing-overview','{}')
   if(!v||typeof v!=='object'||v.ok===false){setData(undefined);setProblem(v?.error||'后台未返回计费总览')}
   else{setData(v);setProblem('')}
  }catch(e){setData(undefined);setProblem(errText(e))}
  finally{setLoading(false)}
 },[])
 useEffect(()=>{void load()
  const onRefresh=()=>{void load()}
  window.addEventListener('ccb-refresh',onRefresh)
  return ()=>window.removeEventListener('ccb-refresh',onRefresh)
 },[load])
 const auto=data?.auto_billing
 const autoRaw=(auto&&typeof auto==='object'?auto:{}) as Record<string,unknown>
 const rows=useMemo(()=>{
  if(Array.isArray(autoRaw.entries)) return (autoRaw.entries as Record<string,unknown>[]).filter(e=>e&&typeof e==='object').map(e=>{
   const micros=typeof e.cost_micros==='number'?e.cost_micros:null
   const pt=typeof e.prompt_tokens==='number'?e.prompt_tokens:null
   const ct=typeof e.completion_tokens==='number'?e.completion_tokens:null
   return {
    currency:typeof e.currency==='string'&&e.currency?e.currency:'CNY',
    amount:micros!=null?microsText(micros):'—',micros,
    requests:null,tokens:pt!=null||ct!=null?(pt??0)+(ct??0):null,
    provider:typeof e.vendor==='string'?e.vendor:(typeof e.alias==='string'?e.alias:''),
    account:typeof e.alias==='string'?e.alias:(typeof e.interface_id==='string'?e.interface_id:''),
    model:typeof e.model==='string'?e.model:'',
    atMs:typeof e.time==='number'?e.time:null,
   } as CostRow
  })
  return normalizeCosts(auto?.costs as unknown)
 }, [auto,autoRaw.entries])
 const backendTotals=useMemo(()=>normalizeCosts(autoRaw.costs as unknown).filter(r=>r.micros!=null), [autoRaw.costs])
 const totals=backendTotals.length?backendTotals.map(r=>({currency:r.currency,amount:microsText(r.micros??0),micros:r.micros,requests:0})):costTotals(rows)
 const sorted=[...rows].sort((a,b)=>(b.atMs??0)-(a.atMs??0))
 const observed=typeof autoRaw.observed_requests==='number'?autoRaw.observed_requests:null
 const totalTokens=typeof autoRaw.total_tokens==='number'?autoRaw.total_tokens:null
 const unknownReq=typeof autoRaw.unknown_requests==='number'?autoRaw.unknown_requests:null
 return <section className="auto-billing" aria-label="官方 API 自动计费">
  <header>
   <h2>官方 API 自动计费（中枢观测）</h2>
   <button type="button" disabled={loading} onClick={()=>void load()}>{loading?'读取中…':'刷新计费'}</button>
  </header>
  <p className="hint">仅统计中枢自己拿到 token 用量的官方 API 调用；非官方中转不自动计费；余额按接入的官方账号实时聚合（见「官方余额」页签）。</p>
  {problem?<p className="auto-billing-problem" role="status">计费总览读取失败：{problem}（不影响上方已登记用量）</p>:
   !data&&loading?<p className="hint">正在读取官方 API 自动计费…</p>:
   data&&<>
    <div className="auto-billing-summary">
     <span>观测请求 <b>{observed!=null?observed:'未提供'}</b></span>
     {totalTokens!=null&&<span>Token 合计 <b>{totalTokens.toLocaleString()}</b></span>}
     {unknownReq!=null&&unknownReq>0&&<span>未知单价 <b>{unknownReq} 次（不估算）</b></span>}
     {totals.length?totals.map(t=><span key={t.currency}>自动计费 <b>{t.currency} {t.amount}</b>{t.requests>0?`（${t.requests} 次）`:''}</span>):<span>自动计费 <b>暂无记录</b></span>}
    </div>
    {sorted.length?<div className="auto-billing-rows">
     {sorted.slice(0,10).map((r,i)=><div className="auto-billing-row" key={i}>
      <span><b>{r.currency} {r.amount}</b>{r.model?`　${r.model}`:''}</span>
      <small>{[r.provider,r.account].filter(Boolean).join(' / ')||'官方接口'}{r.requests!=null?` · ${r.requests} 次`:''}{r.tokens!=null?` · ${r.tokens.toLocaleString()} Token`:''}{r.atMs?` · ${time(r.atMs)}`:''}</small>
     </div>)}
     {sorted.length>10&&<p className="hint">另有 {sorted.length-10} 条较早记录未展开。</p>}
    </div>:<p className="hint">尚无自动计费记录：中枢尚未观测到官方 API 调用的 token 用量。</p>}
   </>}
 </section>
}

// ---------- 厂商参考价目表 + 官方接口识别（接口档案与计费页） ----------
type PriceRow={name:string;currency:string;unit:string;input:string;output:string;cacheRead:string;cacheWrite:string;reasoning:string;origin:string;verified:boolean|null;note:string;updated:string}
type PriceGroup={id:string;label:string;version:string;rows:PriceRow[];sourceUrl?:string;updated?:string;verified?:boolean|null}
type PricingRefreshSource={id?:string;label?:string;url?:string;official?:boolean;status?:string;detail?:string;fetched_ms?:number|null;attempt_ms?:number|null;updated?:string;models?:number}
type PricingRefreshInfo={status?:string;status_label?:string;detail?:string;stale?:boolean;cached?:boolean;ttl_ms?:number;timeout_ms?:number;checked_ms?:number|null;expires_ms?:number|null;attempt_ms?:number|null;age_ms?:number|null;sources?:PricingRefreshSource[];auto_refresh_started?:boolean;auto_refresh_requested?:boolean;refreshed_sync?:boolean}
const pricingRefreshOf=(data?:BillingOverview):PricingRefreshInfo|null=>{
 const raw=(data as Record<string,unknown>|undefined)?.pricing_refresh
 return raw&&typeof raw==='object'?raw as PricingRefreshInfo:null
}
const numText=(v:unknown)=>typeof v==='number'?microsText(v):typeof v==='string'&&v.trim()&&Number.isFinite(Number(v))?microsText(Number(v)):'—'
const priceText=(v:unknown)=>typeof v==='number'&&Number.isFinite(v)?v.toLocaleString('zh-CN',{maximumFractionDigits:6}):typeof v==='string'&&v.trim()?v:'—'
const unitText=(v:unknown)=>typeof v==='number'&&v>0?v.toLocaleString():'1,000,000'
function priceRowOf(raw:unknown,fallbackName=''):PriceRow|null{
 if(!raw||typeof raw!=='object')return null
 const o=raw as Record<string,unknown>
 const price=(o.price&&typeof o.price==='object'?o.price:o) as Record<string,unknown>
 const name=String(o.model??o.name??o.model_id??o.id??fallbackName??'')
 const perM=o.input_per_million!=null||o.output_per_million!=null||o.cache_read_per_million!=null||o.cache_write_per_million!=null||o.reasoning_per_million!=null
 if(!name&&!perM&&o.input_micros==null&&o.input==null)return null
 const currency=String(o.currency??price.currency??'CNY')
 const origin=typeof o.origin==='string'?o.origin:(perM?'builtin':'')
 const verified=typeof o.verified==='boolean'?o.verified:null
 const note=typeof o.note==='string'?o.note:''
 const updated=typeof o.updated==='string'?o.updated:''
 if(perM)return {
  name:name||'未命名模型',currency,unit:'1,000,000',
  input:priceText(o.input_per_million),output:priceText(o.output_per_million),
  cacheRead:priceText(o.cache_read_per_million),cacheWrite:priceText(o.cache_write_per_million),
  reasoning:priceText(o.reasoning_per_million),origin,verified,note,updated,
 }
 return {
  name:name||'未命名模型',
  currency,
  unit:unitText(o.unit_tokens??price.unit_tokens),
  input:numText(o.input_micros??price.input_micros??o.input??price.input),
  output:numText(o.output_micros??price.output_micros??o.output??price.output),
  cacheRead:numText(o.cache_read_micros??price.cache_read_micros??o.cache_read??price.cache_read),
  cacheWrite:numText(o.cache_write_micros??price.cache_write_micros??o.cache_write??price.cache_write),
  reasoning:numText(o.reasoning_micros??price.reasoning_micros??o.reasoning??price.reasoning),
  origin,verified,note,updated,
 }
}
function expandRows(raw:unknown,vendorName:''|string=''):PriceRow[]{
 if(Array.isArray(raw)){
  const out:PriceRow[]=[]
  for(const item of raw){
   if(item&&typeof item==='object'&&Array.isArray((item as {prices?:unknown}).prices)){
    for(const p of (item as {prices:unknown[]}).prices){
     const row=priceRowOf({...p as object,name:(item as {model?:unknown;name?:unknown}).model??(item as {name?:unknown}).name,vendor:vendorName},'')
     if(row)out.push(row)
    }
   }else{
    const row=priceRowOf(item,'')
    if(row)out.push(row)
   }
  }
  return out
 }
 if(raw&&typeof raw==='object'){
  const row=priceRowOf(raw,'')
  if(row&&row.input!=='—')return [row]
  return Object.entries(raw as Record<string,unknown>).map(([k,v])=>{
   if(v&&typeof v==='object'&&!Array.isArray(v))return priceRowOf({...v as object,name:(v as {name?:unknown}).name??k},k)
   if(typeof v==='object')return null
   return priceRowOf({name:k,input_micros:v},k)
  }).filter((r):r is PriceRow=>!!r)
 }
 return []
}
function extractPricingGroups(pricing:BillingPricing|Record<string,unknown>|unknown[]|null|undefined,topVersion=''):{groups:PriceGroup[];version:string;note:string}{
 const groups:PriceGroup[]=[]
 if(!pricing)return {groups,version:topVersion,note:''}
 if(Array.isArray(pricing)){
  if(pricing.some(p=>p&&typeof p==='object'&&Array.isArray((p as Record<string,unknown>).models))){
   for(const p of pricing){
    if(!p||typeof p!=='object')continue
    const vo=p as Record<string,unknown>
    const id=String(vo.vendor??vo.id??vo.key??'vendor')
    const label=String(vo.vendor_label??vo.label??vo.name??id)
    const rows=expandRows(vo.models as unknown,id)
    if(rows.length)groups.push({
     id,label,version:String(vo.version??topVersion),rows,
     sourceUrl:typeof vo.source_url==='string'?vo.source_url:'',
     updated:typeof vo.updated==='string'?vo.updated:'',
     verified:typeof vo.verified==='boolean'?vo.verified:null,
    })
   }
   return {groups,version:topVersion,note:''}
  }
  const rows=expandRows(pricing)
  if(rows.length)groups.push({id:'default',label:'价目表',version:topVersion,rows})
  return {groups,version:topVersion,note:''}
 }
 if(typeof pricing!=='object')return {groups,version:'',note:''}
 const obj=pricing as Record<string,unknown>
 const version=String(obj.version??obj.schema_version??obj.updated_ms??'');
 const note=String(obj.note??obj.disclaimer??'')
 const vendors=obj.vendors??obj.providers??obj.catalog
 if(Array.isArray(vendors)){
  for(const v of vendors){
   if(!v||typeof v!=='object')continue
   const vo=v as Record<string,unknown>
   const id=String(vo.id??vo.vendor??vo.key??vo.name??'vendor')
   const label=String(vo.label??vo.name??vo.vendor??id)
   const vVersion=String(vo.version??version)
   const rows=expandRows(vo.models??vo.entries??vo.prices??vo.rows??vo.levels??[],id)
   if(rows.length)groups.push({id,label,version:vVersion,rows})
  }
 }
 if(!groups.length){
  const entries=obj.entries??obj.models??obj.items??obj.rows
  if(Array.isArray(entries)){
   const byVendor=new Map<string,{label:string;rows:PriceRow[]}>()
   for(const raw of entries){
    const o=(raw&&typeof raw==='object'?raw:{}) as Record<string,unknown>
    const vid=String(o.vendor??o.provider??o.vendor_id??'default')
    const vlabel=String(o.vendor_label??o.provider_label??o.vendor??o.provider??'其他厂商')
    const group=byVendor.get(vid)??{label:vlabel,rows:[]}
    const rows=expandRows(raw,vid)
    group.rows.push(...rows)
    byVendor.set(vid,group)
   }
   let i=0
   for(const [id,g] of byVendor){if(g.rows.length)groups.push({id,label:g.label,version,rows:g.rows});i++}
  }else if(vendors&&typeof vendors==='object'){   for(const [id,val] of Object.entries(vendors as Record<string,unknown>)){
    const vo=val&&typeof val==='object'&&!Array.isArray(val)?val as Record<string,unknown>:{}
    const label=String(vo.label??vo.name??id)
    const rows=expandRows(Array.isArray(val)?val:(vo.models??vo.entries??vo.prices??vo.rows??val),id)
    if(rows.length)groups.push({id,label,version:String(vo.version??version),rows})
   }
  }
 }
 return {groups,version,note}
}
const vendorLabel:Record<string,string>={openai:'OpenAI',anthropic:'Anthropic',deepseek:'DeepSeek',minimax:'MiniMax',glm:'GLM',zhipu:'智谱 GLM',qwen:'通义千问（阿里）',google:'Google',gemini:'Gemini',moonshot:'月之暗面 Kimi',xai:'xAI',openrouter:'OpenRouter',custom:'第三方服务',siliconflow:'硅基流动 SiliconFlow',spark:'讯飞星火',yi:'零一万物 Yi',doubao:'字节豆包 / 火山方舟',qianfan:'百度千帆',hunyuan:'腾讯混元'}
const prettyVendor=(id:string,label?:string)=>{
 if(label&&label!==id)return label
 return vendorLabel[id.toLowerCase()]??label??id
}

export function BillingCatalog(){
 const [data,setData]=useState<BillingOverview>()
 const [problem,setProblem]=useState('')
 const [loading,setLoading]=useState(false)
 const [refreshing,setRefreshing]=useState(false)
 const [showRaw,setShowRaw]=useState(false)
 const load=useCallback(async(mode:'auto'|'refresh'='auto',refreshView=false)=>{
  if(refreshView)setRefreshing(true);else setLoading(true)
  try{
   // 默认 auto_refresh：后台慢刷新（不阻塞，仅缓存缺失/过期时启动；TTL 6 小时）；
   // refresh：显式同步联网刷新价目（每来源 6 秒超时，失败保留旧缓存并标 error/stale）
   const arg=mode==='refresh'?JSON.stringify({refresh:true}):JSON.stringify({auto_refresh:true})
   const v=await api<BillingOverview>('billing-overview',arg)
   if(!v||typeof v!=='object'||v.ok===false){setData(undefined);setProblem(v?.error||'后台未返回计费总览')}
   else{setData(v);setProblem('')}
  }catch(e){setData(undefined);setProblem(errText(e))}
  finally{if(refreshView)setRefreshing(false);else setLoading(false)}
 },[])
 useEffect(()=>{void load('auto')},[load])
 const topVer=String((data as Record<string,unknown>|undefined)?.pricing_version??'')
 const parsed=useMemo(()=>extractPricingGroups(data?.pricing as never,topVer),[data,topVer])
 const refresh=pricingRefreshOf(data)??undefined
 const refreshSources=Array.isArray(refresh?.sources)?refresh.sources:[]
 const rawIfaces=data?.official?.interfaces
 const ifaceList:BillingOfficialInterface[]=Array.isArray(rawIfaces)?rawIfaces:[]
 const pricingMissing=!data?.pricing||(typeof data.pricing==='object'&&!Array.isArray(data.pricing)&&Object.keys(data.pricing).length===0)
 return <>
  <section className="official-ifaces" aria-label="官方 API 识别">
   <header>
    <h2>官方 API 识别与自动计费</h2>
    <button type="button" disabled={loading||refreshing} onClick={()=>void load('auto')}>{loading?'读取中…':'刷新计费总览'}</button>
   </header>
   <p className="hint">只有识别为官方 API 的接口（密钥保存在模型中心、官方域名）由中枢直接观测 token 用量并计入自动计费；第三方中转/自建服务不自动计费，也不参与官方余额聚合。</p>
   {problem?<p className="hint" role="status">计费总览读取失败：{problem}（下方仍显示本场接口档案与价格版本）</p>:
    ifaceList.length?<div className="capabilities"><table>
     <thead><tr><th>接口</th><th>厂商 / 平台</th><th>模型</th><th>识别结果</th><th>自动计费</th></tr></thead>
     <tbody>{ifaceList.map((it,idx)=>{
      const official=it.official===true||it.is_official===true||(it.official===undefined&&it.is_official===undefined&&false)
      const auto=it.auto_billing===true||official
      return <tr key={(it.alias||it.id||'if')+'-'+idx} data-official={official?'true':'false'}>
       <td>{it.alias||it.id||'未命名'}</td>
       <td>{prettyVendor(String(it.provider||it.vendor||''),String(it.provider_label??it.label??''))}</td>
       <td>{String(it.model??'')||(Array.isArray(it.matched_models)&&it.matched_models.length?it.matched_models.join(', '):'')||(typeof it.host==='string'?it.host:'')||'—'}</td>
       <td>{official?'官方 API':'非官方接口'}</td>
       <td>{auto?'自动计费':'不自动计费'}</td>
      </tr>
     })}</tbody>
    </table></div>:<p className="hint">尚未识别到官方 API 接口；在「设置 → 模型中心 → API 接入」保存官方接口（如 DeepSeek）后显示。</p>}
  </section>
  <section className="pricing-catalog" aria-label="厂商参考价目表">
   <header>
    <h2>厂商参考价目表（国产厂商扩展）</h2>
    <span className="pricing-meta">版本 {parsed.version||'未标注'}　·　参考价，以厂商为准</span>
    <button type="button" disabled={loading||refreshing} onClick={()=>void load('refresh',true)}>{refreshing?'正在联网刷新价目…':'联网刷新价目'}</button>
   </header>
   <p className="hint">内嵌基线价目 + 在线缓存快照（pricing-cache.json，TTL 6 小时）：覆盖 DeepSeek / 阿里通义千问 / 智谱 GLM / 月之暗面 Kimi / MiniMax / 硅基流动 SiliconFlow / 百度千帆 / 腾讯混元 / 字节豆包·火山方舟 / 讯飞星火 / 零一万物 Yi 等；未核实条目为公开参考价（以官方页为准），不编造精确价格。价格单位：每 {unitText(1000000)} Token（未注明时为每百万 Token）。</p>
   <div className="pricing-refresh" aria-label="在线价目刷新状态" style={{border:'1px solid var(--line)',borderRadius:6,padding:'8px 10px',margin:'8px 0'}}>
    <div className="pricing-refresh-head">
     <b>在线价目状态：{refresh?.status_label||'未刷新（使用内嵌基线）'}</b>
     {refresh?.stale&&<span className="balance-chip stale">stale</span>}
     {refresh?.cached&&<span className="balance-chip">已有缓存</span>}
     {refresh?.refreshed_sync&&<span className="balance-chip official">本次已同步刷新</span>}
     {refresh?.auto_refresh_started&&<span className="balance-chip">已启动后台慢刷新</span>}
    </div>
    <p className="hint">{refresh?.detail||'默认离线读取内嵌基线价目与 pricing-cache.json 缓存；在线刷新 TTL 6 小时、每来源超时 6 秒，失败保留旧缓存并标 error/stale，不伪造成功。'}</p>
    <small>{typeof refresh?.checked_ms==='number'?`上次成功 ${time(refresh.checked_ms)}`:'尚未成功联网刷新'}{typeof refresh?.expires_ms==='number'?`　缓存有效至 ${time(refresh.expires_ms)}`:''}{typeof refresh?.ttl_ms==='number'?`　TTL ${Math.round(refresh.ttl_ms/3600000)} 小时`:''}{typeof refresh?.age_ms==='number'?`　距今 ${Math.round(refresh.age_ms/60000)} 分钟`:''}</small>
    {refreshSources.length>0&&<ul className="hint">{refreshSources.map((s,i)=><li key={(s.id||'s')+'-'+i}>{s.label||s.id||'来源'}：{s.status==='ok'?'已刷新':(s.status==='error'?'刷新失败（保留旧快照）':String(s.status||'未知'))} · {typeof s.models==='number'?`${s.models} 条模型`:'0 条模型'}{s.official?' · 官方来源（参与自动计费）':' · 第三方参考（仅展示）'}{s.updated?` · ${s.updated}`:''}{typeof s.url==='string'&&s.url?` · ${s.url}`:''}</li>)}</ul>}
   </div>
   {problem?<p className="hint" role="status">价目表读取失败：{problem}</p>:
    pricingMissing?<p className="hint">尚未获取到内置价目表（billing-overview 未返回 pricing）。</p>:
    parsed.groups.length?<div className="pricing-groups">
     {parsed.groups.map(g=><details className="pricing-vendor" key={g.id} data-vendor={g.id}>
      <summary><b>{prettyVendor(g.id,g.label)}</b><span>{g.rows.length} 个模型</span><small>版本 {g.version||parsed.version||'未标注'}{g.updated?` · 更新 ${g.updated}`:''}{g.verified===true?' · 官方已核实':(g.verified===false?' · 参考未核实':'')}</small></summary>
      <div className="capabilities"><table>
       <thead><tr><th>模型</th><th>币种</th><th>计价单位</th><th>输入</th><th>输出</th><th>缓存读</th><th>缓存写</th><th>推理</th><th>来源 / 核验</th></tr></thead>
       <tbody>{g.rows.map((r,i)=><tr key={r.name+'-'+r.currency+'-'+i} data-origin={r.origin||''} data-verified={r.verified===true?'true':r.verified===false?'false':''}>
        <td>{r.name}</td><td>{r.currency}</td><td>{r.unit} Token</td>
        <td>{r.input}</td><td>{r.output}</td><td>{r.cacheRead}</td><td>{r.cacheWrite}</td><td>{r.reasoning}</td>
        <td><small>{r.origin==='online'?'在线快照':(r.origin==='builtin'?'内置基线':'—')} · {r.verified===true?'已核实':(r.verified===false?'参考未核实':'—')}{r.note?` · ${r.note}`:''}{r.updated?` · ${r.updated}`:''}</small></td>
       </tr>)}</tbody>
      </table></div>
      <p className="hint">参考价，以厂商为准。{g.sourceUrl?`来源：${g.sourceUrl}。`:''}在线快照仅来自官方价目页的条目标为已核实，其余为公开参考价（未核实）。</p>
     </details>)}
    </div>:<div className="pricing-unparsed">
     <p className="hint">价目表字段结构未识别，已保留原始数据供核对。</p>
     <button type="button" className="plain" onClick={()=>setShowRaw(v=>!v)}>{showRaw?'收起原始价目':'查看原始价目'}</button>
     {showRaw&&<pre className="pricing-raw">{JSON.stringify(data?.pricing,null,1).slice(0,6000)}</pre>}
    </div>}
   {parsed.note&&<p className="hint">{parsed.note}</p>}
  </section>
 </>
}
