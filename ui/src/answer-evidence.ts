// 批次 C：回答依据统一推导（来源 / 数据时间 / 覆盖题数 / 状态）。
// 只使用已有会话事件与工具摘要（ts / args / summary / ok / tier / executed / verified），
// 不读取模型自述来推断“已执行/已核验”，无数据时明确返回未知或未覆盖。
export type AnswerStatus='建议'|'待确认'|'已执行'|'已核验'|'部分失败'
export type AnswerStatusKey='advice'|'pending'|'executed'|'verified'|'partial'
export type EvidenceTool={
 tool:string;
 tier?:string;
 ok:boolean;
 running?:boolean;
 summary?:string;
 error?:string;
 args?:Record<string,unknown>;
 ts?:number;
 duration_ms?:number;
 verified?:boolean;
}
export type EvidenceApproval={id?:string;tool?:string;decision?:string;executed?:boolean;verified?:boolean}
export type EvidencePending={id:string;tool?:string;label?:string;tier?:string}
export type SnapshotHint={totalTasks?:number;byContest?:Record<string,number>}
export type AnswerEvidence={
 status:AnswerStatus;
 statusKey:AnswerStatusKey;
 statusNote:string;
 contest:string;
 contestKnown:boolean;
 dataTime:number|null;
 dataTimeNote:string;
 coverageCount:number|null;
 coverageText:string;
 basis:string;
 tools:EvidenceTool[];
 approvals:EvidenceApproval[];
 readOnly:string[];
 executed:string[];
 unexecuted:string[];
}

const normTier=(tier?:string):'T0'|'T1'|'T2'|'OTHER'=>{
 const up=String(tier||'').toUpperCase()
 return up==='T0'?'T0':up==='T1'?'T1':up==='T2'?'T2':'OTHER'
}

export function clipText(text:string,max=70):string{
 const t=String(text||'').replace(/\s+/g,' ').trim()
 return t.length>max?t.slice(0,max)+'…':t
}

