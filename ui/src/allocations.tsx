import {useMemo,useState} from 'react'
import {cost,estimateLabel,estimatedUnits,type Allocation,type Totals} from './archive'

// 统一口径说明：总览（已归属用量）与明细（按题核算）共用同一段定义，避免两处口径漂移。
export function UsageBasisNote(){
 return <p className="hint usage-basis" data-testid="usage-basis">
  费用口径：<b>实付</b> = 已登记最终用量中按实际账单金额计入（按币种分别合计，不做汇率换算）；<b>估算</b> = 无实付时按随附价格版本估算，不并入实付；<b>未分摊</b> = 尚未匹配到本场钱包的用量分组（不计入任何钱包）；<b>重复请求</b> = 同一服务商/账户/请求编号的多条观测合并为一次请求，不重复累加；<b>未计费用量</b> = 费用未知的请求与未对账原件，不参与实付/估算合计；<b>冲突</b> = 同一请求的观测不一致，整组未计入并单独列出。
 </p>
}

type Bucket='actual_micros'|'estimated_micros'
const currencies=(rows:Allocation[],field:Bucket)=>Array.from(new Set(rows.flatMap(r=>Object.keys(r.totals[field])))).sort()
const amount=(rows:Allocation[],key:Bucket)=>{
 if(key==='estimated_micros')return estimateLabel(rows.map(r=>r.totals))
 const total:Record<string,number>={}
 for(const row of rows)for(const [currency,v] of Object.entries(row.totals[key]))total[currency]=(total[currency]??0)+v
 return cost(total)
}
export function Allocations({rows,save}:{rows:Allocation[];save:()=>void}){
 const [query,filter]=useState(''),[order,sort]=useState('tokens'),[limit,more]=useState(40)
 const [wallet,selectWallet]=useState('')
 const names=useMemo(()=>Array.from(new Set(rows.flatMap(r=>r.link?.wallet?[r.link.wallet]:[]))).sort(),[rows])
 const visible=useMemo(()=>{
   const terms=query.trim().toLowerCase().split(/\s+/)
   const chosen=rows.filter(r=>{
      if(wallet&&(r.link?.wallet??'@pending')!==wallet)return false
      const haystack=[r.provider,r.account,r.model,r.task,...(r.link?.aliases??[]),r.link?.wallet??''].join(' ').toLowerCase()
      return terms.every(v=>haystack.includes(v))
   })
   const [key,currency]=order.split('/')
   if(key==='estimated_micros'&&currency)return chosen.sort((a,b)=>{
       const x=estimatedUnits(a.totals,currency),y=estimatedUnits(b.totals,currency)
       return x===y?0:x<y?1:-1
   })
   const metric=(v:Totals)=>currency?v[key as Bucket][currency]??-1:v[key as 'tokens'|'requests'|'unknown_cost']??-1
   return chosen.sort((a,b)=>metric(b.totals)-metric(a.totals))
 },[rows,query,order,wallet])
 return <section>
  <header><h2>按接口与模型</h2><button disabled={!rows.length} onClick={save}>导出全部明细 CSV</button></header>
  {!rows.length?<p>暂无可归属到模型的请求。</p>:<>
   <div className="toolbar">
    <input aria-label="搜索用量明细" placeholder="接口、钱包、服务商、账户、模型、题号" value={query} onChange={e=>{filter(e.target.value);more(40)}}/>
    {rows.some(r=>r.link)&&<select aria-label="按钱包筛选" value={wallet} onChange={e=>{selectWallet(e.target.value);more(40)}}>
      <option value="">全部钱包与待核项</option>
      {names.map(n=><option key={n} value={n}>钱包 {n}</option>)}
      <option value="@pending">未确定钱包</option>
    </select>}
    <select aria-label="用量明细排序" value={order} onChange={e=>{sort(e.target.value);more(40)}}>
     <option value="tokens">Token 从高到低</option>
     <option value="requests">请求数从高到低</option>
     <option value="unknown_cost">未知费用次数优先</option>
     {currencies(rows,'actual_micros').map(c=><option key={c} value={'actual_micros/'+c}>{c} 实付从高到低</option>)}
     {currencies(rows,'estimated_micros').map(c=><option key={c} value={'estimated_micros/'+c}>{c} 估算从高到低</option>)}
    </select>
   </div>
   {visible.length?<><p className="hint">已选 {visible.length} 组　{visible.reduce((n,r)=>n+r.totals.requests,0)} 个请求　{visible.reduce((n,r)=>n+(r.totals.tokens??0),0).toLocaleString()} Token
   <br/>实付 {amount(visible,'actual_micros')}　·　估算 {amount(visible,'estimated_micros')}　·　费用未知 {visible.reduce((n,r)=>n+r.totals.unknown_cost,0)} 次
   <br/>未分摊 {visible.filter(r=>!r.link?.wallet).length} 组 / {visible.filter(r=>!r.link?.wallet).reduce((n,r)=>n+r.totals.requests,0)} 次（未匹配到本场钱包）　·　未对账原件 {visible.reduce((n,r)=>n+(r.totals.unstructured??0),0)} 份</p>
   <UsageBasisNote/>
   {visible.some(r=>r.totals.token_parts)&&<details><summary>查看 Token 分项</summary>
    <p className="hint">仅统计带完整分项的请求。下列五项互不重叠，已包含在总量中。</p>
    {visible.slice(0,limit).map(r=>{
       const v=r.totals.token_parts
       return v&&<div key={JSON.stringify([r.provider,r.account,r.model,r.task])} className="wallet">
         <strong>{r.provider} / {r.account}　{r.model} · {r.task}　覆盖 {v.requests} / {r.totals.requests} 次</strong>
         <p>普通输入 {v.input}　普通输出 {v.output}　缓存读取 {v.cache_read}　缓存写入 {v.cache_write}　推理 {v.reasoning}</p>
       </div>
    })}
    {visible.length>limit&&<button onClick={()=>more(limit+40)}>查看更多分项</button>}
   </details>}
   <div className="allocations"><table><thead><tr>
    <th>服务商 / 账户</th><th>模型 / 题号</th><th>请求</th><th>Token</th><th>实付</th><th>估算</th><th>未知次数</th>
   </tr></thead><tbody>{visible.slice(0,limit).map(r=>
   <tr key={JSON.stringify([r.provider,r.account,r.model,r.task])}>
     <td>{r.provider}<small>{r.account}</small>
      {r.link&&<small>{r.link.aliases.join(' / ')}{r.link.aliases.length?' · ':''}{r.link.wallet?'钱包 '+r.link.wallet:r.link.state==='ambiguous'?'多个钱包待核对':r.link.state==='unbound'?'缺少钱包关联':'未匹配接口'}</small>}
     </td>
     <td>{r.model}<small>{r.task}</small></td>
     <td>{r.totals.requests}</td><td>{r.totals.tokens?.toLocaleString()??'未知'}</td>
     <td>{cost(r.totals.actual_micros)}</td><td>{estimateLabel([r.totals])}{r.totals.price_versions&&<small>价格版本 {Object.entries(r.totals.price_versions).map(([key,n])=>key+' × '+n).join(' / ')}</small>}</td><td>{r.totals.unknown_cost}</td>
   </tr>)}</tbody></table></div>
   {visible.length>limit&&<button onClick={()=>more(limit+40)}>查看更多明细</button>}</>:<p>未找到匹配的用量记录。</p>}
  </>}
 </section>
}
