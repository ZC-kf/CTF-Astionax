import {useEffect,useState} from 'react'
import {BookOpen,CircleAlert,Lightbulb,RefreshCw,Save,Search,Wrench} from 'lucide-react'
import {api,time,type HarnessAutomation,type HarnessAutomationResult,type HarnessExperience,type HarnessExperienceList,type HarnessPolicyResult,type HarnessSettingsList,type HarnessSettingsSetResult,type HarnessSettingItem,type HarnessSimpleResult,type HarnessSkill,type HarnessSkillList,type HarnessSkillLoad,type HarnessStatus,type HarnessToolInfo,type HarnessToolList} from './archive'
import {PageTabs} from './pagetabs'

// ---------- 第 11 批：设置 → Agent（技能 / 经验 / 规则 / 工具与审批 / 自动化） ----------
export type AgentSettingsProps={
 busy?:boolean;
 error?:string;
 run:(fn:()=>Promise<void>)=>void;
 notify:(m:string)=>void;
}
type SetTab='skills'|'experience'|'rules'|'tools'|'automation'
type AutoRule={id?:string;label?:string;enabled?:boolean;ready?:boolean;state?:string;detail?:string;last_ms?:number|null;missing?:string[];error?:string|null;actions_count?:number}
type AutoStatus={ok?:boolean;at_ms?:number;tick_seconds?:number;last_auto_tick_ms?:number;next_tick_ms?:number|null;rules?:AutoRule[];error?:string;platform?:{configured?:boolean;auto_sync?:boolean;last_sync_ms?:number|null;auto_ingest?:{ok?:boolean;error?:string|null;created?:number;files_downloaded?:number}|null}|null}
// automation.json 由 Rust 侧保存；paused（暂停自动值守：长任务暂停/恢复）为新增字段，旧后台可能不返回也不接受。
type AutomationView=HarnessAutomation&{paused?:boolean}
// 第 9 条：auto_handoff_btfly 缺省（undefined）按开启处理，只有显式 false 才算关闭。
const autoHandoffOf=(a?:{auto_handoff_btfly?:boolean}|null)=>a?.auto_handoff_btfly!==false
const AUTO_RULE_STATE:Record<string,string>={ok:'正常',off:'未开启',blocked:'未就绪',error:'异常',pending:'等待首轮',waiting:'等待事件',idle:'空闲'}
const SET_TABS:{id:SetTab;label:string}[]=[
 {id:'skills',label:'技能'},
 {id:'experience',label:'经验'},
 {id:'rules',label:'规则'},
 {id:'tools',label:'工具与审批'},
 {id:'automation',label:'自动化'},
]
function errText(e:unknown):string{
 if(typeof e==='string')return e
 if(e instanceof Error)return e.message
 if(e&&typeof e==='object'&&'message' in e)return String((e as {message:unknown}).message)
 try{return String(e)}catch{return '未知错误'}
}
function tierOf(tier:string|undefined):'T0'|'T1'|'T2'|'T3'{
 const up=String(tier||'').toUpperCase()
 return up==='T1'?'T1':up==='T2'?'T2':up==='T3'?'T3':'T0'
}
function settingItem(list:HarnessSettingsList|undefined,key:string):HarnessSettingItem|undefined{
 const root=list?.settings&&typeof list.settings==='object'?list.settings:list
 for(const group of root?.groups??[]){
  for(const item of group?.items??[]){
   if(item&&item.key===key)return item
  }
 }
 return undefined
}

