import {useCallback,useEffect,useRef,useState} from 'react'
import {api,time} from './archive'
import {writeClipboard} from './clipboard'
import {Copy,RefreshCw,ShieldOff} from 'lucide-react'
type Client={name:string;version:string;protocol:string;ready:boolean;code:string;contest:string|null;permanent?:boolean;last_ms:number;expires_ms:number}
type McpConfig={mcpServers?:Record<string,{command?:string;args?:string[]}>}
const actions={
 'invalid-page':'分页参数或会话不匹配','stale-page':'资料已变更，需重新翻页','invalid-fields':'工具或参数超出范围','rate-limit':'超过每分钟查询次数',
 negotiating:'开始协商',initialized:'初始化完成',closed:'连接关闭',disconnected:'连接进程已退出',
 expired:'协商会话过期',revoked:'本机已结束授权',denied:'读取被拒绝','granted-summary':'已授权摘要',
 billing_summary:'读取费用摘要',tasks_list:'读取题号列表',task_timeline:'读取时间线摘要',contest_status:'读取赛事状态'
}
type Event={client:string;ms:number;action:keyof typeof actions}

function buildPrompt(config:McpConfig,contest:string){
 const server=config?.mcpServers?.['ccb-archive']
 const command=server?.command||'ccb-archive-host.exe'
 const args=Array.isArray(server?.args)?server.args:['mcp','<工作区编号>']
 const launch=[command,...args].map(a=>/\s/.test(a)?`"${a}"`:a).join(' ')
 const scope=contest?`赛事 ${contest}`:'已授权赛事'
 return [
  '你是接入 Astionax 中枢外部 MCP 的 Agent。请自动完成下面的连接，然后按用户任务使用只读 MCP 工具；不需要向用户索要密钥或令牌。',
  '',
  '一、本机 MCP 服务（stdio）',
  '把下面的配置加入你的 MCP 客户端并启动（服务名 ccb-archive）：',
  JSON.stringify(config,null,2),
  '等价启动命令：'+launch,
  '',
  '二、连接与授权',
  `1. 启动后先调用 initialize 握手；服务器会在 instructions 中给出 12 位会话编号。请把该编号原样告诉用户，并请用户在中枢打开「设置 → MCP 与外部接入」，点击「允许读取 ${scope} 摘要」。用户确认前工具调用会返回未授权，属正常现象，稍后再试即可。`,
  '2. 访问令牌（access token）由 MCP 进程在 initialize 时自动向本机档案后台申请，只保存在该进程内存中，并在本次会话内自动随请求使用。你无需也不能手工获取或填写 token；禁止把任何令牌写入日志、配置或回复。',
  '3. 用户授权一次后长期有效，不再按 30 分钟自动过期，直到用户在中枢点击「结束授权」或连接断开。若工具返回未授权或会话已失效，说明授权已被结束，请提示用户重启 MCP 连接并在中枢重新授权。',
  '',
  '三、可用工具（均为只读）',
  '- contest_status：查看已授权赛事的本机时间与题目数。',
  '- tasks_list：按本地题号升序读取复核状态；可选 filter（all/manual/receipt）、limit（每页最多 100）、cursor。',
  '- billing_summary：读取已归属用量与按币种区分的金额摘要。',
  '- task_timeline：读取指定题目按修订号从新到旧的元数据；task 必填，可选 limit（每页最多 50）、cursor。',
  '',
  '四、任务约定',
  `- 开始前先调用 contest_status 确认连接；只读取${scope}的摘要，不请求题面正文、附件原件、密钥或任何平台写入。`,
  '- 分页读取时沿用返回的 next_cursor；若提示分页失效，清除 cursor 从第一页重新读取。',
  '- 只依据工具实际返回值作答，不编造字段、题目或状态；拿不到就如实说明未授权或资料不可用。',
  '- 用户结束任务时停止调用工具并关闭 MCP 进程。'
 ].join('\n')
}

