import {useState} from 'react'
import {api,time,type Allocation,type Contest,type Profile} from './archive'
import {Modal} from './forms'

const vendors:Record<string,string>={openai:'OpenAI / GPT',anthropic:'Anthropic / Claude',deepseek:'DeepSeek',minimax:'MiniMax',glm:'GLM',openrouter:'OpenRouter',custom:'第三方服务', 'self-hosted':'自建服务'}
const products:Record<string,string>={cash:'余额计费',quota:'套餐配额',organization:'组织账单',other:'其他 / 未知'}
const protocols:Record<string,string>={unknown:'未确认','openai-chat':'OpenAI 兼容 Chat',responses:'Responses','anthropic-messages':'Anthropic Messages',native:'厂商专用',custom:'其他协议'}
const blank:Profile={alias:'',vendor:'custom',product:'other',protocol:'unknown',provider:'',account:'',model:'',enabled:true}
type Props={contest:Contest;rows?:Allocation[];refresh:()=>void}
type Editor={original?:Profile;value:Profile;key:string;rev:number}

export function Profiles({contest,rows,refresh}:Props){
 const [editor,edit]=useState<Editor>()
 const [busy,lock]=useState(false)
 const [error,warn]=useState('')
 const entries=contest.profiles??[]
 const choices=Array.from(new Map(rows?.map(r=>[JSON.stringify([r.provider,r.account,r.model]),r])).values())
 const open=(initial?:Profile)=>{
    warn('');edit({original:initial,value:initial??blank,key:crypto.randomUUID(),rev:contest.event_revision})
 }
 const value=editor?.value
 const update=(attr:Partial<Profile>)=>{if(editor)edit({...editor,value:{...editor.value,...attr}})}
 const select=(title:string,field:'vendor'|'protocol'|'product',choices:Record<string,string>)=>
    <label>{title}<select value={value?.[field]} onChange={e=>update({[field]:e.target.value})}>{Object.entries(choices).map(([id,label])=><option value={id} key={id}>{label}</option>)}</select></label>
 const input=(label:string,field:'alias'|'account'|'provider'|'model')=>
    <label>{label}<input type="text" autoComplete="off" spellCheck={false} required maxLength={field==='model'?160:48} readOnly={field==='alias'&&!!editor?.original} value={value?.[field]??''} onChange={e=>update({[field]:e.target.value})}/></label>
 async function save(){
    if(!editor||busy)return
    if(!editor.original&&entries.some(v=>v.profile.alias===editor.value.alias)){warn('别名已登记，请编辑现有档案。');return}
    lock(true);warn('')
    try{
      await api('profile',contest.id,JSON.stringify(editor.value),editor.key,String(editor.rev))
      edit(undefined);refresh()
    }catch(e){warn(String(e))}finally{lock(false)}
 }
 const matches=new Map<string,number>()
 for(const row of rows??[])for(const alias of row.link?.aliases??[])matches.set(alias,(matches.get(alias)??0)+1)
 const state=rows?.filter(r=>r.link?.state==='ambiguous').length
 return <section className="providers">
   <header><h2>本场接口档案</h2><button onClick={()=>open()}>登记接口</button></header>
   <p className="hint">按账单里的服务商、账户和模型精确匹配。接口别名与官方余额账户共用。协议仅供本场登记；连接、余额与自动计费以「设置 → 模型中心 → API 接入」和「官方余额」页的实时结果为准。</p>
   {state!=null&&state>0&&<p role="alert">{state} 组账单同时关联多个账户，未分摊。请核对接口别名。</p>}
   <details>
     <summary>本场服务商核对表</summary>
     <p className="hint">仅核对本机导入的账单。一个账单分组可能匹配多个接口，按接口统计的匹配数不可相加。官方余额与自动计费见「官方余额」与本页价目；手工钱包与预算已取消。</p>
     <div className="capabilities"><table>
      <thead><tr><th>服务商</th><th>启用接口</th><th>匹配到账单的接口</th><th>官方余额</th><th>自动计费</th></tr></thead>
      <tbody>{Object.entries(vendors).map(([id,label])=>{
        const enabled=entries.filter(e=>e.profile.enabled&&e.profile.vendor===id)
        return <tr key={id}><td>{label}</td><td>{enabled.length}</td><td>{rows?enabled.filter(e=>matches.has(e.profile.alias)).length:'待核对'}</td><td>见「官方余额」</td><td>仅官方 API</td></tr>
      })}</tbody>
    </table></div>
   </details>
   {entries.map(({profile:p,saved_ms})=>{
      const count=matches.get(p.alias)??0
      return <div key={p.alias} className="wallet">
       <header><strong>{p.alias}　{vendors[p.vendor]} · {products[p.product]}</strong><button onClick={()=>open(p)} aria-label={'编辑接口 '+p.alias}>编辑</button></header>
       <p>{p.provider} / {p.account}　{p.model}　·　{protocols[p.protocol]}</p>
       <small>{!p.enabled?'已停用':!rows?'账单待核对':count?'匹配 '+count+' 组账单':'暂无匹配账单'}　·　登记于 {time(saved_ms)}</small>
      </div>
   })}
   {editor&&value&&<Modal title={editor.original?'编辑接口档案':'登记接口档案'} close={()=>{if(!busy)edit(undefined)}}>
     <form className="profileform" onSubmit={e=>{e.preventDefault();void save()}}>
      <p>仅保存本场本地对账信息。请勿填写 API 密钥、真实账号或服务地址。</p>
      <fieldset disabled={busy}>
       {choices.length>0&&<label>从已有账单填入<select defaultValue="" onChange={e=>{
          const r=choices[Number(e.target.value)]
          if(e.target.value&&r)update({provider:r.provider,account:r.account,model:r.model})
       }}><option value="">手动填写</option>{choices.map((r,i)=><option key={i} value={i}>{r.provider} / {r.account} / {r.model}</option>)}</select></label>}
       <div className="profilefields">
        {input('接口别名','alias')}
        {select('服务商类型','vendor',vendors)}
        {input('账单服务商编号','provider')}
        {input('账单账户别名','account')}
        {input('账单模型标识','model')}
        {select('接口协议','protocol',protocols)}
        {select('计费产品','product',products)}
        <label>本场关联状态<select value={String(value.enabled)} onChange={e=>update({enabled:e.target.value==='true'})}><option value="true">启用关联</option><option value="false">停用关联</option></select></label>
       </div>
       <p className="hint">编号与别名只用小写字母、数字、短横线和下划线。模型区分大小写。{editor.original&&'更新会重算整场账单的当前关联。历史登记保留，原始金额不受影响。'}</p>
       {error&&<p role="alert">{error}</p>}
       <footer><button type="button" onClick={()=>edit(undefined)}>取消</button><button className="primary">保存接口档案</button></footer>
      </fieldset>
     </form>
   </Modal>}
 </section>
}