export function deriveAnswerEvidence(input:{
 tools?:EvidenceTool[];
 approvals?:EvidenceApproval[];
 pending?:EvidencePending[];
 fallbackContest?:string;
 fallbackSnapshot?:SnapshotHint;
 turnError?:boolean;
}):AnswerEvidence{
 const tools=(input.tools||[]).filter(Boolean)
 const approvals=(input.approvals||[]).filter(Boolean)
 const pending=(input.pending||[]).filter(p=>!!p&&!!p.id)
 const succeeded=tools.filter(t=>t.ok&&!t.running)
 const failed=tools.filter(t=>!t.ok&&!t.running)
 const running=tools.filter(t=>!!t.running)
 const pendingUn=pending.filter(p=>!approvals.some(a=>a&&a.id===p.id))
 const approvedExecuted=approvals.filter(a=>!!a&&a.executed===true&&a.decision!=='deny')
 const denied=approvals.filter(a=>!!a&&(a.decision==='deny'||a.executed===false))
 const verified=succeeded.some(t=>t.verified===true)||approvedExecuted.some(a=>a.verified===true)
 const execTools=succeeded.filter(t=>{
  const k=normTier(t.tier)
  return k==='T1'||k==='T2'
 })
 const readTools=succeeded.filter(t=>normTier(t.tier)==='T0')
 const anyError=!!input.turnError

 let status:AnswerStatus
 let statusKey:AnswerStatusKey
 let statusNote:string
 if(pendingUn.length){
  status='待确认';statusKey='pending'
  statusNote=`${pendingUn.length} 项操作等待确认（尚未执行）`
 }else if(verified){
  status='已核验';statusKey='verified'
  statusNote='存在明确核验记录'
 }else if(failed.length||anyError){
  status='部分失败';statusKey='partial'
  const parts:string[]=[]
  if(failed.length)parts.push(`${failed.length} 条工具失败`)
  if(anyError)parts.push('本轮出现错误')
  if(succeeded.length)parts.push(`${succeeded.length} 条成功`)
  statusNote=parts.join('，')||'本轮执行失败'
 }else if(execTools.length||approvedExecuted.length){
  status='已执行';statusKey='executed'
  const names=[...execTools.map(t=>t.tool),...approvedExecuted.map(a=>a.tool||'操作')]
  statusNote='依据工具执行记录：'+Array.from(new Set(names)).join('、')
 }else{
  status='建议';statusKey='advice'
  statusNote=tools.length?'仅有只读查询或文本回复，未执行写入操作':'无工具记录，仅为模型文本（不作为执行或核验依据）'
 }
 if(denied.length&&statusKey!=='partial')statusNote+=`；${denied.length} 项被拒绝未执行`

 // 所用赛事：优先工具参数/工具摘要中的赛事编号，否则回退当前所选赛事，完全缺失时为未知。
 const contests:string[]=[]
 const addContest=(value:unknown)=>{
  if(typeof value!=='string')return
  const s=value.trim()
  if(s&&!contests.includes(s))contests.push(s)
 }
 const summaryPatterns=[
  /赛事\s+([A-Za-z0-9_.-]+)/g,
  /题目\s+([A-Za-z0-9_.-]+)\//g,
  /已为\s+([A-Za-z0-9_.-]+)\//g,
  /已向平台提交\s+([A-Za-z0-9_.-]+)\//g,
 ]
 for(const t of tools){
  addContest(t.args?.contest)
  const summary=t.summary||''
  for(const re of summaryPatterns){
   re.lastIndex=0
   let m:RegExpExecArray|null
   while((m=re.exec(summary))!==null)addContest(m[1])
  }
 }
 const contestKnown=contests.length>0||!!input.fallbackContest
 const contest=contests.length?contests.join('、'):(input.fallbackContest?`${input.fallbackContest}（当前所选）`:'未知')

 // 数据时间：最近一次成功工具记录的 ts；没有成功记录时不臆造成当前时间。
 const tsList=succeeded.map(t=>t.ts).filter((n):n is number=>typeof n==='number'&&n>0)
 const dataTime=tsList.length?Math.max(...tsList):null
 const dataTimeNote=dataTime!=null?'':(tools.length?'本轮工具记录未提供时间':'本轮未读取档案数据')

 // 覆盖题数：从工具摘要里的明确统计与题目参数去重推导；推导不出则为未知/未覆盖。
 let snapshotTotal:number|null=null
 const listCounts=new Map<string,number>()
 const taskKeys=new Set<string>()
 for(const t of succeeded){
  const summary=t.summary||''
  if(t.tool==='snapshot'){
   const m=summary.match(/当前\s*(\d+)\s*个赛事[、,，]\s*(\d+)\s*道题/)
   if(m)snapshotTotal=Number(m[2])
  }
  if(t.tool==='list_tasks'){
   const m=summary.match(/共\s*(\d+)\s*题/)
   const ck=String(t.args?.contest||'')
   if(m)listCounts.set(ck,Number(m[1]))
   else if(summary.includes('暂无题目'))listCounts.set(ck,0)
  }
  const task=t.args?.task
  if(typeof task==='string'&&task.trim()){
   taskKeys.add(String(t.args?.contest||'')+'/'+task.trim())
  }
 }
 const fb=input.fallbackSnapshot
 if(fb){
  if(snapshotTotal==null&&typeof fb.totalTasks==='number'&&succeeded.some(t=>t.tool==='snapshot')){
   snapshotTotal=fb.totalTasks
  }
  const by=fb.byContest||{}
  for(const t of succeeded){
   if(t.tool!=='list_tasks')continue
   const ck=String(t.args?.contest||'')
   if(listCounts.has(ck))continue
   if(ck&&typeof by[ck]==='number')listCounts.set(ck,by[ck])
   else if(!ck){
    const keys=Object.keys(by)
    if(keys.length===1)listCounts.set('',by[keys[0]])
   }
  }
 }
 const listSum=listCounts.size?Array.from(listCounts.values()).reduce((a,b)=>a+b,0):null
 const candidates:number[]=[]
 if(snapshotTotal!=null)candidates.push(snapshotTotal)
 if(listSum!=null)candidates.push(listSum)
 if(taskKeys.size)candidates.push(taskKeys.size)
 const coverageCount=candidates.length?Math.max(...candidates):null
 let coverageText:string
 if(coverageCount!=null){
  const sources:string[]=[]
  if(snapshotTotal!=null&&snapshotTotal===coverageCount)sources.push('工作区快照')
  if(listSum!=null&&listSum===coverageCount)sources.push('列题摘要')
  if(taskKeys.size===coverageCount&&taskKeys.size>0)sources.push('题目参数')
  coverageText=`${coverageCount} 题（${sources.join('/')||'工具摘要'}）`
 }else if(readTools.length){
  coverageText='未知（工具结果未含覆盖统计）'
 }else{
  coverageText=tools.length?'未覆盖（本轮无成功数据读取）':'未覆盖（本轮未读取数据）'
 }

 const basis=tools.length
  ?`工具记录 ${tools.length} 条（成功 ${succeeded.length}${failed.length?` / 失败 ${failed.length}`:''}）`
  :'无工具记录（仅模型文本）'
 const readOnly=readTools.map(t=>`${t.tool}${t.summary?`：${clipText(t.summary,80)}`:''}`)
 const executed:string[]=[]
 for(const t of execTools)executed.push(`${t.tool}${t.summary?`：${clipText(t.summary,80)}`:''}`)
 for(const a of approvedExecuted)executed.push(`${a.tool||'操作'}（已确认执行）`)
 const unexecuted:string[]=[]
 if(pendingUn.length)unexecuted.push(`待确认未执行（${pendingUn.length} 项）：${pendingUn.map(p=>p.tool||p.label||'工具').join('、')}`)
 if(running.length)unexecuted.push(`进行中未返回（${running.length} 项）：${running.map(t=>t.tool).join('、')}`)
 if(!unexecuted.length)unexecuted.push('无待确认/进行中的未执行操作')

 return {
  status,statusKey,statusNote,contest,contestKnown,
  dataTime,dataTimeNote,coverageCount,coverageText,basis,
  tools,approvals,readOnly,executed,unexecuted,
 }
}

// 外部材料/凭据/私密路径的默认脱敏提示：只做前端可见提醒，不改变真实授权与外发行为。
export function scanUntrustedInput(text:string):string[]{
 const out:string[]=[]
 if(!text)return out
 if(/[A-Za-z]:\\|\\\\[A-Za-z0-9._-]+\\|\/(?:home|Users|root|etc|var|opt)\//.test(text))out.push('疑似本地/私密路径')
 if(/(?:api[_-]?key|access[_-]?token|refresh[_-]?token|password|passwd|secret|authorization)\s*[:=：]/i.test(text)||/Bearer\s+[A-Za-z0-9._-]{8,}/i.test(text))out.push('疑似凭据/令牌')
 if(/\b(?:sk|pk|ghp|gho|glpat|xoxb|xoxp|AKIA)[-_]?[A-Za-z0-9_-]{10,}\b/.test(text))out.push('疑似密钥')
 if(/-----BEGIN [A-Z ]*PRIVATE KEY-----/.test(text))out.push('疑似私钥')
 return out
}

export function isNetworkError(text:string):boolean{
 return /network|failed to fetch|fetch failed|load failed|timed out|timeout|econn|enotfound|econnreset|socket|connection (?:refused|reset|closed)|网络|连接中断|连接失败|无法连接|请求超时|超时/i.test(String(text||''))
}