export function Connections({contest}:{contest:string}){
 const [config,update]=useState(''),[clients,set]=useState<Client[]>(),[message,show]=useState(''),[error,warn]=useState('')
 const [expanded,toggle]=useState(false),[events,log]=useState<Event[]>(),[eventError,fail]=useState('')
 const [pending,lock]=useState(false),[configError,configFail]=useState('')
 const [revoked,setRevoked]=useState(false)
 const generation=useRef(0)
 const poll=useCallback(async()=>{
   const id=++generation.current
   try{
     const rows=await api<Client[]>('bridge-list')
     if(id!==generation.current)return
     set(rows);warn('')
     if(rows.length>0)setRevoked(false)
   }catch(e){if(id===generation.current){set(undefined);warn(String(e));log(undefined)}return}
   if(!expanded)return
   try{
     const records=await api<Event[]>('bridge-events')
     if(id===generation.current){log(records);fail('')}
   }catch(e){if(id===generation.current){log(undefined);fail(String(e))}}
 },[expanded])
 useEffect(()=>{
   let live=true
   api<object>('bridge-config').then(v=>{if(live)update(JSON.stringify(v,null,2))}).catch(e=>{if(live)configFail(String(e))})
   return()=>{live=false}
 },[])
 useEffect(()=>{
   void poll()
   const timer=setInterval(()=>void poll(),5000)
   return()=>{generation.current++;clearInterval(timer)}
 },[poll])
 async function change(c:Client,grant:boolean){
   if(pending)return
   if(!grant&&c.contest&&!window.confirm(`结束会话 ${c.code} 的授权？结束后旧令牌立即失效，外部 Agent 需要重新连接并重新授权。`))return
   show('');warn('');lock(true)
   try{
     await api(grant?'bridge-grant':'bridge-revoke',c.code,...(grant?[contest]:[]))
     if(grant){setRevoked(false);show('已授权 '+contest+' 摘要。授权长期有效，直到手动点「结束授权」。')}
     else{setRevoked(true);show(c.contest?'已结束授权并撤销该会话，旧令牌立即失效。':'已拒绝并断开该会话。')}
     await poll()
   }catch(e){warn(String(e))}finally{lock(false)}
 }
 async function copyPrompt(){
   if(!config)return
   show('');warn('')
   try{
     const cfg=JSON.parse(config) as McpConfig
     const ok=await writeClipboard(buildPrompt(cfg,contest))
     show(ok?'已复制接入提示词（含本机 MCP 配置、令牌获取与授权指引），请直接粘贴给外部 Agent。':'剪贴板不可用，请展开下方配置手工复制到外部 Agent。')
   }catch{
     show('剪贴板不可用，请展开下方配置手工复制到外部 Agent。')
   }
 }
 const granted=clients?.filter(c=>!!c.contest).length??0
 const statusText=clients===undefined?'连接状态未知':clients.length===0?(revoked?'已撤销授权（旧令牌已失效）':'未连接'):granted>0?`已连接 ${clients.length} 个会话 · 已授权 ${granted} 个`:`已连接 ${clients.length} 个会话 · 等待本机授权`
 return <section><h2>外部 Agent 接入 · MCP</h2>
   <p>点「复制外部 Agent 接入提示词」后把整套指令粘贴给外部 Agent（Claude Code、Codex 等），它会按提示词启动本机 stdio MCP、把会话编号交给你确认，然后开始只读查询。本会话只开放本场题号、复核状态、时间线元数据与用量摘要，无原件、正文、密钥或平台写入权限。</p>
   <p>授权一次后长期有效，不再 30 分钟自动过期；如需收回访问，请在下面对应会话上点「结束授权」，旧令牌立即失效。</p>
   <div className="actions">
   <button type="button" className="primary" disabled={!config} onClick={()=>void copyPrompt()}><Copy/>复制外部 Agent 接入提示词</button>
   <button type="button" disabled={pending} onClick={()=>void poll()}><RefreshCw/>刷新会话</button>
   </div>
   <details><summary>查看本机 MCP 配置</summary><pre className="path">{config}</pre></details>
   {configError&&<p role="alert">{configError}</p>}
   {error&&<p role="alert">{error}</p>}{message&&<p role="status">{message}</p>}
   <p className="hint" data-testid="mcp-status">授权状态：<b>{statusText}</b></p>
   {clients?.length===0&&<p>暂无已初始化的外部会话。</p>}
   {clients?.map(c=><div className="wallet" key={c.code}><strong>{c.name||'未具名客户端'} {c.version}　{c.code}</strong>
     <p>{!c.ready?'等待初始化完成':c.contest?'已授权 '+c.contest+'（长期有效，直至手动结束授权）':'等待本机授权'}　MCP {c.protocol}</p>
     <small>最近活动 {time(c.last_ms)}　{c.contest?'有效期：手动结束授权前长期有效':'协商有效期至 '+time(c.expires_ms)}</small>
     <div className="actions">
       {!c.contest&&<button type="button" disabled={pending||!contest||!c.ready} onClick={()=>void change(c,true)}>允许读取{contest?' '+contest+' ':''}摘要</button>}
       {c.contest
         ?<button type="button" className="primary" style={{background:'var(--bad)',borderColor:'var(--bad)',color:'#fff'}} disabled={pending} onClick={()=>void change(c,false)}><ShieldOff/>结束授权</button>
         :<button type="button" disabled={pending} onClick={()=>void change(c,false)}>拒绝并断开</button>}
     </div></div>)}
   <details onToggle={e=>toggle(e.currentTarget.open)} className="eventlog">
     <summary>近期会话记录</summary>
     <p>仅列工作区最近 50 条已记录事件。连续限流只记录第一次。断线时间与协商过期时间为后台发现的时间；已授权会话不再自动过期。记录不含查询正文或授权口令。</p>
     {eventError&&<p role="alert">{eventError}</p>}
     {!events?.length&&!eventError&&<small>{events?'暂无会话记录。':'正在核对…'}</small>}
     {events?.map((e,i)=><div key={i}><time>{time(e.ms)}</time><code>{e.client}</code><span>{actions[e.action]}</span></div>)}
   </details>
 </section>
}