export function AgentSettings({busy,run,notify}:AgentSettingsProps){
 const [tab,setTab]=useState<SetTab>('skills')
 const [problem,setProblem]=useState('')
 const [status,setStatus]=useState<HarnessStatus|null>(null)
 // 技能
 const [skills,setSkills]=useState<HarnessSkill[]>([])
 const [skillsLoading,setSkillsLoading]=useState(false)
 const [skillsLoaded,setSkillsLoaded]=useState(false)
 const [skillBusy,setSkillBusy]=useState('')
 const [skillView,setSkillView]=useState<{name:string;content:string;source?:string}|null>(null)
 // 经验
 const [experiences,setExperiences]=useState<HarnessExperience[]>([])
 const [expLoading,setExpLoading]=useState(false)
 const [expLoaded,setExpLoaded]=useState(false)
 const [expSaving,setExpSaving]=useState('')
 const [newScope,setNewScope]=useState('global')
 const [newTrigger,setNewTrigger]=useState('')
 const [newLesson,setNewLesson]=useState('')
 const [expQuery,setExpQuery]=useState('')
 const [expSearching,setExpSearching]=useState(false)
 const [expResults,setExpResults]=useState<HarnessExperience[]|null>(null)
 const [expSearched,setExpSearched]=useState('')
 // 规则
 const [rulesText,setRulesText]=useState('')
 const [rulesReady,setRulesReady]=useState(false)
 const [rulesLoading,setRulesLoading]=useState(false)
 const [rulesSaving,setRulesSaving]=useState(false)
 const [rulesMsg,setRulesMsg]=useState<{ok:boolean;text:string}|null>(null)
 // 工具与审批
 const [tools,setTools]=useState<HarnessToolInfo[]>([])
 const [toolsLoading,setToolsLoading]=useState(false)
 const [toolsLoaded,setToolsLoaded]=useState(false)
 const [allow,setAllow]=useState<string[]>([])
 const [policyLoaded,setPolicyLoaded]=useState(false)
 const [policyBusy,setPolicyBusy]=useState('')
 // 自动化
 const [automation,setAutomation]=useState<AutomationView|null>(null)
 const [autoLoading,setAutoLoading]=useState(false)
 const [autoLoaded,setAutoLoaded]=useState(false)
 const [autoSaving,setAutoSaving]=useState(false)
 const [autoHandoff,setAutoHandoff]=useState(true)
 const [autoPaused,setAutoPaused]=useState(false)
 const [pauseSupported,setPauseSupported]=useState<boolean|null>(null)
 const [tickSeconds,setTickSeconds]=useState('20')
 const [maxSteps,setMaxSteps]=useState('6')
 const [swarmPort,setSwarmPort]=useState('9400')
 const [autoMsg,setAutoMsg]=useState<{ok:boolean;text:string}|null>(null)
 const [autoStatus,setAutoStatus]=useState<AutoStatus|null>(null)

 useEffect(()=>{
  let alive=true
  api<HarnessStatus>('harness-status','{}').then(v=>{if(alive&&v&&typeof v==='object')setStatus(v)}).catch(()=>{})
  return ()=>{alive=false}
 },[])

 useEffect(()=>{
  setProblem('')
  if(tab==='skills')void loadSkills()
  else if(tab==='experience')void loadExperiences()
  else if(tab==='rules')void loadRules()
  else if(tab==='tools')void loadTools()
  else if(tab==='automation')void loadAutomation()
  // eslint-disable-next-line react-hooks/exhaustive-deps
 },[tab])

 function refreshTab(){
  setProblem('')
  if(tab==='skills')void loadSkills()
  else if(tab==='experience')void loadExperiences()
  else if(tab==='rules')void loadRules()
  else if(tab==='tools')void loadTools()
  else if(tab==='automation')void loadAutomation()
 }

 // ---------------- 技能 ----------------
 async function loadSkills(){
  setSkillsLoading(true)
  try{
   const v=await api<HarnessSkillList>('skill-list','{}')
   if(v?.ok===false)throw new Error(v.error||'读取技能失败')
   setSkills(Array.isArray(v?.skills)?v.skills:[])
   setSkillsLoaded(true)
  }catch(e){setProblem('读取技能失败：'+errText(e))}
  finally{setSkillsLoading(false)}
 }
 function toggleSkill(s:HarnessSkill,enabled:boolean){
  if(skillBusy||busy)return
  setSkillBusy(s.name);setProblem('')
  void run(async()=>{
   try{
    const v=await api<HarnessSimpleResult>('skill-save',JSON.stringify({name:s.name,enabled}))
    if(v&&v.ok===false)throw new Error(v.error||'保存技能启用状态失败')
    setSkills(list=>list.map(x=>x.name===s.name?{...x,enabled}:x))
    notify('已'+(enabled?'启用':'停用')+'技能 '+s.name+'。')
   }catch(e){
    const msg='保存技能启用状态失败：'+errText(e)
    setProblem(msg)
    throw e
   }finally{setSkillBusy('')}
  })
 }
 async function viewSkill(name:string){
  setProblem('')
  if(skillView?.name===name){setSkillView(null);return}
  try{
   const v=await api<HarnessSkillLoad>('skill-load',JSON.stringify({name}))
   setSkillView({name:typeof v?.name==='string'&&v.name?v.name:name,content:typeof v?.content==='string'?v.content:'',source:v?.source})
  }catch(e){setProblem('读取技能内容失败：'+errText(e))}
 }
 function useSkillInAgent(){
  try{window.dispatchEvent(new CustomEvent('ccb-goto',{detail:{page:'agent'}}))}catch{}
 }
 function goModels(){
  try{window.dispatchEvent(new CustomEvent('ccb-goto',{detail:{page:'settings',tab:'models'}}))}catch{}
 }

 // ---------------- 经验 ----------------
 async function loadExperiences(){
  setExpLoading(true)
  try{
   const v=await api<HarnessExperienceList>('experience-list','{}')
   if(v?.ok===false)throw new Error(v.error||'读取经验失败')
   setExperiences(Array.isArray(v?.experiences)?v.experiences:[])
   setExpLoaded(true)
  }catch(e){setProblem('读取经验失败：'+errText(e))}
  finally{setExpLoading(false)}
 }
 function saveExperience(payload:Record<string,unknown>,key:string,okMsg?:string){
  if(expSaving)return
  setExpSaving(key);setProblem('')
  void run(async()=>{
   try{
    const v=await api<HarnessSimpleResult>('experience-save',JSON.stringify(payload))
    if(v&&v.ok===false)throw new Error(v.error||'保存经验失败')
    await loadExperiences()
    if(okMsg)notify(okMsg)
   }catch(e){
    const msg='保存经验失败：'+errText(e)
    setProblem(msg)
    throw e
   }finally{setExpSaving('')}
  })
 }
 function addExperience(){
  const scope=newScope.trim()||'global'
  const trigger=newTrigger.trim()
  const lesson=newLesson.trim()
  if(!trigger||!lesson){setProblem('请填写触发条件与经验内容。');return}
  if(expSaving)return
  setExpSaving('new');setProblem('')
  void run(async()=>{
   try{
    const v=await api<HarnessSimpleResult>('experience-save',JSON.stringify({scope,trigger,lesson,confidence:'confirmed'}))
    if(v&&v.ok===false)throw new Error(v.error||'保存经验失败')
    setNewTrigger('');setNewLesson('')
    await loadExperiences()
    notify('已新增经验。')
   }catch(e){
    const msg='保存经验失败：'+errText(e)
    setProblem(msg)
    throw e
   }finally{setExpSaving('')}
  })
 }
 async function searchExperiences(){
  const query=expQuery.trim()
  if(!query){setExpResults(null);setExpSearched('');setProblem('请输入搜索关键词。');return}
  setExpSearching(true);setProblem('')
  try{
   const v=await api<{ok?:boolean;items?:HarnessExperience[];error?:string}>('experience-search',JSON.stringify({query,limit:8}))
   if(v?.ok===false)throw new Error(v.error||'搜索经验失败')
   setExpResults(Array.isArray(v?.items)?v.items:[])
   setExpSearched(query)
  }catch(e){setProblem('搜索经验失败：'+errText(e))}
  finally{setExpSearching(false)}
 }

 // ---------------- 规则 ----------------
 async function loadRules(){
  setRulesLoading(true);setRulesMsg(null)
  try{
   const v=await api<HarnessSettingsList>('settings-list','{}')
   const item=settingItem(v,'agent.rules')
   setRulesText(typeof item?.value==='string'?item.value:item?.value==null?'':String(item.value))
   setRulesReady(true)
   if(!item)setRulesMsg({ok:false,text:'设置中未找到 agent.rules 项。'})
  }catch(e){
   setRulesReady(false)
   setRulesMsg({ok:false,text:'读取规则失败：'+errText(e)})
  }finally{setRulesLoading(false)}
 }
 function saveRules(){
  if(rulesSaving||busy)return
  setRulesSaving(true);setRulesMsg(null);setProblem('')
  void run(async()=>{
   try{
    const v=await api<HarnessSettingsSetResult>('settings-set',JSON.stringify({key:'agent.rules',value:rulesText}))
    const results=Array.isArray(v?.results)?v.results:[]
    const bad=results.find(r=>r&&r.key==='agent.rules'&&r.ok===false)||results.find(r=>r&&r.ok===false)
    if(v?.ok===false||bad){
     const msg=bad?.error||v?.error||'保存规则失败'
     setRulesMsg({ok:false,text:'保存失败：'+msg})
     throw new Error(msg)
    }
    setRulesMsg({ok:true,text:'规则已保存。'})
    notify('规则已保存。')
   }catch(e){
    setRulesMsg(prev=>prev??{ok:false,text:'保存失败：'+errText(e)})
    throw e
   }finally{setRulesSaving(false)}
  })
 }

 // ---------------- 工具与审批 ----------------
 async function loadTools(){
  setToolsLoading(true);setProblem('')
  try{
   const [tv,pv]=await Promise.all([
    api<HarnessToolList|HarnessToolInfo[]>('harness-tools','{}'),
    api<HarnessPolicyResult>('harness-policy-get','{}'),
   ])
   const list=Array.isArray(tv)?tv:(Array.isArray(tv?.tools)?tv.tools:[])
   setTools(list.filter(t=>t&&typeof t.name==='string'))
   setToolsLoaded(true)
   const policy=pv?.policy
   setAllow(Array.isArray(policy?.allow)?policy.allow.filter((x):x is string=>typeof x==='string'):[])
   setPolicyLoaded(true)
  }catch(e){setProblem('读取工具与审批策略失败：'+errText(e))}
  finally{setToolsLoading(false)}
 }
 function toggleAllow(tool:string,next:boolean){
  if(policyBusy||busy)return
  setPolicyBusy(tool);setProblem('')
  void run(async()=>{
   try{
    const v=await api<HarnessPolicyResult>('harness-policy-set',JSON.stringify({tool,allow:next}))
    if(v&&v.ok===false)throw new Error(v.error||'保存审批策略失败')
    const list=v?.policy?.allow
    setAllow(Array.isArray(list)?list.filter((x):x is string=>typeof x==='string'):(next?Array.from(new Set([...allow,tool])):allow.filter(x=>x!==tool)))
    notify(next?'已加入始终允许：'+tool+'。':'已移出始终允许：'+tool+'。')
   }catch(e){
    const msg='保存审批策略失败：'+errText(e)
    setProblem(msg)
    throw e
   }finally{setPolicyBusy('')}
  })
 }

 // ---------------- 自动化 ----------------
 function applyAutomation(a:AutomationView|null|undefined){
  setAutomation(a??null)
  if(!a)return
  setAutoHandoff(autoHandoffOf(a))
  setAutoPaused(a.paused===true)
  if(typeof a.paused==='boolean')setPauseSupported(true)
  setTickSeconds(a.tick_seconds!=null?String(a.tick_seconds):'20')
  setMaxSteps(a.max_steps!=null?String(a.max_steps):'6')
  setSwarmPort(a.swarm_msg_port!=null?String(a.swarm_msg_port):'9400')
 }
 async function loadAutomation(){
  setAutoLoading(true);setAutoMsg(null);setProblem('')
  try{
   const [v,st]=await Promise.all([
    api<HarnessAutomationResult>('automation-get','{}'),
    api<AutoStatus>('automation-status','{}').catch(()=>null),
   ])
   if(v?.ok===false)throw new Error(v.error||'读取自动化设置失败')
   applyAutomation((v?.automation??null) as AutomationView|null)
   setAutoStatus(st)
   setAutoLoaded(true)
  }catch(e){setProblem('读取自动化设置失败：'+errText(e))}
  finally{setAutoLoading(false)}
 }
 function saveAutomation(){
  if(autoSaving||busy)return
  const tick=Number(tickSeconds)
  const steps=Number(maxSteps)
  const port=Number(swarmPort)
  if(!Number.isInteger(tick)||tick<5||tick>900){setAutoMsg({ok:false,text:'巡检间隔须为 5–900 的整数秒。'});return}
  if(!Number.isInteger(steps)||steps<2||steps>12){setAutoMsg({ok:false,text:'单轮最大步数须为 2–12 的整数。'});return}
  if(!Number.isInteger(port)||port<1||port>65535){setAutoMsg({ok:false,text:'蜂群消息端口须为 1–65535 的整数。'});return}
  setAutoSaving(true);setAutoMsg(null);setProblem('')
  void run(async()=>{
   try{
    const patch:Record<string,unknown>={auto_handoff_btfly:autoHandoff,tick_seconds:tick,max_steps:steps,swarm_msg_port:port,paused:autoPaused}
    let v=await api<HarnessAutomationResult>('automation-set',JSON.stringify({patch}))
    let droppedPause=false
    if(v&&v.ok===false&&/paused/i.test(String(v.error||''))&&/未知|不允许|不支持|unsupported|unknown/i.test(String(v.error||''))){
     // 兼容尚未支持 paused 的旧后台：去掉 paused 重试其余设置，并明确告知暂停未生效。
     const rest:Record<string,unknown>={...patch}
     delete rest.paused
     v=await api<HarnessAutomationResult>('automation-set',JSON.stringify({patch:rest}))
     droppedPause=true
    }
    if(v&&v.ok===false)throw new Error(v.error||'保存自动化设置失败')
    // 保存成功回读后台真实值（不拿本地状态冒充已生效）。
    let back:AutomationView|null=null
    try{const g=await api<HarnessAutomationResult>('automation-get','{}');back=(g?.automation??null) as AutomationView|null}catch{/* 回读失败时退回 automation-set 返回或本次 patch */}
    const next:AutomationView=back??((v?.automation as AutomationView|undefined)??{...patch,updated_ms:Date.now()})
    applyAutomation(next)
    setAutoLoaded(true)
    if(droppedPause){
     setPauseSupported(false)
     setAutoMsg({ok:false,text:'当前后台版本不支持暂停字段（paused）：其余自动化设置已保存，暂停未生效；请更新后台版本后再试。'})
     notify('自动化设置已保存（暂停字段未生效）。')
    }else if(autoPaused&&next.paused!==true){
     setAutoMsg({ok:false,text:'已保存，但后台回读未确认暂停状态（可能版本较旧）：请稍后重新读取确认。'})
     notify('自动化设置已保存。')
    }else{
     setAutoMsg({ok:true,text:autoPaused?'自动化设置已保存，自动值守已暂停（手动操作不受影响）。':'自动化设置已保存，自动值守运行中。'})
     notify('自动化设置已保存。')
    }
   }catch(e){
    const msg='保存自动化设置失败：'+errText(e)
    setAutoMsg({ok:false,text:msg})
    throw e
   }finally{setAutoSaving(false)}
  })
 }

 const model=status?.model
 const configured=!!(model&&model.configured)
 const t2Tools=tools.filter(t=>tierOf(t.tier)==='T2')
 const otherTools=tools.filter(t=>tierOf(t.tier)!=='T2')

 return <div className="agentset" data-testid="agent-settings">
  <PageTabs tabs={SET_TABS} active={tab} onChange={id=>setTab(id as SetTab)} label="Agent 设置分区" right={<button type="button" className="plain" disabled={busy} onClick={refreshTab}><RefreshCw/>刷新</button>}/>
  {problem&&<p className="harness-fail agentset-msg" role="alert">{problem}</p>}

  {tab==='skills'&&<div className="agentset-section" data-testid="harness-skills">
   <p className="harness-hint">内置技能与自建技能。可启用/停用（落盘到技能状态文件），或查看全文后到 Agent 页使用。</p>
   {skillsLoading&&!skills.length&&<p className="harness-hint">正在读取技能…</p>}
   {!skillsLoading&&skillsLoaded&&!skills.length&&<p className="harness-hint">暂无技能。</p>}
   {skills.map(s=>{
    const enabled=s.enabled!==false
    const source=s.source==='user'?'自建':'内置'
    const open=skillView?.name===s.name
    return <article key={s.name} className="harness-skill" data-skill={s.name}>
     <header className="harness-skill-head">
      <div className="harness-skill-title">
       <Wrench/>
       <b>{s.name}</b>
       <span className={'harness-source '+(s.source==='user'?'user':'builtin')}>{source}</span>
       {s.risk&&<span className="harness-badge">{s.risk}</span>}
      </div>
      <label className="harness-check"><input type="checkbox" checked={enabled} disabled={skillBusy===s.name||!!busy} onChange={e=>toggleSkill(s,e.target.checked)}/><span>启用</span></label>
     </header>
     {s.description&&<p className="harness-skill-desc">{s.description}</p>}
     {s.trigger&&<p className="harness-hint">触发：{s.trigger}</p>}
     <div className="harness-row-actions">
      <button type="button" className="harness-view" onClick={()=>void viewSkill(s.name)}><BookOpen/>{open?'收起':'查看'}</button>
      <button type="button" className="harness-use" disabled={!!busy} onClick={useSkillInAgent}>去 Agent 使用</button>
     </div>
     {open&&<pre className="harness-skill-body">{skillView?.content||''}</pre>}
    </article>
   })}
  </div>}

  {tab==='experience'&&<div className="agentset-section" data-testid="harness-experience">
   <p className="harness-hint">已确认的经验会注入对话上下文；候选经验需采纳后才会生效。</p>
   <div className="agentset-toolbar">
    <div className="agentset-search">
     <input aria-label="搜索经验" placeholder="搜索已确认经验（触发条件 / 内容 / 范围）" value={expQuery} onChange={e=>setExpQuery(e.target.value)} onKeyDown={e=>{if(e.key==='Enter'){e.preventDefault();void searchExperiences()}}}/>
     <button type="button" disabled={expSearching} onClick={()=>void searchExperiences()}><Search/>{expSearching?'搜索中…':'搜索'}</button>
     {expResults&&<button type="button" className="plain" onClick={()=>{setExpResults(null);setExpSearched('');setExpQuery('')}}>清除搜索</button>}
    </div>
   </div>
   {expResults&&<div className="agentset-note">搜索「{expSearched}」命中 {expResults.length} 条已确认经验（仅已确认且启用的经验参与检索）：
    {expResults.length?<ul>{expResults.map(r=><li key={r.id}><b>{r.scope||'global'}</b> · {r.trigger||'—'} — {r.lesson||''}</li>)}</ul>:<span>无匹配经验。</span>}
   </div>}
   {expLoading&&!experiences.length&&<p className="harness-hint">正在读取经验…</p>}
   {!expLoading&&expLoaded&&!experiences.length&&<p className="harness-hint">暂无经验，可在下方新增。</p>}
   {experiences.map(e=>{
    const confirmed=e.confidence==='confirmed'
    const enabled=e.enabled!==false
    return <article key={e.id} className="harness-experience" data-experience={e.id}>
     <header className="harness-exp-head">
      <div className="harness-exp-title">
       <Lightbulb/>
       <span className={'harness-conf '+(confirmed?'confirmed':'candidate')}>{confirmed?'已确认':'候选'}</span>
       <span className="harness-badge">{e.scope||'global'}</span>
      </div>
      <label className="harness-check"><input type="checkbox" checked={enabled} disabled={expSaving===e.id+'en'||!!busy} onChange={ev=>saveExperience({id:e.id,enabled:ev.target.checked},e.id+'en')}/><span>启用</span></label>
     </header>
     <p className="harness-exp-trigger"><span>触发</span>{e.trigger||'—'}</p>
     <p className="harness-exp-lesson">{e.lesson||''}</p>
     {!confirmed&&<div className="harness-row-actions">
      <button type="button" className="primary harness-adopt" disabled={expSaving===e.id+'adopt'||!!busy} onClick={()=>saveExperience({id:e.id,confidence:'confirmed'},e.id+'adopt','已采纳经验。')}>采纳</button>
      <button type="button" className="harness-ignore" disabled={expSaving===e.id+'ign'||!!busy} onClick={()=>saveExperience({id:e.id,enabled:false},e.id+'ign','已忽略候选经验。')}>忽略</button>
     </div>}
    </article>
   })}
   <section className="harness-exp-form">
    <h3>新增经验</h3>
    <label>范围<input name="scope" value={newScope} maxLength={60} onChange={e=>setNewScope(e.target.value)} placeholder="global"/></label>
    <label>触发条件<input name="trigger" value={newTrigger} maxLength={300} onChange={e=>setNewTrigger(e.target.value)} placeholder="何时适用，例如：导出交付前"/></label>
    <label>经验内容<textarea name="lesson" rows={3} maxLength={500} value={newLesson} onChange={e=>setNewLesson(e.target.value)} placeholder="要记住的做法或教训"/></label>
    <div className="harness-row-actions">
     <button type="button" className="primary harness-exp-save" disabled={expSaving==='new'||!!busy} onClick={addExperience}><Save/>{expSaving==='new'?'保存中…':'保存'}</button>
    </div>
   </section>
  </div>}

  {tab==='rules'&&<div className="agentset-section" data-testid="harness-rules">
   <p className="harness-hint">长期规则保存在设置项 agent.rules，会注入每轮对话上下文。仅在本页修改。</p>
   {rulesLoading&&!rulesReady&&<p className="harness-hint">正在读取规则…</p>}
   {rulesReady&&<>
    <textarea className="harness-rules" name="harness_rules" aria-label="长期规则" rows={14} value={rulesText} spellCheck={false} onChange={e=>{setRulesText(e.target.value);if(rulesMsg)setRulesMsg(null)}} placeholder="每行一条规则，例如：原件只读，只新增、可撤销。"/>
    <div className="harness-row-actions">
     <button type="button" className="primary harness-rules-save" disabled={rulesSaving||!!busy} onClick={saveRules}><Save/>{rulesSaving?'保存中…':'保存'}</button>
     <button type="button" className="plain harness-rules-reload" disabled={rulesSaving||!!busy} onClick={()=>void loadRules()}><RefreshCw/>重新读取</button>
    </div>
   </>}
   {!rulesLoading&&!rulesReady&&<p className="harness-hint">尚未读取规则。</p>}
   {rulesMsg&&<p className={rulesMsg.ok?'harness-ok':'harness-fail'} role={rulesMsg.ok?'status':'alert'}>{rulesMsg.text}</p>}
   {status&&!configured&&<p className="harness-hint"><CircleAlert/> 中控台模型尚未连接，规则可先保存；对话前请先到模型中心连接模型。 <button type="button" className="plain agentset-goto-models" onClick={goModels}>去模型中心</button></p>}
  </div>}

  {tab==='tools'&&<div className="agentset-section" data-testid="harness-tools">
   <p className="harness-hint">工具分级：T0 只读、T1 本地低风险动作自动执行；T2 动作默认需要确认，可加入「始终允许」名单；T3 不在可调用范围，始终拒绝。审批模式（需要确认 / 自动通过）在 Agent 页右侧切换，自动通过仅对 T2 生效。</p>
   {toolsLoading&&!tools.length&&<p className="harness-hint">正在读取工具列表…</p>}
   {toolsLoaded&&!tools.length&&<p className="harness-hint">暂无工具。</p>}
   <p className="harness-hint">T2 工具（{t2Tools.length}）{policyLoaded?' · 已始终允许 '+allow.filter(a=>t2Tools.some(t=>t.name===a)).length+' 个':''}</p>
   {t2Tools.map(t=>{
    const checked=allow.includes(t.name)
    return <div className="agentset-tool" key={t.name} data-tool={t.name}>
     <div><b>{t.name}</b>{t.label&&<>　{t.label}</>}</div>
     <span className={'harness-tier t'+tierOf(t.tier).slice(1)}>{tierOf(t.tier)}</span>
     <small>{t.description||'（无描述）'}</small>
     <label className="harness-check" title="始终允许后，该 T2 工具不再逐个确认"><input type="checkbox" checked={checked} disabled={policyBusy===t.name||!!busy} onChange={e=>toggleAllow(t.name,e.target.checked)}/><span>始终允许</span></label>
    </div>
   })}
   {otherTools.length>0&&<details className="agentset-other">
    <summary>查看其余工具（{otherTools.length}）</summary>
    {otherTools.map(t=><div className="agentset-tool" key={t.name} data-tool={t.name}>
     <div><b>{t.name}</b>{t.label&&<>　{t.label}</>}</div>
     <span className={'harness-tier t'+tierOf(t.tier).slice(1)}>{tierOf(t.tier)}</span>
     <small>{t.description||'（无描述）'}</small>
     <small className="agentset-tag">{tierOf(t.tier)==='T3'?'始终拒绝':tierOf(t.tier)==='T0'?'只读 · 无需确认':'本地动作 · 自动执行'}</small>
    </div>)}
   </details>}
  </div>}

  {tab==='automation'&&<div className="agentset-section" data-testid="harness-automation">
   <p className="harness-hint">自动化开关保存在工作区 automation.json：<b>auto_handoff_btfly 默认开启</b>（旧配置缺该字段时按开启处理）。自动交接只在配置就绪时才会为蜂群未解题/超时未解题建单、投递 BTFLy、收取回传并提交；也可在「比赛工具 → 交接与提交网关」按赛事单独开关自动值守（赛事级 auto 默认开启）。修改后下一轮巡检生效。</p>
   {autoLoading&&!automation&&<p className="harness-hint">正在读取自动化设置…</p>}
   {autoStatus&&autoStatus.rules&&autoStatus.rules.length>0&&<div className="agentset-auto-status" data-testid="automation-status">
    <div className="agentset-auto-head">
     <b>自动值守状态</b>
     <small>{autoStatus.last_auto_tick_ms?'最近巡检 '+time(autoStatus.last_auto_tick_ms):'尚未巡检'}{autoStatus.tick_seconds?' · 间隔 '+autoStatus.tick_seconds+' 秒':''} · 归档后台常驻时钟推进（退出界面不中断）</small>
    </div>
    {autoStatus.rules.map(r=><div className={'agentset-auto-rule '+(r.state||'')} key={r.id||r.label} data-rule={r.id}>
     <div><b>{r.label||r.id}</b><span className={'mc-pill '+(r.state==='ok'?'ok':r.state==='error'?'bad':r.state==='off'?'':'warn')}>{AUTO_RULE_STATE[r.state||'']||r.state||'未知'}</span></div>
     <p>{r.detail||'—'}</p>
     {Array.isArray(r.missing)&&r.missing.length>0&&<p className="harness-fail" role="note">缺少：{r.missing.join('；')}</p>}
     {r.last_ms?<small>最近：{time(r.last_ms)}</small>:null}
    </div>)}
   </div>}
   {autoLoaded&&<>
    <div className="agentset-auto">
     <label className="agentset-check"><input type="checkbox" checked={autoHandoff} disabled={autoSaving||!!busy} onChange={e=>{setAutoHandoff(e.target.checked);setAutoMsg(null)}}/><span>启用自动交接 BTFLy（auto_handoff_btfly · 全局总开关，默认开启）</span></label>
     <label>巡检间隔（秒，5–900）<input type="number" min={5} max={900} step={1} value={tickSeconds} disabled={autoSaving||!!busy} onChange={e=>{setTickSeconds(e.target.value);setAutoMsg(null)}}/></label>
     <label>单轮最大步数（2–12）<input type="number" min={2} max={12} step={1} value={maxSteps} disabled={autoSaving||!!busy} onChange={e=>{setMaxSteps(e.target.value);setAutoMsg(null)}}/></label>
     <label>蜂群消息端口（1–65535）<input type="number" min={1} max={65535} step={1} value={swarmPort} disabled={autoSaving||!!busy} onChange={e=>{setSwarmPort(e.target.value);setAutoMsg(null)}}/></label>
     <div className="harness-row-actions">
      <button type="button" className="primary harness-auto-save" disabled={autoSaving||!!busy} onClick={saveAutomation}><Save/>{autoSaving?'保存中…':'保存自动化设置'}</button>
      <button type="button" className="plain" disabled={autoSaving||!!busy} onClick={()=>void loadAutomation()}><RefreshCw/>重新读取</button>
     </div>
    </div>
    <div className="agentset-auto-status agentset-autopause" data-testid="automation-pause">
     <label className="harness-check"><input type="checkbox" name="paused" checked={autoPaused} disabled={autoSaving||!!busy||pauseSupported===false} onChange={e=>{setAutoPaused(e.target.checked);setAutoMsg(null)}}/><span>暂停自动值守（长任务暂停/恢复）</span></label>
     <p className="harness-hint">暂停只跳过自动处理（自动巡检的自动建单/投递/收取/提交与自动交接），不停止手动操作：手动生成交接、投递、提交与平台同步仍可正常使用；取消勾选即恢复自动值守。</p>
     {pauseSupported===false&&<p className="harness-fail" role="note">当前后台版本未提供 paused 字段，保存后暂停不会生效；请更新后台后再试。</p>}
    </div>
    <p className="agentset-note">当前：自动交接 BTFLy {autoHandoffOf(automation)?'已启用':'已关闭'} · 自动值守 {automation?.paused===true?'已暂停':'运行中'} · 巡检 {automation?.tick_seconds??'—'} 秒 · 单轮最多 {automation?.max_steps??'—'} 步 · 蜂群端口 {automation?.swarm_msg_port??'—'}{automation?.updated_ms?` · 保存于 ${time(automation.updated_ms)}`:''}</p>
   </>}
   {status&&<p className="agentset-note">模型配置：{model?(configured?(model.verified?'中控台模型已验证连接':'中控台模型已配置（未验证）'):'中控台模型未配置'):'中控台模型状态未知'}；蜂群/BTFLy 模型同步状态见「比赛工具 → 交接与提交网关」就绪卡与模型中心。 <button type="button" className="plain agentset-goto-models" onClick={goModels}>去模型中心</button></p>}
   {autoMsg&&<p className={autoMsg.ok?'harness-ok':'harness-fail'} role={autoMsg.ok?'status':'alert'}>{autoMsg.text}</p>}
  </div>}
 </div>
}
