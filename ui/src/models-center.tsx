import {useEffect,useRef,useState} from 'react'
import {Plus,RefreshCw,Trash2,Pencil,Activity,ChevronUp,ChevronDown} from 'lucide-react'
import {api,time} from './archive'
import {Modal} from './forms'
import './models.css'

// ---------------------------------------------------------------------------
// 类型（与后端 models.rs / models-info 契约对齐）
// ---------------------------------------------------------------------------
export type InterfaceModel={id:string;label?:string;tags?:string[];favorite?:boolean;supports_images?:boolean;chat_ok?:boolean;tools_ok?:boolean;reasoning_effort?:string;cap_checked_ms?:number}
export type ModelInterface={
 id:string;alias:string;vendor:string;protocol:string;base_url:string;account:string;group:string;enabled:boolean;has_secret:boolean;
 enabled_models?:string[];
 last_check?:LastCheck|null;
 models:InterfaceModel[];notes:string;updated_ms:number;cred_updated_ms?:number;[key:string]:unknown
}
export type AppStatus={state:'unconfigured'|'saved'|'verified'|'changed'|'failed'|'unsupported'|string;label:string;detail?:string;checked_ms?:number|null}
export type AppConfig={
 interface?:string|null;model?:string|null;saved_ms?:number|null;
 last_check?:{ok?:boolean;class?:string;checked_ms?:number;interface?:string;model?:string}|null;
 last_backup?:string|null;status?:AppStatus;[key:string]:unknown
}
export type EnvFileInfo={path:string;exists:boolean;has_model_config:boolean;placeholder:boolean}
export type PreviewChange={key:string;before:string;after:string}
export type ApplyPreview={app:string;env_path:string;exists:boolean;changes:PreviewChange[];unknown_lines_kept?:boolean;model?:string;warnings?:string[]}
export type ApplyResult={ok:true;changed:string[];backup:string|null;status?:AppStatus}
export type CheckModel={id:string;name?:string;supports_images?:boolean}
export type LastCheck={ok:boolean;class:string;http_status?:number|null;latency_ms?:number|null;checked_ms?:number|null;models_found?:number|null;models?:CheckModel[];detail?:string}
export type CheckResult={ok:boolean;class:string;label?:string;http_status?:number|null;latency_ms?:number|null;checked_ms:number;models_found?:number|null;models?:CheckModel[];detail?:string}
export type DraftCheckResult={
 ok?:boolean;class?:string;label?:string;detail?:string;note?:string;
 list_ok?:boolean;chat_ok?:boolean;tools_ok?:boolean;reasoning_effort?:unknown;
 models_found?:number|null;models?:CheckModel[];http_status?:number|null;latency_ms?:number|null;checked_ms?:number;
 [key:string]:unknown
}
export type BalanceInfo={currency:string;total:string;granted?:string;topped_up?:string}
export type BalanceWalletGroup={
 provider?:string;provider_label?:string;wallet_group_id?:string;dedupe?:string;aliases?:string[];
 merged_wallets?:number;merged_interfaces?:number;merged_reason?:string;status?:string;balances?:BalanceInfo[];counted?:boolean;
}
export type BalanceInterfaceRow={
 interface_id?:string;alias?:string;provider?:string;provider_label?:string;status?:string;status_label?:string;detail?:string;
 balances?:BalanceInfo[];low_balance?:boolean|null;wallet_group_id?:string;shared_by?:number;shared?:boolean;
}
export type BalanceWallet={
 provider:string;provider_label:string;source?:string|null;key_fp?:string;aliases:string[];interface_ids?:string[];
 status:string;status_label?:string;detail?:string;http_status?:number|null;
 is_available?:boolean|null;balances?:BalanceInfo[];low_balance?:boolean|null;
 checked_ms?:number|null;expires_ms?:number|null;age_ms?:number|null;cached?:boolean;stale?:boolean;
 endpoint?:string|null
}
export type BalanceResult={
 ok?:boolean;wallets:BalanceWallet[];now_ms?:number;ttl_ms?:number;
 total?:Record<string,string|number>;total_cny?:number|null;total_cny_text?:string|null;has_cny_balance?:boolean;low?:boolean;
 wallet_groups?:BalanceWalletGroup[];interfaces?:BalanceInterfaceRow[];
 deduped?:{interfaces?:number;wallets?:number;wallet_groups?:number;merged_wallets?:number;policy?:string;notes?:string[]}
}
export type ProbeCandidate={interface_id:string;alias:string;model:string;vendor?:string;protocol?:string;reason?:string}
export type ProbeSkip={interface_id:string;alias:string;reason:string}
export type ProbeItemResult={
 interface_id:string;alias:string;model:string;ok:boolean;status:string;
 tools_ok?:boolean|null;reasoning_effort?:string|null;cap_checked_ms?:number|null;detail?:string
}
export type ProbeBatchResult={
 ok?:boolean;dry_run?:boolean;authorized?:boolean;confirm_required?:boolean;
 candidates?:ProbeCandidate[];skipped?:ProbeSkip[];count?:number;limit?:number;remaining?:number;
 results?:ProbeItemResult[];succeeded?:number;failed?:number;updated?:number;notice?:string;
}
export type Reasoning='off'|'low'|'medium'|'high'|'max'|''
export type RoleAssign={interface:string|null;model:string;reasoning:string}
export type SwarmRow={backend:'api'|'claude-sdk'|'codex';interface?:string|null;model:string;reasoning:string;enabled?:boolean}
export type CoordinatorBackend='api'|'basic'|'claude'|'codex'|'claude_code'
export type SwarmCoordinator={backend:CoordinatorBackend;profile?:string|null;interface?:string|null;model:string;reasoning:string}
export type BtflyProfile={name:string;interface:string|null;model:string;supports_images:boolean;default:boolean}
export type Assignments={
 console:{agent:RoleAssign;assistant:RoleAssign;autopilot:RoleAssign};
 swarm:{models:SwarmRow[];coordinator:SwarmCoordinator};
 btfly:{profiles:BtflyProfile[]}
}
export type ModelsInfo={
 schema:string;interfaces:ModelInterface[];
 apps:{swarm:AppConfig;btfly:AppConfig;console:AppConfig};
 files:{swarm_env:EnvFileInfo;btfly_env:EnvFileInfo};
 assignments?:unknown;
}
export type BindingSaveResult={ok?:boolean;assignments?:unknown;apply?:unknown;status?:unknown;errors?:string[];[key:string]:unknown}

type ProductId='swarm'|'btfly'
type AppId=ProductId|'console'
const appNames:Record<AppId,string>={console:'中控台',swarm:'蜂群',btfly:'BTFLy 1.3.1'}
const vendorNames:Record<string,string>={anthropic:'Anthropic',openai:'OpenAI',deepseek:'DeepSeek',minimax:'MiniMax',glm:'智谱 GLM',openrouter:'OpenRouter',google:'Google Gemini',azure:'Azure OpenAI',bedrock:'AWS Bedrock',zen:'OpenCode Zen','self-hosted':'自建服务',custom:'自定义'}
const protocols=['openai-chat','responses','anthropic-messages','google','native','custom','unknown']
const protocolNames:Record<string,string>={'openai-chat':'OpenAI Chat','responses':'OpenAI Responses','anthropic-messages':'Anthropic Messages',google:'Google Gemini',native:'原生协议',custom:'自定义协议',unknown:'未知协议'}
const vendorLabel=(v:string)=>vendorNames[v]??(v||'未选择')
const protocolLabel=(p:string)=>protocolNames[p]??(p||'未知')
// 连接检查 class 中文映射与配色：ok 绿；quota/rate_limit/not_supported 黄；其余（认证/服务端/格式/超时/网络）红。
const checkClassNames:Record<string,string>={ok:'连接正常',auth:'认证失败',quota:'额度不足',rate_limit:'触发限流',not_supported:'不支持 /models 列表',server:'服务端错误',bad_response:'响应格式异常',timeout:'连接超时',network:'网络错误'}
const checkClassName=(c:string|undefined)=>checkClassNames[c??'']??(c||'未知结果')
type CapLevel='ok'|'warn'|'bad'|'muted'
function capReasonInfo(v:unknown):{text:string;level:CapLevel}{
 if(v==='accepted'||v===true)return {text:'接受',level:'ok'}
 if(v==='rejected')return {text:'拒绝（不支持）',level:'bad'}
 if(v==='ignored')return {text:'未返回思考内容（可能忽略）',level:'warn'}
 if(v==='unknown')return {text:'未判定',level:'muted'}
 if(v===false)return {text:'不支持',level:'warn'}
 if(v===undefined||v===null||v==='')return {text:'未测',level:'muted'}
 return {text:String(v),level:'ok'}
}
function capStale(iface:ModelInterface|undefined,m:InterfaceModel|undefined):boolean{
 if(!iface||!m)return false
 const cred=typeof iface.cred_updated_ms==='number'?iface.cred_updated_ms:0
 const checked=typeof m.cap_checked_ms==='number'?m.cap_checked_ms:null
 return cred>0&&checked!==null&&checked<cred
}
const capTime=(ms:number)=>new Date(ms).toLocaleString('zh-CN',{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',hour12:false})
function capTagList(m:InterfaceModel|undefined,stale=false):{key:string;label:string;level:CapLevel}[]{
 const any=!stale&&!!m&&(typeof m.chat_ok==='boolean'||typeof m.tools_ok==='boolean'||m.reasoning_effort!==undefined)
 if(!any)return [{key:'pending',label:'待自动短测',level:'muted'}]
 const out:{key:string;label:string;level:CapLevel}[]=[]
 const usable=m!.chat_ok===true||m!.tools_ok===true||m!.reasoning_effort==='accepted'
 out.push({key:'chat',label:usable?'可用':'不可用',level:usable?'ok':(m!.chat_ok===false?'bad':'warn')})
 if(m!.tools_ok===true)out.push({key:'tools',label:'工具✓'+(typeof m!.cap_checked_ms==='number'?' · '+capTime(m!.cap_checked_ms):''),level:'ok'})
 else if(m!.tools_ok===false)out.push({key:'tools',label:'无工具',level:'warn'})
 if(m!.reasoning_effort!==undefined)out.push({key:'reasoning',label:'思考'+capReasonInfo(m!.reasoning_effort).text,level:capReasonInfo(m!.reasoning_effort).level})
 return out
}
function toolRoleWarning(iface:ModelInterface|undefined,model:string|undefined):string{
 if(!iface||!model)return ''
 const m=(iface.models??[]).find(x=>x.id===model)
 if(!m)return ''
 if(capStale(iface,m))return '此模型凭证或地址已更新，工具能力需重新探测（可点「一键探测未测接口」或到「修改→测试」）。'
 if(m.tools_ok===false)return '此模型未通过工具调用测试，可能无法当解题/协调器。'
 if(m.tools_ok!==true)return '此模型尚未通过工具调用测试，可能无法当解题/协调器（可点「一键探测未测接口」或到「修改→测试」检测）。'
 return ''
}

// ---------------------------------------------------------------------------
// 草稿检查（models-check-draft）结果判定与分项展示
// ---------------------------------------------------------------------------
function isListOk(r:DraftCheckResult|null|undefined):boolean{
 if(!r)return false
 if(r.list_ok===true)return true
 if(r.list_ok===false)return false
 return r.ok===true||r.class==='ok'
}
function isChatOk(r:DraftCheckResult|null|undefined):boolean{return !!r&&r.chat_ok===true}
function draftReason(r:DraftCheckResult|null|undefined):string{
 if(!r)return '未知原因'
 const text=(r.detail||r.note||r.label||checkClassName(r.class)||'未知原因').trim()
 if(r.http_status!=null&&!text.includes('HTTP '+r.http_status))return text+'（HTTP '+r.http_status+'）'
 return text||'未知原因'
}
function responseErrors(res:unknown):string[]{
 const o=obj(res)
 const out:string[]=[]
 const push=(v:unknown)=>{
  if(typeof v==='string'&&v.trim()){out.push(v.trim());return}
  if(Array.isArray(v)){for(const x of v){
   if(typeof x==='string'&&x.trim())out.push(x.trim())
   else if(isObj(x)){const t=str(x.detail)||str(x.message)||str(x.error)||str(x.label);if(t)out.push(t)}
  }}
 }
 if(o.ok===false){
  push(o.errors);push(o.error);push(o.detail);push(o.reason);push(o.message)
  if(!out.length)out.push('后台拒绝了本次操作。')
 }else push(o.errors)
 return out
}
function DraftCheckDetails({list,chat,chatTested}:{list:DraftCheckResult|null;chat:DraftCheckResult|null;chatTested:boolean}){
 const pick=(key:'list_ok'|'chat_ok'|'tools_ok'|'reasoning_effort'):unknown=>{
  if(chat&&chat[key]!==undefined)return chat[key]
  if(list&&list[key]!==undefined)return list[key]
  return undefined
 }
 const listVal=pick('list_ok')
 const listCount=(chat&&chat.list_ok!==undefined&&chat.models_found!=null)?chat.models_found:(list?.models_found??list?.models?.length??null)
 const chatVal=pick('chat_ok')
 const toolsVal=pick('tools_ok')
 const reasonVal=pick('reasoning_effort')
 const chatKnown=chatVal===true||(typeof chatVal==='boolean'&&!!chat&&chatTested)
 const detail=(chat?.detail||list?.detail||chat?.note||list?.note||'').trim()
 return <div className="mc-check-details" aria-label="测试结果分项">
  <div className="mc-check-grid">
   <span className={'mc-check-flag '+(listVal===true?'ok':listVal===false?'bad':'muted')}>模型列表：{listVal===true?('可用'+(listCount!=null?'（'+listCount+' 个模型）':'')):listVal===false?'不可用':'未测'}</span>
   <span className={'mc-check-flag '+(chatVal===true?'ok':chatKnown?'bad':'muted')}>对话：{chatVal===true?'通过':chatKnown?'失败':'未测'}</span>
   <span className={'mc-check-flag '+(toolsVal===true?'ok':toolsVal===false?'bad':'muted')}>工具调用：{toolsVal===true?'通过':toolsVal===false?'未通过':'未测'}</span>
    <span className={'mc-check-flag '+capReasonInfo(reasonVal).level}>思考参数：{capReasonInfo(reasonVal).text}</span>
  </div>
  {detail&&<p className="mc-check-detail-text">说明：{detail}</p>}
 </div>
}

// ---------------------------------------------------------------------------
// 预设厂商与常量
// ---------------------------------------------------------------------------
type Preset={key:string;name:string;vendor:string;protocol:string;base_url:string}
const PRESETS:Preset[]=[
 {key:'deepseek',name:'DeepSeek',vendor:'deepseek',protocol:'openai-chat',base_url:'https://api.deepseek.com/v1'},
 {key:'glm',name:'智谱 GLM',vendor:'glm',protocol:'openai-chat',base_url:'https://open.bigmodel.cn/api/paas/v4'},
 {key:'kimi',name:'Kimi（月之暗面）',vendor:'custom',protocol:'openai-chat',base_url:'https://api.moonshot.cn/v1'},
 {key:'qwen',name:'通义千问（阿里云百炼）',vendor:'custom',protocol:'openai-chat',base_url:'https://dashscope.aliyuncs.com/compatible-mode/v1'},
 {key:'openai',name:'OpenAI',vendor:'openai',protocol:'openai-chat',base_url:'https://api.openai.com/v1'},
 {key:'anthropic',name:'Anthropic',vendor:'anthropic',protocol:'anthropic-messages',base_url:'https://api.anthropic.com/v1'},
 {key:'google',name:'Google Gemini',vendor:'google',protocol:'google',base_url:'https://generativelanguage.googleapis.com/v1beta'},
 {key:'generic',name:'自定义 OpenAI 兼容',vendor:'custom',protocol:'openai-chat',base_url:''},
]
const presetByKey=(key:string)=>PRESETS.find(p=>p.key===key)
const ifacePreset=(i:ModelInterface)=>typeof i.preset==='string'?i.preset:''
function findPresetFor(iface?:ModelInterface):Preset{
 const generic=presetByKey('generic')!
 if(!iface)return generic
 const byKey=presetByKey(ifacePreset(iface))
 if(byKey)return byKey
 const base=(iface.base_url??'').replace(/[/]+$/,'')
 const byBase=PRESETS.find(p=>p.base_url&&p.base_url.replace(/[/]+$/,'')===base&&p.vendor===iface.vendor)
 return byBase??generic
}
const ALIAS_SEED:Record<string,string>={deepseek:'deepseek',glm:'glm',kimi:'kimi',qwen:'qwen',openai:'openai',anthropic:'anthropic',google:'gemini',generic:'custom-api'}
function suggestAlias(preset:Preset,taken:Set<string>){
 const stem=(ALIAS_SEED[preset.key]??preset.key).toLowerCase().replace(/[^a-z0-9_-]/g,'-').replace(/^-+|-+$/g,'').slice(0,24)||'api'
 let name=stem
 for(let n=2;taken.has(name)&&n<1000;n++)name=(stem+'-'+n).slice(0,32)
 return name
}
const sanitizeAlias=(raw:string)=>raw.toLowerCase().replace(/[^a-z0-9_-]/g,'-').slice(0,32)
const validAlias=(s:string)=>/^[a-z0-9][a-z0-9_-]{1,31}$/.test(s)
const VALID_BASE_URL=/^https?:\/\/\S+$/

const CONSOLE_REASONING=[{value:'off',label:'关'},{value:'low',label:'低'},{value:'medium',label:'中'},{value:'high',label:'高'}]
const SWARM_REASONING=[{value:'low',label:'低'},{value:'medium',label:'中'},{value:'high',label:'高'},{value:'max',label:'最高'}]
const REASON_LABELS:Record<string,string>={off:'关',low:'低',medium:'中',high:'高',max:'最高'}
const reasonLabel=(r:string|undefined)=>REASON_LABELS[r??'']??(r||'未设置')
const SWARM_CLI_DEFAULTS:Record<string,string>={'claude-sdk':'claude-opus-4-6',codex:'gpt-5.4'}
const COORD_DEFAULTS:Record<'claude'|'codex'|'claude_code',string>={claude:SWARM_CLI_DEFAULTS['claude-sdk'],codex:SWARM_CLI_DEFAULTS['codex'],claude_code:'deepseek-flash'}
const SWARM_CLI_SUGGESTIONS:Record<string,string[]>={'claude-sdk':['claude-opus-4-6','claude-sonnet-4-6','claude-haiku-4-5'],codex:['gpt-5.4','gpt-5.4-mini','o4-mini']}
const ROLE_DEFS:{key:'agent'|'assistant'|'autopilot';label:string;desc:string}[]=[
 {key:'agent',label:'Agent',desc:'内置 Harness Agent：自动执行任务与调用工具'},
 {key:'assistant',label:'AI 调度建议',desc:'总览页「AI 调度建议」问答'},
 {key:'autopilot',label:'AI 自动值守',desc:'自动值守与定时巡检'},
]
const TAB_DEFS:{id:AppId;label:string}[]=[{id:'console',label:'中控台'},{id:'swarm',label:'蜂群'},{id:'btfly',label:'BTFLy'}]
const PROFILE_NAME_RE=/^[A-Za-z0-9][A-Za-z0-9_-]{0,23}$/
const BTFly_NO_REASONING='不支持（BTFLy 1.3.1 无此参数）'

// ---------------------------------------------------------------------------
// 分配对象归一 / 缺省回退 / 比较键
// ---------------------------------------------------------------------------
const isObj=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v)
const obj=(v:unknown):Record<string,unknown>=>isObj(v)?v:{}
const str=(v:unknown,fallback='')=>typeof v==='string'?v:fallback

function emptyConsole():Assignments['console']{
 return {
  agent:{interface:null,model:'',reasoning:'off'},
  assistant:{interface:null,model:'',reasoning:'off'},
  autopilot:{interface:null,model:'',reasoning:'off'},
 }
}
function emptyAssignments():Assignments{
 return {
  console:emptyConsole(),
  swarm:{models:[],coordinator:{backend:'api',profile:null,interface:null,model:'',reasoning:'high'}},
  btfly:{profiles:[]},
 }
}
function roleOf(raw:unknown):RoleAssign{
 const o=obj(raw)
 const iface=typeof o.interface==='string'&&o.interface?o.interface:null
 let reasoning=str(o.reasoning)||'off'
 if(!CONSOLE_REASONING.some(x=>x.value===reasoning))reasoning='off'
 return {interface:iface,model:str(o.model),reasoning}
}
function swarmRowOf(raw:unknown):SwarmRow{
 const o=obj(raw)
 const backend=o.backend==='claude-sdk'||o.backend==='codex'?o.backend:'api'
 const iface=backend==='api'&&typeof o.interface==='string'&&o.interface?o.interface:null
 let reasoning=str(o.reasoning)||'medium'
 if(!SWARM_REASONING.some(x=>x.value===reasoning))reasoning='medium'
 return {backend,interface:iface,model:str(o.model),reasoning,enabled:o.enabled!==false}
}
function coordinatorOf(raw:unknown):SwarmCoordinator{
 const o=obj(raw)
 const rawBackend=str(o.backend)
 let backend:CoordinatorBackend
 if(rawBackend==='api'||rawBackend==='basic'||rawBackend==='claude'||rawBackend==='codex'||rawBackend==='claude_code')backend=rawBackend
 else if(rawBackend==='claude-sdk')backend='claude'
 else backend=(o.model||o.reasoning)?'claude':'api'
 if(backend==='basic')return {backend,profile:null,interface:null,model:'',reasoning:''}
 const iface=typeof o.interface==='string'&&o.interface?o.interface:null
 let reasoning=str(o.reasoning)||'high'
 if(!SWARM_REASONING.some(x=>x.value===reasoning))reasoning='high'
 if(backend==='api')return {backend,profile:typeof o.profile==='string'&&o.profile?o.profile:null,interface:iface,model:str(o.model),reasoning}
 return {backend,profile:null,interface:null,model:str(o.model)||COORD_DEFAULTS[backend],reasoning}
}
const COORD_BACKEND_LABELS:Record<CoordinatorBackend,string>={api:'API 模型',basic:'基础规则',claude:'Claude CLI',codex:'Codex CLI',claude_code:'Claude Code + 国产模型'}
const coordBackendLabel=(b:CoordinatorBackend)=>COORD_BACKEND_LABELS[b]??b
const coordIsCli=(b:CoordinatorBackend)=>b==='claude'||b==='codex'||b==='claude_code'
function coordPayload(c:SwarmCoordinator):Record<string,unknown>{
 if(c.backend==='basic')return {backend:'basic'}
 if(c.backend==='api')return {backend:'api',interface:c.interface??null,model:c.model,reasoning:c.reasoning}
 return {backend:c.backend,model:c.model,reasoning:c.reasoning}
}
function profileOf(raw:unknown):BtflyProfile{
 const o=obj(raw)
 return {
  name:str(o.name)||'default',
  interface:typeof o.interface==='string'&&o.interface?o.interface:null,
  model:str(o.model),
  supports_images:o.supports_images===true,
  default:o.default===true,
 }
}
function ensureOneDefault(profiles:BtflyProfile[]):BtflyProfile[]{
 if(!profiles.length)return profiles
 let seen=false
 return profiles.map(p=>{
  if(!p.default)return p
  if(seen)return {...p,default:false}
  seen=true
  return p
 }).map((p,i)=>p)
}
function normalizeAssignments(raw:unknown,info:ModelsInfo):Assignments{
 if(!isObj(raw))return deriveLegacyAssignments(info)
 const c=isObj(raw.console)?raw.console:null
 const s=isObj(raw.swarm)?raw.swarm:null
 const b=isObj(raw.btfly)?raw.btfly:null
 const console=emptyConsole()
 if(c){for(const k of ['agent','assistant','autopilot'] as const){if(k in c)console[k]=roleOf(c[k])}}
 const models:SwarmRow[]=Array.isArray(s?.models)?s!.models.filter(isObj).map(swarmRowOf):[]
 const coordinator=coordinatorOf(s?.coordinator)
 let profiles:BtflyProfile[]=Array.isArray(b?.profiles)?b!.profiles.filter(isObj).map(profileOf):[]
 if(profiles.length){
  if(!profiles.some(p=>p.default))profiles=profiles.map((p,i)=>i===0?{...p,default:true}:p)
  profiles=ensureOneDefault(profiles)
 }
 return {console,swarm:{models,coordinator},btfly:{profiles}}
}
// 后端尚未返回 assignments 时，用旧 apps 配置推导一份可读的默认视图（不写回后端）。
function deriveLegacyAssignments(info?:ModelsInfo):Assignments{
 const base=emptyAssignments()
 if(!info||!isObj(info.apps))return base
 const c=info.apps.console
 if(c?.interface){
  base.console.agent={interface:c.interface,model:c.model??'',reasoning:'off'}
 }
 const s=info.apps.swarm
 if(s){
  if(s.interface){
   base.swarm.models=[{backend:'api',interface:s.interface,model:s.model??'',reasoning:'medium',enabled:true}]
  }else if(s.model){
   const parts=String(s.model).split('/')
   if(parts[0]==='claude-sdk'||parts[0]==='codex'){
    const backend=parts[0]
    base.swarm.models=[{backend,interface:null,model:parts[1]||SWARM_CLI_DEFAULTS[backend],reasoning:SWARM_REASONING.some(x=>x.value===parts[2])?parts[2]:'medium',enabled:true}]
   }else{
    base.swarm.models=[{backend:'api',interface:null,model:String(s.model),reasoning:'medium',enabled:true}]
   }
  }
 }
 const b=info.apps.btfly
 if(b?.interface){
  base.btfly.profiles=[{name:'default',interface:b.interface,model:b.model??'',supports_images:false,default:true}]
 }else{
  base.btfly.profiles=[{name:'default',interface:null,model:'',supports_images:false,default:true}]
 }
 return base
}

const roleKey=(r:RoleAssign)=>JSON.stringify([r.interface??null,r.model??'',r.reasoning||'off'])
const swarmRowKey=(r:SwarmRow)=>JSON.stringify([r.backend,r.interface??null,r.model??'',r.reasoning||'',r.enabled!==false])
const coordKey=(c:SwarmCoordinator)=>JSON.stringify([c.backend,c.interface??null,c.profile??null,c.model??'',c.reasoning??''])
const profileKey=(p:BtflyProfile)=>JSON.stringify([p.name,p.interface??null,p.model??'',!!p.supports_images,!!p.default])
function assignmentsKey(a:Assignments):string{
 return JSON.stringify({
  console:[roleKey(a.console.agent),roleKey(a.console.assistant),roleKey(a.console.autopilot)],
  swarm:[a.swarm.models.map(swarmRowKey),coordKey(a.swarm.coordinator)],
  btfly:a.btfly.profiles.map(profileKey),
 })
}

// 可选模型列表：enabled_models 存在（含空数组）时以它为准；缺省时退回 models[].id（旧接口兼容）。
function selectableModelIds(i?:ModelInterface|null):string[]{
 if(!i)return []
 if(Array.isArray(i.enabled_models))return i.enabled_models.filter((x):x is string=>typeof x==='string'&&!!x)
 return (i.models??[]).map(m=>m.id).filter(Boolean)
}
function initialSelection(i?:ModelInterface):string[]{
 if(!i)return []
 if(Array.isArray(i.enabled_models))return [...i.enabled_models]
 return (i.models??[]).map(m=>m.id).filter(Boolean)
}

// ---------------------------------------------------------------------------
// 总览状态计算
// ---------------------------------------------------------------------------
type Tone='ok'|'warn'|'bad'|'muted'
type CardState={tone:Tone;label:string}
type SaveReport={at:number;res:BindingSaveResult}

function referencedInterfaceIds(a:Assignments):string[]{
 const ids=new Set<string>()
 for(const k of ['agent','assistant','autopilot'] as const){const r=a.console[k];if(r.interface)ids.add(r.interface)}
 for(const r of a.swarm.models){if(r.backend==='api'&&r.interface)ids.add(r.interface)}
 if(a.swarm.coordinator.backend==='api'&&a.swarm.coordinator.interface)ids.add(a.swarm.coordinator.interface)
 for(const p of a.btfly.profiles){if(p.interface)ids.add(p.interface)}
 return Array.from(ids)
}
function missingSecrets(a:Assignments,info:ModelsInfo):string[]{
 return referencedInterfaceIds(a).filter(id=>{const i=info.interfaces.find(x=>x.id===id);return !!i&&!i.has_secret})
}
function danglingIds(a:Assignments,info:ModelsInfo):string[]{
 return referencedInterfaceIds(a).filter(id=>!info.interfaces.some(x=>x.id===id))
}
const consoleConfigured=(d:Assignments)=>ROLE_DEFS.some(def=>{const r=d.console[def.key];return !!(r.interface||r.model)})
const swarmActive=(d:Assignments)=>d.swarm.models.some(r=>r.enabled!==false&&!!r.model.trim()&&(r.backend!=='api'||!!r.interface))
const btflyActive=(d:Assignments)=>d.btfly.profiles.some(p=>!!(p.interface&&p.model))
function cardState(app:AppId,draft:Assignments,info:ModelsInfo,report:SaveReport|null):CardState{
 const ifaceOf=(id:string|null|undefined)=>id?info.interfaces.find(i=>i.id===id):undefined
 let active=false,dangling=false
 const missing:boolean[]=[]
 if(app==='console'){
  for(const def of ROLE_DEFS){
   const r=draft.console[def.key]
   if(!(r.interface||r.model))continue
   active=true
   if(r.interface){const i=ifaceOf(r.interface);if(!i)dangling=true;else if(!i.has_secret)missing.push(true)}
  }
 }else if(app==='swarm'){
  for(const r of draft.swarm.models){
   if(r.enabled===false)continue
   if(r.backend==='api'){
    if(!(r.interface||r.model))continue
    active=true
    if(r.interface){const i=ifaceOf(r.interface);if(!i)dangling=true;else if(!i.has_secret)missing.push(true)}
    else dangling=true
   }else if(r.model.trim()){active=true}
  }
  const c=draft.swarm.coordinator
  if(c.backend==='api'&&(c.interface||c.model)){
   active=true
   if(c.interface){const i=ifaceOf(c.interface);if(!i)dangling=true;else if(!i.has_secret)missing.push(true)}
   else dangling=true
  }else if(c.backend!=='api'&&c.backend!=='basic'&&c.model.trim()){active=true}
 }else{
  for(const p of draft.btfly.profiles){
   if(!(p.interface||p.model))continue
   active=true
   if(p.interface){const i=ifaceOf(p.interface);if(!i)dangling=true;else if(!i.has_secret)missing.push(true)}
  }
 }
 if(dangling)return {tone:'bad',label:'接口不存在'}
 if(missing.length)return {tone:'warn',label:'密钥缺失'}
 if(!active)return {tone:'muted',label:'未配置'}
 if(report)return {tone:'ok',label:app==='console'?'已应用':'已保存 · 待重启'}
 return {tone:'ok',label:'已配置'}
}
function StatePill({state}:{state:CardState}){
 return <span className={'mc-pill'+(state.tone==='muted'?'':' '+state.tone)}>{state.label}</span>
}

// ---------------------------------------------------------------------------
// 顶部三张接入总览卡片
// ---------------------------------------------------------------------------
function OverviewCards({draft,info,report,busy,onEdit,onAdd}:{draft:Assignments;info:ModelsInfo;report:SaveReport|null;busy:boolean;onEdit:(t:AppId)=>void;onAdd?:()=>void}){
 const ifaceOf=(id:string|null|undefined)=>id?info.interfaces.find(i=>i.id===id):undefined
 const cState=cardState('console',draft,info,report)
 const sState=cardState('swarm',draft,info,report)
 const bState=cardState('btfly',draft,info,report)
 const allMuted=cState.tone==='muted'&&sState.tone==='muted'&&bState.tone==='muted'
 return <div className={'mc-overview'+(allMuted?' mc-compact':'')} aria-label="接入总览">
  {!info.interfaces.length&&<div className="mc-onboard" role="note">
   <span>还没有接入任何 API。先添加第一个 API（选择服务商、填写 Key、测试成功后勾选模型），再为「中控台 / 蜂群 / BTFLy」分配接口与模型。</span>
   {onAdd&&<button type="button" className="primary" disabled={busy} onClick={onAdd}><Plus/>添加第一个 API</button>}
  </div>}
  <article className="mc-ov-card" data-app="console">
   <header className="mc-ov-head">
    <h3>中控台</h3>
    <StatePill state={cState}/>
    <button type="button" className="mc-ov-edit" disabled={busy} onClick={()=>onEdit('console')}>修改</button>
   </header>
   <p className="mc-ov-sub">Agent · AI 调度建议 · AI 自动值守</p>
   <div className="mc-ov-rows">
    {ROLE_DEFS.map(def=>{
     const row=draft.console[def.key]
     const iface=ifaceOf(row.interface)
     const configured=!!(row.interface||row.model)
     return <div className={'mc-ov-row'+(configured?'':' mc-off')} key={def.key} data-role={def.key}>
      <div className="mc-ov-row-head">
       <span>{def.label}</span>
       <span className="mc-ov-tags">
        {iface&&!iface.has_secret&&<span className="mc-pill warn">密钥缺失</span>}
        {row.interface&&!iface&&<span className="mc-pill bad">接口不存在</span>}
       </span>
      </div>
      {configured?<div className="mc-ov-row-main">
        <b>{iface?iface.alias:'未配置接口'}</b><span className="mc-sep">·</span>
        <span className="mc-ov-model">{row.model||'未选模型'}</span><span className="mc-sep">·</span>
        <span>思考深度 {reasonLabel(row.reasoning)}</span>
       </div>:<span className="mc-unconf">未配置 · 点击「修改」选择接口与模型</span>}
     </div>
    })}
   </div>
  </article>

  <article className="mc-ov-card" data-app="swarm">
   <header className="mc-ov-head">
    <h3>蜂群</h3>
    <StatePill state={sState}/>
    <button type="button" className="mc-ov-edit" disabled={busy} onClick={()=>onEdit('swarm')}>修改</button>
   </header>
   <p className="mc-ov-sub">并行模型组 · 协调器</p>
   <div className="mc-ov-rows">
    {draft.swarm.models.length?draft.swarm.models.map((r,i)=>{
     const iface=ifaceOf(r.interface)
     const active=r.enabled!==false
     const src=r.backend==='api'?(iface?iface.alias:'未配置接口'):(r.backend==='claude-sdk'?'claude-sdk CLI':'codex CLI')
     return <div className={'mc-ov-row'+(active?'':' mc-off')} key={i}>
      <div className="mc-ov-row-head">
       <span>并行模型 {i+1}</span>
       <span className="mc-ov-tags">
        {!active&&<span className="mc-pill">停用</span>}
        {r.backend==='api'&&r.interface&&!iface&&<span className="mc-pill bad">接口不存在</span>}
        {r.backend==='api'&&iface&&!iface.has_secret&&<span className="mc-pill warn">密钥缺失</span>}
       </span>
      </div>
      <div className="mc-ov-row-main">
       <b>{src}</b><span className="mc-sep">·</span>
       <span className="mc-ov-model">{r.model||'未填模型'}</span><span className="mc-sep">·</span>
       <span>思考深度 {reasonLabel(r.reasoning)}</span>
      </div>
     </div>
    }):<div className="mc-ov-row mc-off"><span className="mc-unconf">未配置并行模型</span></div>}
    <div className="mc-ov-row">
     {(()=>{
      const c=draft.swarm.coordinator
      const ci=c.backend==='api'?ifaceOf(c.interface):undefined
      return <>
       <div className="mc-ov-row-head"><span>协调器</span><span className="mc-ov-tags">
        <span className={'mc-pill'+(ci&&!ci.has_secret?' warn':'')}>{coordBackendLabel(c.backend)}</span>
        {(c.backend==='claude'||c.backend==='codex')&&<span className="mc-pill warn">需本机登录</span>}
        {c.backend==='api'&&c.interface&&!ci&&<span className="mc-pill bad">接口不存在</span>}
        {c.backend==='api'&&ci&&!ci.has_secret&&<span className="mc-pill warn">密钥缺失</span>}
       </span></div>
       {c.backend==='basic'?<div className="mc-ov-row-main"><span>规则调度（无 AI 策略）</span></div>:
        c.backend==='api'&&!(c.interface||c.model)?<span className="mc-unconf">未配置 · 点击「修改」选择 API 模型</span>:
        <div className="mc-ov-row-main">
         <b>{c.backend==='api'?(ci?ci.alias:'未配置接口'):coordBackendLabel(c.backend)}</b><span className="mc-sep">·</span>
         <span className="mc-ov-model">{c.model||'未填模型'}</span>
          <><span className="mc-sep">·</span><span>思考深度 {reasonLabel(c.reasoning)}</span></>
        </div>}
      </>
     })()}
    </div>
   </div>
  </article>

  <article className="mc-ov-card" data-app="btfly">
   <header className="mc-ov-head">
    <h3>BTFLy</h3>
    <StatePill state={bState}/>
    <button type="button" className="mc-ov-edit" disabled={busy} onClick={()=>onEdit('btfly')}>修改</button>
   </header>
   <p className="mc-ov-sub">命名档位（思考深度不支持）</p>
   <div className="mc-ov-rows">
    {draft.btfly.profiles.length?draft.btfly.profiles.map((p,i)=>{
     const iface=ifaceOf(p.interface)
     const configured=!!(p.interface||p.model)
     return <div className={'mc-ov-row'+(configured?'':' mc-off')} key={p.name+'-'+i}>
      <div className="mc-ov-row-head">
       <span>{p.name||'未命名'}</span>
       <span className="mc-ov-tags">
        {p.default&&<span className="mc-pill ok">默认</span>}
        {p.interface&&!iface&&<span className="mc-pill bad">接口不存在</span>}
        {iface&&!iface.has_secret&&<span className="mc-pill warn">密钥缺失</span>}
       </span>
      </div>
      {configured?<div className="mc-ov-row-main">
        <b>{iface?iface.alias:'未配置接口'}</b><span className="mc-sep">·</span>
        <span className="mc-ov-model">{p.model||'未选模型'}</span><span className="mc-sep">·</span>
        <span>{p.supports_images?'支持图片':'不支持图片'}</span>
       </div>:<span className="mc-unconf">未配置 · 点击「修改」选择接口与模型</span>}
     </div>
    }):<div className="mc-ov-row mc-off"><span className="mc-unconf">尚未添加档位</span></div>}
   </div>
  </article>
 </div>
}
function GlobalStatus({draft,info,report,dirty}:{draft:Assignments;info:ModelsInfo;report:SaveReport|null;dirty:boolean}){
 const missing=missingSecrets(draft,info)
 const dangling=danglingIds(draft,info)
 const any=consoleConfigured(draft)||swarmActive(draft)||btflyActive(draft)
 let tone:Tone='muted',label='尚未配置'
 let text='尚未为任何应用配置模型。先点上方「添加第一个 API」接入 API，再到「应用分配」选择模型，或在向导第 3 步勾选「保存并应用」。'
 if(dirty){tone='warn';label='有未保存的修改';text='下方「应用分配」有尚未保存的修改，保存并应用后才会写入配置。'}
 else if(dangling.length){tone='bad';label='接口缺失';text='有 '+dangling.length+' 个引用指向不存在的接口，请到「应用分配」重新选择。'}
 else if(missing.length){tone='warn';label='密钥缺失';text='有 '+missing.length+' 个被引用的 API 尚未保存密钥，请到「API 接入」补充。'}
 else if(any){
  if(report){tone='ok';label='已保存并应用';text='中控台立即生效；蜂群 / BTFLy 若正在运行，需要重启后才会使用新配置。'}
  else{tone='ok';label='已保存';text='当前展示的是已保存的模型接入。修改下方分配后点击「保存分配」。'}
 }
 return <div className="mc-global" role="status">
  <span className={'mc-pill'+(tone==='muted'?'':' '+tone)}>{label}</span>
  <span>{text}</span>
  {report&&<span className="mc-since">最近保存：{time(report.at)}</span>}
 </div>
}

// ---------------------------------------------------------------------------
// API 接入列表
// ---------------------------------------------------------------------------
function ApiList({info,busy,onAdd,onEdit,onDelete,onProbe,probing}:{
 info:ModelsInfo;busy:boolean;onAdd:()=>void;onEdit:(i:ModelInterface)=>void;onDelete:(i:ModelInterface)=>void;
 onProbe:()=>void;probing:boolean;
}) {
 const [testingId,setTestingId]=useState('')
 const [testStates,setTestStates]=useState<Record<string,{result?:DraftCheckResult;error?:string}>>({})
 async function testSaved(target:ModelInterface){
  if(testingId||busy)return
  setTestingId(target.id)
  setTestStates(prev=>({...prev,[target.id]:{}}))
  try{
   // 已保存接口也走 draft 检查（不落盘、不改已保存密钥）：只传 interface_id/base_url/vendor/protocol，不带 key。
   const result=await api<DraftCheckResult>('models-check-draft',JSON.stringify({
    interface_id:target.id,base_url:target.base_url,vendor:target.vendor,protocol:target.protocol,api_key:'',
   }))
   setTestStates(prev=>({...prev,[target.id]:{result}}))
  }catch(e){
   setTestStates(prev=>({...prev,[target.id]:{error:e instanceof Error?e.message:String(e)}}))
  }finally{setTestingId('')}
 }
 return <section className="mc-section" aria-labelledby="mc-api-title">
  <div className="mc-sec-head">
   <div>
    <h3 id="mc-api-title">API 接入</h3>
    <small>一条 API Key 接入后可同时启用多个模型；密钥只在本机加密保存，界面不回显、不写日志。</small>
   </div>
   <div className="mc-sec-head-actions">
    <button type="button" disabled={busy||probing} onClick={onProbe}><Activity/>{probing?'探测准备中…':'一键探测未测接口'}</button>
    <button type="button" className="primary" disabled={busy} onClick={onAdd}><Plus/>添加 API</button>
   </div>
  </div>
  {!info.interfaces.length?<p className="mc-empty">尚未接入任何 API。点击「+ 添加 API」，按三步向导填写服务商与 API Key，测试成功后勾选多个模型保存。</p>:
   <div className="mc-api-list">{info.interfaces.map(i=>{
    const models=selectableModelIds(i)
    const tested=testStates[i.id]
    return <article className="mc-api-card" key={i.id} data-interface={i.id}>
     <div className="mc-api-head">
      <strong>{i.alias}</strong>
      {i.enabled?<span className="mc-pill ok">已启用</span>:<span className="mc-pill">已停用</span>}
      {i.group&&i.group!=='默认'&&<span className="mc-pill">{i.group}</span>}
      <span className={'mc-pill '+(i.has_secret?'ok':'bad')}>{i.has_secret?'密钥已保存':'密钥缺失'}</span>
      <div className="mc-api-actions">
       <button type="button" data-test-api={i.id} disabled={busy||testingId===i.id} onClick={()=>void testSaved(i)}><Activity/>{testingId===i.id?'测试中…':'测试连接'}</button>
       <button type="button" disabled={busy} onClick={()=>onEdit(i)}><Pencil/>修改</button>
       <button type="button" disabled={busy} onClick={()=>onDelete(i)}><Trash2/>删除</button>
      </div>
     </div>
     <div className="mc-api-meta">
      <span className="mc-api-url">{i.base_url}</span>
      <span>{vendorLabel(i.vendor)} · {protocolLabel(i.protocol)}</span>
      <span>最近检测：{i.last_check?`${checkClassName(i.last_check.class)} · ${time(i.last_check.checked_ms??null)}`:'暂无检测'}</span>
     </div>
     <div className="mc-api-models">
      <small>已启用模型（{models.length}）</small>
      {models.length?<div className="mc-chips">{models.map(id=>{
        const m=(i.models??[]).find(x=>x.id===id)
        return <span className="mc-chip" key={id}>{id}{m?.supports_images?' · 图片':''}{m?.favorite?' ★':''}</span>
       })}</div>:<span className="mc-hint-inline">未选择模型，点击「修改」勾选</span>}
     </div>
     {models.length>0&&<div className="mc-api-caps" aria-label="模型能力">
      <small>模型能力（打开页面自动短测；连接可用即绿色，也可点「一键探测未测接口」复测）</small>
      {models.map(id=>{
        const m=(i.models??[]).find(x=>x.id===id)
        return <span className="mc-cap-row" key={id} data-model={id}><b>{id}</b>{capTagList(m,capStale(i,m)).map(c=><span key={c.key} className={'mc-cap '+c.level}>{c.label}</span>)}</span>
       })}
     </div>}
     {tested&&tested.error&&<div className="mc-api-test-result bad" role="alert">测试失败：{tested.error}</div>}
     {tested&&tested.result&&<div className="mc-api-test-result" role="status">
      <DraftCheckDetails list={tested.result} chat={null} chatTested={false}/>
     </div>}
    </article>
   })}</div>}
 </section>
}

// ---------------------------------------------------------------------------
// 三步接入向导：服务商 → 只填 Key 测试 → 多选模型
// ---------------------------------------------------------------------------
type ModelCandidate={id:string;name?:string;tags?:string[];favorite?:boolean;supports_images?:boolean;existing?:boolean}
function buildCandidates(found:CheckModel[],existing:InterfaceModel[],extra:string[]):ModelCandidate[]{
 const map=new Map<string,ModelCandidate>()
 for(const m of existing??[])map.set(m.id,{id:m.id,name:m.label&&m.label!==m.id?m.label:undefined,tags:m.tags,favorite:m.favorite,supports_images:m.supports_images,existing:true})
 for(const m of found??[]){
  const cur=map.get(m.id)
  const name=(cur?.name)||(m.name&&m.name!==m.id?m.name:undefined)
  map.set(m.id,{...cur,id:m.id,name,supports_images:cur?.supports_images??m.supports_images})
 }
 for(const id of extra){const k=id.trim();if(k&&!map.has(k))map.set(k,{id:k})}
 return Array.from(map.values())
}

function ApiWizard({info,initialIface,busy,reload,notify,close,onGotoAssign,onApplied}:{
 info:ModelsInfo;initialIface?:ModelInterface;busy:boolean;
 reload:()=>Promise<void>;notify:(text:string)=>void;close:()=>void;onGotoAssign?:()=>void;
 onApplied?:(res:BindingSaveResult)=>void;
}) {
 const editing=!!initialIface
 const startPreset=findPresetFor(initialIface)
 const [step,setStep]=useState<1|2|3>(1)
 const [presetKey,setPresetKey]=useState<string>(editing?startPreset.key:'')
 const [alias,setAlias]=useState<string>(()=>initialIface?.alias??'')
 const [aliasTouched,setAliasTouched]=useState(editing)
 const [baseUrl,setBaseUrl]=useState(()=>initialIface?.base_url??'')
 const [protocol,setProtocol]=useState(()=>initialIface?.protocol??startPreset.protocol)
 const [account,setAccount]=useState(()=>initialIface?.account??'')
 const [group,setGroup]=useState(()=>initialIface?.group??'默认')
 const [notes,setNotes]=useState(()=>initialIface?.notes??'')
 const [enabled,setEnabled]=useState(()=>initialIface?.enabled??true)
 const [apiKey,setApiKey]=useState('')
 const [hasSavedSecret,setHasSavedSecret]=useState(!!initialIface?.has_secret)
 const [testing,setTesting]=useState(false)
 const [chatTesting,setChatTesting]=useState(false)
 const [saving,setSaving]=useState(false)
 const [refreshing,setRefreshing]=useState(false)
 const [listCheck,setListCheck]=useState<DraftCheckResult|null>(null)
 const [chatCheck,setChatCheck]=useState<DraftCheckResult|null>(null)
 const [draftModel,setDraftModel]=useState('')
 const [chatModelOk,setChatModelOk]=useState('')
 const [testError,setTestError]=useState('')
 const [formError,setFormError]=useState('')
 const [saveError,setSaveError]=useState('')
 const [savedId,setSavedId]=useState<string|null>(null)
 const savedIdRef=useRef<string|null>(null)
 const [modelQuery,setModelQuery]=useState('')
 const [candidates,setCandidates]=useState<ModelCandidate[]>(()=>editing?buildCandidates([],initialIface?.models??[],initialSelection(initialIface)):[])
 const [selectedIds,setSelectedIds]=useState<string[]>(()=>initialSelection(initialIface))
 const [manualModel,setManualModel]=useState('')
 const [refreshNote,setRefreshNote]=useState('')
 const [gotoAssign,setGotoAssign]=useState(false)
 // 保存并应用：按端勾选；新建接口且该端尚未配置时默认勾选，已有分配默认不勾选（避免覆盖）。
 const existingAssignments=normalizeAssignments(info.assignments,info)
 const appConfigured=(app:AppId):boolean=>{
  if(app==='console')return consoleConfigured(existingAssignments)
  if(app==='swarm')return existingAssignments.swarm.models.length>0||swarmActive(existingAssignments)||!!info.apps?.swarm?.interface||!!String(info.apps?.swarm?.model??'').trim()
  return existingAssignments.btfly.profiles.some(p=>!!(p.interface||p.model))||!!info.apps?.btfly?.interface
 }
 const anyConfigured=appConfigured('console')||appConfigured('swarm')||appConfigured('btfly')
 const swarmProtocolOk=protocol==='openai-chat'||protocol==='responses'||protocol==='openai-responses'||protocol==='custom'||protocol==='unknown'
 const coordProtocolOk=protocol==='openai-chat'||protocol==='responses'||protocol==='openai-responses'
 const defaultApply=(app:AppId,avail:boolean)=>avail&&(!editing?!appConfigured(app):!anyConfigured)
 const [applyConsole,setApplyConsole]=useState(()=>defaultApply('console',true))
 const [applySwarm,setApplySwarm]=useState(()=>defaultApply('swarm',swarmProtocolOk))
 const [applyBtfly,setApplyBtfly]=useState(()=>defaultApply('btfly',true))
 const preset=presetByKey(presetKey)
 const working=testing||saving||chatTesting
 const currentId=savedId??initialIface?.id??''
 const takenOther=(id:string)=>new Set((info.interfaces??[]).filter(i=>i.id!==id).map(i=>i.alias.toLowerCase()))
 const visibleCandidates=candidates.filter(c=>{
  const q=modelQuery.trim().toLowerCase()
  return !q||c.id.toLowerCase().includes(q)||(c.name??'').toLowerCase().includes(q)
 })
 const listFailed=!!listCheck&&!isListOk(listCheck)
 const chatOk=isChatOk(chatCheck)||isChatOk(listCheck)
 const chatNextOk=isChatOk(chatCheck)&&!!chatModelOk
 const applySwarmEff=applySwarm&&swarmProtocolOk

 function choosePreset(key:string){
  const p=presetByKey(key)
  if(!p)return
  setPresetKey(key)
  if(p.base_url)setBaseUrl(p.base_url)
  else if(!editing)setBaseUrl('')
  setProtocol(p.protocol)
  setFormError('');setTestError('');setSaveError('')
  if(!aliasTouched||!editing)setAlias(suggestAlias(p,takenOther(currentId)))
 }
 function goStep2(){
  if(!preset){setFormError('请选择服务商预设。');return}
  const a=alias.trim()
  const url=baseUrl.trim()
  if(!validAlias(a)){setFormError('接口别名需为 2-32 位小写字母、数字、短横线或下划线，且以字母或数字开头。');return}
  if(!VALID_BASE_URL.test(url)){setFormError('接口地址需以 http:// 或 https:// 开头，且不能包含空白字符。');return}
  if(takenOther(currentId).has(a.toLowerCase())){setFormError('接口别名「'+a+'」已被其它接口使用，请修改别名。');return}
  setFormError('');setTestError('');setSaveError('')
  setStep(2)
 }
 // 草稿测试：只调 models-check-draft（单参数 JSON），绝不临时保存接口/密钥。
 async function draftCheck(model?:string){
  const payload:Record<string,unknown>={
   base_url:baseUrl.trim(),protocol,vendor:preset?.vendor??'custom',api_key:apiKey.trim(),probe:true,
  }
  const iid=savedIdRef.current??initialIface?.id
  if(iid)payload.interface_id=iid
  if(model)payload.model=model
  return api<DraftCheckResult>('models-check-draft',JSON.stringify(payload))
 }
 async function testConnection(){
  if(!preset||testing||saving||chatTesting||busy)return
  setTestError('');setSaveError('');setRefreshNote('');setChatCheck(null);setChatModelOk('')
  const a=alias.trim()
  const url=baseUrl.trim()
  const key=apiKey.trim()
  if(!validAlias(a)){setTestError('接口别名需为 2-32 位小写字母、数字、短横线或下划线，且以字母或数字开头。');return}
  if(!VALID_BASE_URL.test(url)){setTestError('接口地址需以 http:// 或 https:// 开头，且不能包含空白字符。');return}
  if(takenOther(currentId).has(a.toLowerCase())){setTestError('接口别名「'+a+'」已被其它接口使用，请修改别名。');return}
  if(!key&&!hasSavedSecret){setTestError('请填写 API Key。');return}
  setTesting(true)
  try{
   const result=await draftCheck()
   setListCheck(result)
   if(isListOk(result)){
    const found=result.models??[]
    setCandidates(buildCandidates(found,initialIface?.models??[],selectedIds))
    setStep(3);setModelQuery('');setSaveError('')
    setRefreshNote(found.length?'':'连接正常，但服务未返回模型列表，可手动填写模型 ID。')
   }else{
    setTestError('连接失败：'+draftReason(result))
    if(isChatOk(result))setRefreshNote('模型列表不可用，对话可用（认证通过）')
   }
  }catch(e){setTestError(e instanceof Error?e.message:String(e))}
  finally{setTesting(false)}
 }
 async function testChat(){
  if(testing||saving||chatTesting||busy)return
  const model=draftModel.trim()
  if(!model){setTestError('请先填写手动模型 ID，再点「测一次对话」。');return}
  const key=apiKey.trim()
  if(!key&&!hasSavedSecret){setTestError('请填写 API Key。');return}
  setChatTesting(true);setTestError('');setRefreshNote('')
  try{
   const res=await draftCheck(model)
   setChatCheck(res)
   if(isChatOk(res)){
    setChatModelOk(model)
    setCandidates(prev=>{const map=new Map(prev.map(c=>[c.id,c]));if(!map.has(model))map.set(model,{id:model});return Array.from(map.values())})
    setSelectedIds(prev=>prev.includes(model)?prev:[...prev,model])
    setRefreshNote('模型列表不可用，对话可用（认证通过）')
   }else{
    setChatModelOk('')
    setTestError('对话测试失败：'+draftReason(res))
   }
  }catch(e){setTestError('对话测试失败：'+(e instanceof Error?e.message:String(e)))}
  finally{setChatTesting(false)}
 }
 function nextFromChat(){
  const model=chatModelOk||draftModel.trim()
  if(!model){setTestError('请先填写手动模型 ID 并测一次对话。');return}
  setCandidates(prev=>{const map=new Map(prev.map(c=>[c.id,c]));if(!map.has(model))map.set(model,{id:model});return Array.from(map.values())})
  setSelectedIds(prev=>prev.includes(model)?prev:[...prev,model])
  setModelQuery('');setSaveError('');setStep(3)
 }
 function skipTest(){
  if(!editing||!hasSavedSecret)return
  setTestError('');setSaveError('')
  setCandidates(buildCandidates([],initialIface?.models??[],selectedIds))
  setModelQuery('');setStep(3)
 }
 async function refreshModels(){
  if(refreshing||working||busy)return
  setRefreshing(true);setRefreshNote('')
  try{
   const result=await draftCheck()
   setListCheck(result)
   if(isListOk(result)){
    const found=result.models??[]
    setCandidates(prev=>buildCandidates(found,initialIface?.models??[],selectedIds.concat(prev.map(c=>c.id))))
    setRefreshNote(found.length?'已刷新模型列表：获取到 '+found.length+' 个模型。':'连接正常，但服务未返回模型列表，可手动填写模型 ID。')
   }else if(isChatOk(result)){
    setChatCheck(result)
    setRefreshNote('模型列表不可用，对话可用（认证通过）')
   }else{
    setRefreshNote('刷新失败：'+draftReason(result))
   }
  }catch(e){setRefreshNote('刷新失败：'+(e instanceof Error?e.message:String(e)))}
  finally{setRefreshing(false)}
 }
 function toggleModel(id:string){
  setSelectedIds(prev=>prev.includes(id)?prev.filter(x=>x!==id):[...prev,id])
 }
 function selectAllVisible(){
  setSelectedIds(prev=>Array.from(new Set([...prev,...visibleCandidates.map(c=>c.id)])))
 }
 function addManualModels(){
  const raw=manualModel.trim()
  if(!raw)return
  const ids=raw.split(/[\s,，;；]+/).map(s=>s.trim()).filter(Boolean)
  if(ids.some(id=>id.length>200||/[\u0000-\u001f\u007f]/.test(id))){setSaveError('模型 ID 不能包含控制字符，且不超过 200 个字符。');return}
  const next=[...selectedIds]
  let added=0
  for(const id of ids){if(!next.includes(id)){next.push(id);added++}}
  setSelectedIds(next)
  setCandidates(prev=>{
   const map=new Map(prev.map(c=>[c.id,c]))
   for(const id of ids)if(!map.has(id))map.set(id,{id})
   return Array.from(map.values())
  })
  setManualModel('');setSaveError('')
  setRefreshNote(added?'已添加并勾选 '+added+' 个模型 ID。':'这些模型 ID 已在选中列表中。')
 }
 async function saveApi(){
  if(testing||saving||chatTesting||busy)return
  const selected=Array.from(new Set(selectedIds.map(s=>s.trim()).filter(Boolean)))
  if(!selected.length){setSaveError('请至少勾选一个模型。');return}
  const badModel=selected.find(mid=>/\s/.test(mid))
  if(badModel){setSaveError('模型 ID 不能包含空白字符：「'+badModel+'」。');return}
  const mainModel=selected[0]
  setSaving(true);setSaveError('')
  let savedInterfaceId=savedIdRef.current??initialIface?.id??''
  try{
   const existingModels=initialIface?.models??[]
   const map=new Map<string,InterfaceModel>()
   const credChanged=!!initialIface&&(initialIface.base_url.trim()!==baseUrl.trim()||initialIface.protocol!==protocol||initialIface.vendor!==(preset?.vendor??initialIface.vendor))
   const capFor=(mid:string):Partial<InterfaceModel>=>{
    const src=[chatCheck,listCheck].find(r=>!!r&&(r.probe_model===mid||(!r.probe_model&&selected.length===1)))
    if(!src)return {}
    const cap:Partial<InterfaceModel>={}
    if(typeof src.chat_ok==='boolean')cap.chat_ok=src.chat_ok
    if(typeof src.tools_ok==='boolean')cap.tools_ok=src.tools_ok
    if(typeof src.reasoning_effort==='string')cap.reasoning_effort=src.reasoning_effort
    cap.cap_checked_ms=typeof src.probe_checked_ms==='number'?src.probe_checked_ms:Date.now()
    return cap
   }
   const cleanModel=(m:InterfaceModel):InterfaceModel=>{
    const copy:InterfaceModel={...m,tags:[...(m.tags??[])]}
    if(credChanged){delete copy.chat_ok;delete copy.tools_ok;delete copy.reasoning_effort;delete copy.cap_checked_ms}
    return copy
   }
   for(const m of existingModels)map.set(m.id,cleanModel(m))
   for(const mid of selected){
    const cap=capFor(mid)
    if(!map.has(mid)){
     const cand=candidates.find(c=>c.id===mid)
     map.set(mid,{id:mid,label:mid,tags:['chat'],...(cand?.supports_images?{supports_images:true}:{}),...cap})
    }else if(Object.keys(cap).length){
     map.set(mid,{...map.get(mid)!, ...cap})
    }
   }
   const models=Array.from(map.values())
   const payload:Record<string,unknown>={
    id:savedInterfaceId,alias:alias.trim(),vendor:preset?.vendor??'custom',protocol,base_url:baseUrl.trim(),
    account:account.trim(),group:group.trim()||'默认',enabled,notes:notes.trim(),preset:presetKey,
    models,enabled_models:selected,
   }
   const saved=await api<{ok:true;interface:ModelInterface}>('models-save-interface',JSON.stringify(payload))
   savedInterfaceId=saved?.interface?.id||savedInterfaceId
   savedIdRef.current=savedInterfaceId
   if(savedId!==savedInterfaceId)setSavedId(savedInterfaceId)
   const key=apiKey.trim()
   if(key){
    await api('models-set-secret',savedInterfaceId,key)
    setHasSavedSecret(true)
   }
   // 草稿连接测试成功过：保存后由后端对已保存接口做一次正式检查并写入 checks，
   // 使「测试通过 → 保存 → 刷新」仍显示已验证，而不是保存后立刻变成未验证。
   if(listCheck&&isListOk(listCheck)&&savedInterfaceId){
    try{await api('models-check',savedInterfaceId)}catch{/* 正式检查失败不阻止保存，状态如实显示未验证 */}
   }
   const appliedApps:AppId[]=[]
   const skipped:string[]=[]
   const bindingPayload:Record<string,unknown>={apply:true}
   if(applyConsole){
    const role=(reasoning:string)=>({interface:savedInterfaceId,model:mainModel,reasoning})
    bindingPayload.console={agent:role('high'),assistant:role('medium'),autopilot:role('high')}
    appliedApps.push('console')
   }
   if(applySwarmEff){
    const coord=coordProtocolOk?{backend:'api',interface:savedInterfaceId,model:mainModel,reasoning:'high'}:{backend:'basic'}
    bindingPayload.swarm={models:[{backend:'api',interface:savedInterfaceId,model:mainModel,reasoning:'medium',enabled:true}],coordinator:coord}
    appliedApps.push('swarm')
    if(!coordProtocolOk)skipped.push('蜂群协调器改用基础规则（接口协议不支持 API 协调器）')
   }else if(applySwarm&&!swarmProtocolOk){
    skipped.push('蜂群未应用（API 模型仅支持 OpenAI 兼容协议）')
   }
   if(applyBtfly){
    const mainCandidate=candidates.find(c=>c.id===mainModel)
    const existingMain=existingModels.find(m=>m.id===mainModel)
    const supportsImages=!!(mainCandidate?.supports_images??existingMain?.supports_images)
    bindingPayload.btfly={profiles:[{name:'default',interface:savedInterfaceId,model:mainModel,supports_images:supportsImages,default:true}]}
    appliedApps.push('btfly')
   }
   const hasAnyTarget=appliedApps.length>0
   let bindingRes:BindingSaveResult|null=null
   if(hasAnyTarget){
    const res=await api<BindingSaveResult>('models-binding-set',JSON.stringify(bindingPayload))
    if(res&&res.ok===false)throw new Error('接入失败：'+((res.errors??[]).join('；')||'后台拒绝了本次接入。'))
    if(res?.errors?.length)throw new Error('接入失败：'+res.errors.join('；'))
    bindingRes=res
   }
   await reload()
   if(bindingRes)onApplied?.(bindingRes)
   if(appliedApps.length){
    const names=appliedApps.map(a=>appNames[a]).join('、')
    notify('已接入并生效：'+names+' 已使用 API「'+alias.trim()+'」'+(skipped.length?'（'+skipped.join('；')+'）':'')+'。')
   }else{
    notify('已保存 API「'+alias.trim()+'」，启用 '+selected.length+' 个模型。'+(skipped.length?'（'+skipped.join('；')+'）':''))
   }
   close()
   if(gotoAssign&&onGotoAssign)window.setTimeout(onGotoAssign,30)
  }catch(e){
   const msg=e instanceof Error?e.message:String(e)
   setSaveError(msg.startsWith('接入失败')?msg:'保存或接入失败：'+msg)
   try{await reload()}catch{}
  } finally{setSaving(false)}
 }
 function cancelWizard(){
  if(busy||working)return
  close()
 }
 return <Modal title={(editing?'修改':'添加')+' API'} close={()=>{if(!busy&&!working)void cancelWizard()}}>
  <div className="models-wizard mc-wizard">
   <ol className="wizard-steps" aria-label="接入步骤">
    {(['服务商','连接测试','选择模型'] as const).map((label,i)=>{
     const n=i+1
     return <li key={label} className={(n===step?'active ':'')+(n<step?'done':'')}><span>{n}</span>{label}</li>
    })}
   </ol>
   {step===1&&<div className="wizard-step" data-step="1">
    <h3>选择服务商</h3>
    <p className="hint">选择预设服务商后会自动填入接口地址与别名建议，均可修改；其它兼容服务请选择「自定义 OpenAI 兼容」。</p>
    <div className="mc-wizard-form">
     <label>服务商预设
      <select name="preset" value={presetKey} onChange={e=>choosePreset(e.target.value)}>
       <option value="">请选择服务商…</option>
       {PRESETS.map(p=><option key={p.key} value={p.key}>{p.name}</option>)}
      </select>
     </label>
     <label>接口别名（alias）
      <input name="alias" value={alias} onChange={e=>{setAliasTouched(true);setAlias(sanitizeAlias(e.target.value))}} placeholder="如 deepseek" maxLength={32} autoComplete="off" spellCheck={false}/>
     </label>
     <label className="mc-wide">接口地址（Base URL）
      <input name="base_url" value={baseUrl} onChange={e=>setBaseUrl(e.target.value)} placeholder="https://api.example.com/v1" maxLength={700} autoComplete="off" spellCheck={false}/>
     </label>
    </div>
    {preset&&<p className="hint">预设：{preset.name} · 协议 {protocolLabel(preset.protocol)}{preset.base_url?' · 默认地址 '+preset.base_url:''}</p>}
    {!preset&&<p className="hint">先选择服务商，界面会自动填入默认地址与别名建议。</p>}
    {formError&&<p className="wizard-error" role="alert">{formError}</p>}
    <details className="mc-adv-fields">
     <summary>高级选项（协议 / 分组 / 账户 / 备注 / 启用）</summary>
     <div className="mc-wizard-form">
      <label>协议（protocol）
       <select name="protocol" value={protocol} onChange={e=>setProtocol(e.target.value)}>
        {protocols.map(p=><option key={p} value={p}>{protocolLabel(p)}（{p}）</option>)}
       </select>
      </label>
      <label>分组<input name="group" value={group} onChange={e=>setGroup(e.target.value)} placeholder="默认" maxLength={64} autoComplete="off"/></label>
      <label>账户<input name="account" value={account} onChange={e=>setAccount(e.target.value)} placeholder="个人 / 团队（可选）" maxLength={120} autoComplete="off"/></label>
      <label className="mc-wide">备注<textarea name="notes" value={notes} onChange={e=>setNotes(e.target.value)} rows={2} maxLength={1000} placeholder="用途、额度或备注（可选）"/></label>
      <label className="mc-check mc-wide"><input type="checkbox" checked={enabled} onChange={e=>setEnabled(e.target.checked)}/> 启用该接口</label>
     </div>
    </details>
    <footer>
     <button type="button" disabled={busy||working} onClick={()=>void cancelWizard()}>取消</button>
     <button type="button" className="primary" disabled={busy||!preset||working} onClick={goStep2}>下一步</button>
    </footer>
   </div>}

   {step===2&&<div className="wizard-step" data-step="2">
    <h3>连接测试 · {preset?.name??'API'}</h3>
    <p className="hint">填写 API Key 后测试连接：测试只做草稿检查，不会临时保存接口或密钥；只有第 3 步点「保存」才会写入。若 /models 列表不可用，可填写手动模型 ID 再测一次对话。</p>
    <div className="mc-wizard-form">
     <label>接口别名<input value={alias} readOnly aria-readonly="true"/></label>
     <label>接口地址（Base URL）<input value={baseUrl} readOnly aria-readonly="true"/></label>
     <label className="mc-wide">API Key
      <input name="api_key" type="password" value={apiKey} onChange={e=>setApiKey(e.target.value)} placeholder={editing&&hasSavedSecret?'已保存密钥；留空表示不修改':'输入 API Key（不会显示在界面或日志）'} maxLength={4096} autoComplete="new-password" spellCheck={false}/>
     </label>
    </div>
    {editing&&hasSavedSecret&&<p className="hint">该接口已保存密钥。{apiKey.trim()?'本次测试会使用新 Key（仅用于草稿测试，保存后才替换现有密钥）；':'留空则继续使用已保存的密钥。'}</p>}
    <p className="hint">测试不会写入 models.json 或 .env；取消后已保存接口与密钥保持不变。</p>
    {testError&&<p className="wizard-error" role="alert">{testError}</p>}
    {(listCheck||chatCheck)&&<DraftCheckDetails list={listCheck} chat={chatCheck} chatTested={!!chatCheck}/>}
    <div className="mc-manual mc-chat-probe">
     <label>手动模型 ID（/models 不可用时测对话）
      <input name="draft_model" value={draftModel} onChange={e=>{setDraftModel(e.target.value);setChatCheck(null);setChatModelOk('')}} placeholder="例如 deepseek-chat" maxLength={200} autoComplete="off" spellCheck={false}/>
     </label>
     <button type="button" disabled={busy||working||!draftModel.trim()} onClick={()=>void testChat()}>{chatTesting?'对话测试中…':'测一次对话'}</button>
    </div>
    {(isChatOk(chatCheck)||(listFailed&&chatOk))&&<p className="mc-chat-ok" role="status">模型列表不可用，对话可用（认证通过）{chatModelOk?'：'+chatModelOk:''}</p>}
    <footer>
     <button type="button" disabled={busy||working} onClick={()=>{setTestError('');setStep(1)}}>上一步</button>
     <button type="button" disabled={busy||working} onClick={()=>void cancelWizard()}>取消</button>
     {editing&&hasSavedSecret&&<button type="button" disabled={busy||working} onClick={skipTest}>跳过测试，直接选择模型</button>}
     {chatNextOk
      ?<button type="button" className="primary" disabled={busy||working} onClick={nextFromChat}>下一步：选择模型</button>
      :<button type="button" className="primary" disabled={busy||working} onClick={()=>void testConnection()}>{testing?'测试中…':'测试并获取模型'}</button>}
    </footer>
   </div>}

   {step===3&&<div className="wizard-step" data-step="3">
    <h3>选择模型（可多选）</h3>
    <p className="hint">勾选将在此 API 下启用的模型，可同时选择多个；保存后可在下方「应用分配」为不同用途选择具体模型与思考深度，或勾选下方「保存并应用」直接接入。</p>
    {(listCheck||chatCheck)&&<DraftCheckDetails list={listCheck} chat={chatCheck} chatTested={!!chatCheck}/>}
    <div className="mc-models-head">
     <label className="wizard-search mc-models-search">搜索模型
      <input name="model_search" value={modelQuery} onChange={e=>setModelQuery(e.target.value)} placeholder="按模型 ID 或名称筛选" autoComplete="off" spellCheck={false}/>
     </label>
     <div className="actions mc-models-actions">
      <button type="button" disabled={busy||working||!visibleCandidates.length} onClick={selectAllVisible}>全选当前</button>
      <button type="button" disabled={busy||working||!selectedIds.length} onClick={()=>setSelectedIds([])}>清空选择</button>
      <button type="button" disabled={busy||working||refreshing} onClick={()=>void refreshModels()}><RefreshCw/>{refreshing?'刷新中…':'刷新模型列表'}</button>
     </div>
    </div>
    {candidates.length?<div className="mc-model-grid" role="group" aria-label="可用模型">
     {visibleCandidates.map(c=>{
      const on=selectedIds.includes(c.id)
      return <label key={c.id} className={'mc-model-opt'+(on?' selected':'')} data-model={c.id}>
       <input type="checkbox" checked={on} onChange={()=>toggleModel(c.id)}/>
       <span className="mc-model-text">
        <strong>{c.id}</strong>
        {c.name&&c.name!==c.id?<small>{c.name}</small>:null}
        {c.tags&&c.tags.length?<small>{c.tags.join(' · ')}</small>:null}
       </span>
      </label>
     })}
     {!visibleCandidates.length&&<p className="hint">没有匹配的模型，请调整搜索词或手动填写模型 ID。</p>}
    </div>:<p className="hint">尚未获取到模型列表。可点击「刷新模型列表」，或直接在下方手动填写模型 ID。</p>}
    <div className="mc-manual">
     <label>手动填写模型 ID
      <input name="model_manual" value={manualModel} onChange={e=>setManualModel(e.target.value)} placeholder="例如 deepseek-chat；多个可用逗号或空格分隔" maxLength={400} autoComplete="off" spellCheck={false}/>
     </label>
     <button type="button" disabled={busy||working||!manualModel.trim()} onClick={addManualModels}><Plus/>添加并勾选</button>
    </div>
    {refreshNote&&<p className="mc-note" role="status">{refreshNote}</p>}
    <div className="mc-selected">
     <small>已选 {selectedIds.length} 个模型{selectedIds.length?'：':''}</small>
     <div className="mc-chips">{selectedIds.map(id=><span className="mc-chip" key={id}>{id}<button type="button" className="mc-chip-x" aria-label={'移除已选模型 '+id} disabled={busy||working} onClick={()=>toggleModel(id)}>×</button></span>)}</div>
    </div>
    <fieldset className="mc-apply-set">
     <legend>保存并应用到中控台 / 蜂群 / BTFLy</legend>
     <p className="mc-note">勾选后在保存接口并写入密钥后，会把本接口与首个选中模型直接设为对应端的分配并生效；已有分配的端默认不勾选，勾选即表示替换现有分配。</p>
     <div className="mc-apply-opts">
      <label className="mc-check"><input type="checkbox" data-apply-app="console" aria-label="保存并应用到中控台" checked={applyConsole} disabled={busy||working} onChange={e=>setApplyConsole(e.target.checked)}/> 保存并应用到中控台{appConfigured('console')?'（已有分配，将替换）':''}</label>
      <label className="mc-check"><input type="checkbox" data-apply-app="swarm" aria-label="保存并应用到蜂群" checked={applySwarmEff} disabled={busy||working||!swarmProtocolOk} onChange={e=>setApplySwarm(e.target.checked)}/> 保存并应用到蜂群{!swarmProtocolOk?'（当前协议不支持蜂群 API 模型）':appConfigured('swarm')?'（已有分配，将替换）':''}</label>
      <label className="mc-check"><input type="checkbox" data-apply-app="btfly" aria-label="保存并应用到 BTFLy" checked={applyBtfly} disabled={busy||working} onChange={e=>setApplyBtfly(e.target.checked)}/> 保存并应用到 BTFLy{appConfigured('btfly')?'（已有分配，将替换）':''}</label>
     </div>
     {applySwarmEff&&!coordProtocolOk&&<p className="mc-note">当前协议 {protocolLabel(protocol)} 不支持蜂群 API 协调器，应用时协调器将改用「基础规则」。</p>}
     {anyConfigured&&<p className="mc-note">提示：对应端已有分配，默认不勾选；只有勾选并点击保存才会替换现有分配。</p>}
    </fieldset>
    <label className="mc-check"><input type="checkbox" checked={gotoAssign} onChange={e=>setGotoAssign(e.target.checked)}/> 保存后去分配（保存后跳到「应用分配」）</label>
    {saveError&&<p className="wizard-error" role="alert">{saveError}</p>}
    <footer>
     <button type="button" disabled={busy||working} onClick={()=>{setSaveError('');setStep(2)}}>上一步</button>
     <button type="button" disabled={busy||working} onClick={()=>void cancelWizard()}>取消</button>
     <button type="button" className="primary" disabled={busy||working||!selectedIds.length} onClick={()=>void saveApi()}>{saving?'保存中…':'保存'}</button>
    </footer>
   </div>}
  </div>
 </Modal>
}

// ---------------------------------------------------------------------------
// 应用分配：中控台 / 蜂群 / BTFLy
// ---------------------------------------------------------------------------
type DraftUpdate=(fn:(d:Assignments)=>Assignments)=>void

function ConsolePanel({draft,info,busy,onChange}:{draft:Assignments;info:ModelsInfo;busy:boolean;onChange:DraftUpdate}){
 const setRole=(role:keyof Assignments['console'],patch:Partial<RoleAssign>)=>{
  onChange(d=>({...d,console:{...d.console,[role]:{...d.console[role],...patch}}}))
 }
 return <div className="mc-panel">
  <p className="mc-note">中控台的三个 AI 用途各自选择接口、模型与思考深度；保存后立即生效，无需重启。</p>
  {ROLE_DEFS.map(def=>{
   const row=draft.console[def.key]
   const iface=info.interfaces.find(i=>i.id===row.interface)
   const models=selectableModelIds(iface)
   const opts=row.model&&!models.includes(row.model)?[row.model,...models]:models
   const missingSecret=!!iface&&!iface.has_secret
   const roleWarn=toolRoleWarning(iface,row.model)
   return <div className="mc-role" key={def.key} data-role={def.key}>
    <div className="mc-role-head"><b>{def.label}</b><small>{def.desc}</small></div>
    <div className="mc-role-grid">
     <label>{def.label} · 接口
      <select aria-label={def.label+' 接口'} disabled={busy} value={row.interface??''} onChange={e=>{
       const id=e.target.value||null
       const next=info.interfaces.find(i=>i.id===id)
       const list=selectableModelIds(next)
       const keep=row.model&&list.includes(row.model)
       const fav=next?(list.find(mid=>(next.models??[]).some(m=>m.id===mid&&m.favorite))??list[0]??''):''
       setRole(def.key,{interface:id,model:keep?row.model:fav})
      }}>
       <option value="">未配置</option>
       {info.interfaces.map(i=><option key={i.id} value={i.id}>{i.alias}{i.enabled?'':'（已停用）'}</option>)}
       {row.interface&&!iface&&<option value={row.interface}>（接口不存在）</option>}
      </select>
     </label>
     <label>{def.label} · 模型
      <select aria-label={def.label+' 模型'} disabled={busy||!row.interface} value={row.model} onChange={e=>setRole(def.key,{model:e.target.value})}>
       <option value="">{!row.interface?'先选择接口':(models.length?'请选择模型':'该接口未启用模型')}</option>
       {opts.map(id=><option key={id} value={id}>{id}{models.includes(id)?'':'（当前）'}</option>)}
      </select>
     </label>
     <label>{def.label} · 思考深度
      <select aria-label={def.label+' 思考深度'} disabled={busy} value={CONSOLE_REASONING.some(x=>x.value===row.reasoning)?row.reasoning:'off'} onChange={e=>setRole(def.key,{reasoning:e.target.value})}>
       {CONSOLE_REASONING.map(o=><option key={o.value} value={o.value}>{o.label}</option>)}
      </select>
     </label>
    </div>
    {missingSecret&&<p className="mc-warn-inline" role="note">接口「{iface.alias}」尚未保存密钥，请先在「API 接入」中填写 API Key，否则调用会失败。</p>}
    {roleWarn&&<p className="mc-warn-inline mc-role-warn" role="note">{roleWarn}</p>}
    {iface&&models.length===0&&<p className="mc-warn-inline" role="note">接口「{iface.alias}」尚未启用模型，请先到「API 接入」修改并勾选模型。</p>}
    {row.interface&&!iface&&<p className="mc-warn-inline" role="note">所选接口已不存在，请重新选择接口。</p>}
   </div>
  })}
 </div>
}

function SwarmPanel({draft,info,busy,onChange}:{draft:Assignments;info:ModelsInfo;busy:boolean;onChange:DraftUpdate}){
 const rows=draft.swarm.models
 const coord=draft.swarm.coordinator
 const setRows=(fn:(r:SwarmRow[])=>SwarmRow[])=>onChange(d=>({...d,swarm:{...d.swarm,models:fn(d.swarm.models)}}))
 const setCoord=(patch:Partial<SwarmCoordinator>)=>onChange(d=>({...d,swarm:{...d.swarm,coordinator:{...d.swarm.coordinator,...patch}}}))
 const apiCoordIfaces=info.interfaces.filter(x=>selectableModelIds(x).length>0)
 const coordIface=coord.backend==='api'?info.interfaces.find(x=>x.id===coord.interface):undefined
 const coordModels=selectableModelIds(coordIface)
 const coordModelOpts=coord.model&&!coordModels.includes(coord.model)?[coord.model,...coordModels]:coordModels
 const coordWarn=coord.backend==='api'?toolRoleWarning(coordIface,coord.model):''
 function apiCoordPatch():Partial<SwarmCoordinator>{
  const first=apiCoordIfaces[0]
  const list=selectableModelIds(first)
  const fav=first?(list.find(mid=>(first.models??[]).some(m=>m.id===mid&&m.favorite))??list[0]??''):''
  return {backend:'api',profile:null,interface:first?.id??null,model:fav,reasoning:SWARM_REASONING.some(o=>o.value===coord.reasoning)?coord.reasoning:'high'}
 }
 function switchCoordBackend(next:CoordinatorBackend){
  if(next==='api'){
   // 已选接口仍有效时保留它的模型，否则落到第一个可用 API
   const keep=coord.backend==='api'&&coord.interface&&coordModels.length>0
   if(keep)setCoord({backend:'api',profile:null})
   else setCoord(apiCoordPatch())
   return
  }
  if(next==='basic'){setCoord({backend:'basic',profile:null,interface:null,model:'',reasoning:''});return}
  if(next!=='claude'&&next!=='codex'&&next!=='claude_code')return
  const prevDefault=coord.backend==='claude'||coord.backend==='codex'||coord.backend==='claude_code'?COORD_DEFAULTS[coord.backend]:''
  const model=coord.backend==='api'||!coord.model||coord.model===prevDefault?COORD_DEFAULTS[next]:coord.model
  setCoord({backend:next,profile:null,interface:null,model,reasoning:SWARM_REASONING.some(o=>o.value===coord.reasoning)&&coord.reasoning?coord.reasoning:'high'})
 }
 const rowSource=(r:SwarmRow)=>r.backend==='api'?'api:'+(r.interface??''):r.backend
 function changeSource(i:number,v:string){
  setRows(list=>list.map((r,j)=>{
   if(j!==i)return r
   if(v==='claude-sdk'||v==='codex'){
    const switching=r.backend!=='api'&&r.backend===v
    return {...r,backend:v,interface:null,model:(switching&&r.model)?r.model:SWARM_CLI_DEFAULTS[v],reasoning:SWARM_REASONING.some(o=>o.value===r.reasoning)?r.reasoning:'medium'}
   }
   const id=v.startsWith('api:')?v.slice(4):''
   const iface=info.interfaces.find(x=>x.id===id)
   const list=selectableModelIds(iface)
   const keep=r.backend==='api'&&r.model&&list.includes(r.model)
   return {...r,backend:'api',interface:id||null,model:keep?r.model:(list[0]??''),reasoning:SWARM_REASONING.some(o=>o.value===r.reasoning)?r.reasoning:'medium'}
  }))
 }
 function addRow(){
  const first=info.interfaces.find(x=>selectableModelIds(x).length>0)??info.interfaces[0]
  const firstModels=selectableModelIds(first)
  const fresh:SwarmRow=first
   ?{backend:'api',interface:first.id,model:firstModels[0]??'',reasoning:'medium',enabled:true}
   :{backend:'claude-sdk',interface:null,model:SWARM_CLI_DEFAULTS['claude-sdk'],reasoning:'medium',enabled:true}
  setRows(list=>[...list,fresh])
 }
 function moveRow(i:number,dir:-1|1){
  setRows(list=>{
   const j=i+dir
   if(j<0||j>=list.length)return list
   const next=[...list]
   ;[next[i],next[j]]=[next[j],next[i]]
   return next
  })
 }
 function removeRow(i:number){setRows(list=>list.length<=1?list:list.filter((_,j)=>j!==i))}
 return <div className="mc-panel">
  <p className="mc-note">蜂群可并行使用多个模型：每行可选择已接入的 API，或 claude-sdk / codex CLI，并分别设置模型与思考深度（低 / 中 / 高 / 最高）。可上下移动调整顺序，取消「启用」可临时停用。</p>
  <div className="mc-swarm-rows">
   {rows.map((r,i)=>{
    const src=rowSource(r)
    const iface=r.backend==='api'?info.interfaces.find(x=>x.id===r.interface):undefined
    const models=selectableModelIds(iface)
    const opts=r.model&&!models.includes(r.model)?[r.model,...models]:models
    const cliList=SWARM_CLI_SUGGESTIONS[r.backend==='codex'?'codex':'claude-sdk']
    const missingIface=r.backend==='api'&&!!r.interface&&!iface
    const missingSecret=r.backend==='api'&&!!iface&&!iface.has_secret
    const rowWarn=r.backend==='api'?toolRoleWarning(iface,r.model):''
    return <div className={'mc-swarm-row'+(r.enabled===false?' mc-off':'')} key={i} data-row={i}>
     <label>来源
      <select aria-label={'蜂群并行模型 '+(i+1)+' 来源'} disabled={busy} value={src} onChange={e=>changeSource(i,e.target.value)}>
       {r.backend==='api'&&!r.interface&&<option value="api:">API · 请选择接口</option>}
       {r.backend==='api'&&r.interface&&!iface&&<option value={'api:'+r.interface}>API · （接口不存在）</option>}
       {info.interfaces.map(x=><option key={x.id} value={'api:'+x.id}>{'API · '+x.alias}{x.enabled?'':'（已停用）'}</option>)}
       <option value="claude-sdk">claude-sdk（CLI）</option>
       <option value="codex">codex（CLI）</option>
      </select>
     </label>
     {r.backend==='api'?<label>模型
      <select aria-label={'蜂群并行模型 '+(i+1)+' 模型'} disabled={busy||!r.interface} value={r.model} onChange={e=>setRows(list=>list.map((x,j)=>j===i?{...x,model:e.target.value}:x))}>
       <option value="">{r.interface?'请选择模型':'先选择接口'}</option>
       {opts.map(id=><option key={id} value={id}>{id}{models.includes(id)?'':'（当前）'}</option>)}
      </select>
     </label>:<label>模型（{r.backend==='codex'?'codex':'claude-sdk'} CLI）
      <input type="text" aria-label={'蜂群并行模型 '+(i+1)+' 模型'} list={'mc-swarm-models-'+i} disabled={busy} value={r.model} onChange={e=>setRows(list=>list.map((x,j)=>j===i?{...x,model:e.target.value}:x))} placeholder={'默认 '+SWARM_CLI_DEFAULTS[r.backend]} maxLength={200} autoComplete="off" spellCheck={false}/>
      <datalist id={'mc-swarm-models-'+i}>{cliList.map(m=><option key={m} value={m}/>)}</datalist>
     </label>}
     <label>思考深度
      <select aria-label={'蜂群并行模型 '+(i+1)+' 思考深度'} disabled={busy} value={SWARM_REASONING.some(o=>o.value===r.reasoning)?r.reasoning:'medium'} onChange={e=>setRows(list=>list.map((x,j)=>j===i?{...x,reasoning:e.target.value}:x))}>
       {SWARM_REASONING.map(o=><option key={o.value} value={o.value}>{o.label}</option>)}
      </select>
     </label>
     <label className="mc-check mc-enable">启用
      <input type="checkbox" aria-label={'蜂群并行模型 '+(i+1)+' 启用'} disabled={busy} checked={r.enabled!==false} onChange={e=>setRows(list=>list.map((x,j)=>j===i?{...x,enabled:e.target.checked}:x))}/>
     </label>
     <div className="mc-row-actions">
      <button type="button" className="mc-icon-btn" aria-label={'上移并行模型 '+(i+1)} title="上移" disabled={busy||i===0} onClick={()=>moveRow(i,-1)}><ChevronUp/></button>
      <button type="button" className="mc-icon-btn" aria-label={'下移并行模型 '+(i+1)} title="下移" disabled={busy||i===rows.length-1} onClick={()=>moveRow(i,1)}><ChevronDown/></button>
      <button type="button" className="mc-icon-btn" aria-label={'删除并行模型 '+(i+1)} title={rows.length<=1?'至少保留 1 个并行模型':'删除'} disabled={busy||rows.length<=1} onClick={()=>removeRow(i)}><Trash2/></button>
     </div>
     {(missingIface||missingSecret)&&<p className="mc-warn-inline mc-row-span" role="note">{missingIface?'所选接口已不存在，请重新选择。':'接口「'+(iface?.alias??'')+'」尚未保存密钥，请先在「API 接入」中填写。'}</p>}
     {rowWarn&&<p className="mc-warn-inline mc-row-span mc-role-warn" role="note">{rowWarn}</p>}
    </div>
   })}
   {!rows.length&&<p className="mc-empty">尚未配置并行模型。点击「+ 添加模型」添加一行（每行可使用一个 API 或 claude-sdk / codex CLI）。</p>}
  </div>
  <div className="actions mc-add-actions">
   <button type="button" disabled={busy} onClick={addRow}><Plus/>添加模型</button>
   {rows.length<=1&&<span className="mc-hint-inline">至少保留 1 个并行模型；需要临时停用某一模型时可取消勾选「启用」。</span>}
  </div>
  <div className="mc-coord">
   <div className="mc-role-head"><b>协调器</b><small>聚合并行模型结果；推荐直接使用已接入的 API 模型，不依赖 Claude / Codex 官方账号。</small></div>
   <div className="mc-coord-grid">
    <label>调度方式
     <select aria-label="蜂群协调器后端" disabled={busy} value={coord.backend} onChange={e=>switchCoordBackend(e.target.value as CoordinatorBackend)}>
      <option value="api">API 模型（推荐）</option>
      <option value="basic">基础规则（无 AI 策略）</option>
      <option value="claude">Claude CLI（需登录官方账号）</option>
      <option value="codex">Codex CLI（需登录官方账号）</option>
      <option value="claude_code">Claude Code + 国产模型（独立注入，无需官方登录）</option>
     </select>
    </label>
    {coord.backend==='api'?<>
     <label>API 接口
      <select aria-label="蜂群协调器接口" disabled={busy} value={coord.interface??''} onChange={e=>{
       const id=e.target.value||null
       const next=info.interfaces.find(x=>x.id===id)
       const list=selectableModelIds(next)
       const fav=next?(list.find(mid=>(next.models??[]).some(m=>m.id===mid&&m.favorite))??list[0]??''):''
       setCoord({interface:id,profile:null,model:fav})
      }}>
       <option value="">请选择接口</option>
       {info.interfaces.map(x=><option key={x.id} value={x.id}>{x.alias}{x.enabled?'':'（已停用）'}{selectableModelIds(x).length?'':' · 未启用模型'}</option>)}
       {coord.interface&&!coordIface&&<option value={coord.interface}>（接口不存在）</option>}
      </select>
     </label>
     <label>协调器模型
      <select aria-label="蜂群协调器模型" disabled={busy||!coord.interface} value={coord.model} onChange={e=>setCoord({model:e.target.value})}>
       <option value="">{!coord.interface?'先选择接口':(coordModels.length?'请选择模型':'该接口未启用模型')}</option>
       {coordModelOpts.map(id=><option key={id} value={id}>{id}{coordModels.includes(id)?'':'（当前）'}</option>)}
      </select>
     </label>
     <label>协调器思考深度
      <select aria-label="蜂群协调器思考深度" disabled={busy} value={SWARM_REASONING.some(o=>o.value===coord.reasoning)?coord.reasoning:'high'} onChange={e=>setCoord({reasoning:e.target.value})}>
       {SWARM_REASONING.map(o=><option key={o.value} value={o.value}>{o.label}</option>)}
      </select>
     </label>
    </>:coord.backend==='basic'?<div className="mc-hint-inline" role="note">基础规则协调器不使用模型：保留自动派单、已解收尾、状态日志与操作员消息；<b>不读 trace、不发 AI 提示、不广播</b>。适合没有支持工具调用的模型时兜底。</div>:<>
     <label>协调器模型
      <input type="text" aria-label="蜂群协调器模型" list="mc-coordinator-models" disabled={busy} value={coord.model} onChange={e=>setCoord({model:e.target.value})} placeholder={'默认 '+COORD_DEFAULTS[coord.backend]} maxLength={200} autoComplete="off" spellCheck={false}/>
      <datalist id="mc-coordinator-models">{coord.backend==='claude_code'?['deepseek-flash','deepseek-chat','deepseek-reasoner'].map(m=><option key={m} value={m}/>):SWARM_CLI_SUGGESTIONS[coord.backend==='codex'?'codex':'claude-sdk'].map(m=><option key={m} value={m}/>)}</datalist>
     </label>
     <label>协调器思考深度
      <select aria-label="蜂群协调器思考深度" disabled={busy} value={SWARM_REASONING.some(o=>o.value===coord.reasoning)?coord.reasoning:'high'} onChange={e=>setCoord({reasoning:e.target.value})}>
       {SWARM_REASONING.map(o=><option key={o.value} value={o.value}>{o.label}</option>)}
      </select>
     </label>
    </>}
   </div>
   {coord.backend==='api'&&coord.interface&&!coordIface&&<p className="mc-warn-inline" role="note">协调器所选接口已不存在，请重新选择 API 模型，或改用基础规则协调器。</p>}
   {coord.backend==='api'&&coordIface&&!coordIface.has_secret&&<p className="mc-warn-inline" role="note">接口「{coordIface.alias}」尚未保存密钥，协调器启动前请先在「API 接入」填写 API Key。</p>}
   {coordWarn&&<p className="mc-warn-inline mc-role-warn" role="note">{coordWarn}</p>}
   {coord.backend==='api'&&!apiCoordIfaces.length&&<p className="mc-warn-inline" role="note">还未接入可用 API 模型；请先到「API 接入」添加 API，或改用基础规则协调器。</p>}
   {coordIsCli(coord.backend)&&<p className="mc-warn-inline" role="note">
    当前协调器需要本机 Claude Code 框架；claude_code 模式会为子进程单独注入已存国产模型端点与 Key，不改 CC Switch 全局配置，失败不回退官方 Claude 账号。Claude / Codex CLI 官方模式仍需本机登录对应账号。
    {apiCoordIfaces.length>0&&<button type="button" className="mc-inline-link" disabled={busy} onClick={()=>setCoord(apiCoordPatch())}>一键改用 API 模型</button>}
   </p>}
   <p className="mc-note">API 模型协调器通过 Pydantic AI 调用你已接入的接口；基础规则不调用模型；Claude / Codex CLI 仅兼容保留，不再默认。</p>
  </div>
 </div>
}

function BtflyPanel({draft,info,busy,onChange}:{draft:Assignments;info:ModelsInfo;busy:boolean;onChange:DraftUpdate}){
 const profiles=draft.btfly.profiles
 const setProfiles=(fn:(p:BtflyProfile[])=>BtflyProfile[])=>onChange(d=>({...d,btfly:{profiles:fn(d.btfly.profiles)}}))
 function addProfile(){
  setProfiles(list=>{
   const names=new Set(list.map(p=>p.name.trim().toLowerCase()))
   let name='profile'
   let n=1
   while(names.has(name.toLowerCase())){n++;name='profile-'+n}
   const isDefault=!list.some(p=>p.default)
   return [...list,{name,interface:null,model:'',supports_images:false,default:isDefault}]
  })
 }
 function removeProfile(i:number){
  setProfiles(list=>{
   if(list.length<=1)return list
   const next=list.filter((_,j)=>j!==i)
   if(!next.some(p=>p.default))next[0]={...next[0],default:true}
   return next
  })
 }
 function setDefault(i:number){setProfiles(list=>list.map((p,j)=>({...p,default:j===i})))}
 const counts=new Map<string,number>()
 for(const p of profiles){const k=p.name.trim().toLowerCase();counts.set(k,(counts.get(k)??0)+1)}
 return <div className="mc-panel">
  <p className="mc-btfly-warn" role="note">BTFLy 1.3.1 无思考深度参数，此项不支持（档位行中的思考深度为禁用占位，不会写入配置）。</p>
  <p className="mc-note">可为 BTFLy 配置多个命名档位（如 default、vision），每个档位选择自己的接口、模型与是否支持图片，并指定一个默认档位。</p>
  <div className="mc-btfly-rows">
   {profiles.map((p,i)=>{
    const iface=p.interface?info.interfaces.find(x=>x.id===p.interface):undefined
    const models=selectableModelIds(iface)
    const opts=p.model&&!models.includes(p.model)?[p.model,...models]:models
    const name=p.name.trim()
    const nameProblem=!PROFILE_NAME_RE.test(name)
     ?'名称需为 1-24 位字母、数字、下划线或短横线，且以字母或数字开头。'
     :((counts.get(name.toLowerCase())??0)>1?'档位名称重复，请修改为唯一名称。':'')
    const missingSecret=!!iface&&!iface.has_secret
    const missingIface=!!p.interface&&!iface
    return <div className="mc-btfly-row" key={i} data-profile={i}>
     <div className="mc-btfly-grid">
      <label>档位名称
       <input type="text" aria-label={'BTFLy 档位 '+(i+1)+' 名称'} disabled={busy} value={p.name} maxLength={24} autoComplete="off" spellCheck={false} placeholder="default 或 vision"
        onChange={e=>setProfiles(list=>list.map((x,j)=>j===i?{...x,name:e.target.value}:x))}/>
      </label>
      <label>接口
       <select aria-label={'BTFLy 档位 '+(p.name||i+1)+' 接口'} disabled={busy} value={p.interface??''} onChange={e=>{
        const id=e.target.value||null
        const next=info.interfaces.find(x=>x.id===id)
        const list=selectableModelIds(next)
        const keep=p.model&&list.includes(p.model)
        const fav=next?(list.find(mid=>(next.models??[]).some(m=>m.id===mid&&m.favorite))??list[0]??''):''
        setProfiles(l=>l.map((x,j)=>j===i?{...x,interface:id,model:keep?p.model:fav}:x))
       }}>
        <option value="">未配置</option>
        {info.interfaces.map(x=><option key={x.id} value={x.id}>{x.alias}{x.enabled?'':'（已停用）'}</option>)}
        {p.interface&&!iface&&<option value={p.interface}>（接口不存在）</option>}
       </select>
      </label>
      <label>模型
       <select aria-label={'BTFLy 档位 '+(p.name||i+1)+' 模型'} disabled={busy||!p.interface} value={p.model} onChange={e=>setProfiles(list=>list.map((x,j)=>j===i?{...x,model:e.target.value}:x))}>
        <option value="">{!p.interface?'先选择接口':(models.length?'请选择模型':'该接口未启用模型')}</option>
        {opts.map(id=><option key={id} value={id}>{id}{models.includes(id)?'':'（当前）'}</option>)}
       </select>
      </label>
      <label>思考深度
       <select disabled aria-label={'BTFLy 档位 '+(p.name||i+1)+' 思考深度（不支持）'} title="BTFLy 1.3.1 无思考深度参数">
        <option>{BTFly_NO_REASONING}</option>
       </select>
      </label>
     </div>
     {nameProblem&&<p className="mc-warn-inline" role="alert">{nameProblem}</p>}
     {missingSecret&&<p className="mc-warn-inline" role="note">接口「{iface?.alias}」尚未保存密钥，请先在「API 接入」中填写 API Key。</p>}
     {missingIface&&<p className="mc-warn-inline" role="note">所选接口已不存在，请重新选择接口。</p>}
     {iface&&models.length===0&&<p className="mc-warn-inline" role="note">接口「{iface.alias}」尚未启用模型，请先到「API 接入」修改并勾选模型。</p>}
     <div className="mc-btfly-meta">
      <label className="mc-check"><input type="checkbox" disabled={busy} checked={!!p.supports_images} onChange={e=>setProfiles(list=>list.map((x,j)=>j===i?{...x,supports_images:e.target.checked}:x))}/> 支持图片</label>
      <label className="mc-check"><input type="radio" name="mc-btfly-default" disabled={busy} checked={!!p.default} onChange={()=>setDefault(i)}/> 默认档位</label>
      {p.default&&<span className="mc-pill ok">默认</span>}
      <button type="button" className="mc-del-btn" aria-label={'删除 BTFLy 档位 '+(p.name||i+1)} disabled={busy||profiles.length<=1} onClick={()=>removeProfile(i)}><Trash2/>删除档位</button>
     </div>
    </div>
   })}
   {!profiles.length&&<p className="mc-empty">尚未配置 BTFLy 档位。点击「+ 添加档位」创建第一个档位（如 default）。</p>}
  </div>
  <div className="actions mc-add-actions">
   <button type="button" disabled={busy} onClick={addProfile}><Plus/>添加档位</button>
   {profiles.length<=1&&<span className="mc-hint-inline">至少保留 1 个 BTFLy 档位。</span>}
  </div>
 </div>
}

function validateDraft(d:Assignments,info:ModelsInfo):string[]{
 const out:string[]=[]
 const hasIface=(id:string|null|undefined)=>!!id&&info.interfaces.some(i=>i.id===id)
 for(const def of ROLE_DEFS){
  const r=d.console[def.key]
  if(r.interface&&!hasIface(r.interface))out.push('中控台 · '+def.label+'：所选接口已不存在。')
  if(r.interface&&!r.model)out.push('中控台 · '+def.label+'：请选择模型。')
 }
 d.swarm.models.forEach((r,i)=>{
  const n='蜂群并行模型 '+(i+1)
  if(r.backend==='api'){
   if(!r.interface)out.push(n+'：请选择来源 API 接口。')
   else if(!hasIface(r.interface))out.push(n+'：所选接口已不存在。')
   else if(!r.model)out.push(n+'：请选择模型。')
  }else if(!r.model.trim())out.push(n+'：请填写 '+r.backend+' 模型。')
 })
 {
  const c=d.swarm.coordinator
  const swarmConfigured=d.swarm.models.some(r=>r.enabled!==false&&!!r.model.trim()&&(r.backend!=='api'||!!r.interface))
  if(c.backend==='api'){
   if(c.interface||c.model||swarmConfigured){
    if(!c.interface)out.push('蜂群协调器：请选择 API 接口。')
    else if(!hasIface(c.interface))out.push('蜂群协调器：所选接口已不存在。')
    else if(!c.model)out.push('蜂群协调器：请选择模型。')
   }
  }else if(c.backend!=='basic'&&!c.model.trim())out.push('蜂群协调器：请填写模型。')
 }
 const names=new Set<string>()
 d.btfly.profiles.forEach((p,i)=>{
  const n='BTFLy 档位 '+(i+1)
  const name=p.name.trim()
  if(!PROFILE_NAME_RE.test(name))out.push(n+'：名称需为 1-24 位字母、数字、下划线或短横线，且以字母或数字开头。')
  else if(names.has(name.toLowerCase()))out.push(n+'：档位名称「'+name+'」重复。')
  else names.add(name.toLowerCase())
  if(p.interface&&!hasIface(p.interface))out.push(n+(name?'（'+name+'）':'')+'：所选接口已不存在。')
  if(p.interface&&!p.model)out.push(n+(name?'（'+name+'）':'')+'：请选择模型。')
 })
 return out
}

function diffList<T>(before:T[],after:T[],key:(x:T)=>string){
 const counts=new Map<string,number>()
 for(const x of before){const k=key(x);counts.set(k,(counts.get(k)??0)+1)}
 let added=0
 for(const x of after){const k=key(x);const n=counts.get(k)??0;if(n>0)counts.set(k,n-1);else added++}
 let removed=0
 counts.forEach(n=>{removed+=n})
 let changed=0
 if(added===0&&removed===0&&before.length===after.length){
  for(let i=0;i<before.length;i++)if(key(before[i])!==key(after[i]))changed++
 }
 return {added,removed,changed}
}
type SummarySection={key:string;title:string;badge:string;changed:boolean;lines:string[]}
function buildSummary(draft:Assignments,baseline:Assignments,info:ModelsInfo):SummarySection[]{
 const ifaceName=(id:string|null|undefined)=>id?(info.interfaces.find(i=>i.id===id)?.alias??'（接口不存在）'):'未配置'
 const sections:SummarySection[]=[]
 {
  const lines:string[]=[]
  let changed=0
  for(const def of ROLE_DEFS){
   const cur=draft.console[def.key],old=baseline.console[def.key]
   const same=roleKey(cur)===roleKey(old)
   if(!same)changed++
   const present=!!(cur.interface||cur.model)
   lines.push(def.label+'：'+(present?ifaceName(cur.interface)+' · '+(cur.model||'未选模型')+' · 思考深度 '+reasonLabel(cur.reasoning):'未配置')+(same?'':'  ← 已变更'))
  }
  sections.push({key:'console',title:'中控台',badge:changed?changed+' 处变更':'未变化',changed:changed>0,lines})
 }
 {
  const before=baseline.swarm.models,after=draft.swarm.models
  const diff=diffList(before,after,swarmRowKey)
  const coordChanged=coordKey(draft.swarm.coordinator)!==coordKey(baseline.swarm.coordinator)
  const total=diff.added+diff.removed+diff.changed+(coordChanged?1:0)
  const lines:string[]=[]
  const modelBits=[diff.added?'新增 '+diff.added+' 个':'',diff.removed?'删除 '+diff.removed+' 个':'',diff.changed?'修改 '+diff.changed+' 个':''].filter(Boolean)
  lines.push('并行模型：'+after.length+' 个'+(modelBits.length?'（'+modelBits.join(' / ')+'）':''))
  if(after.length){
   after.forEach((r,i)=>{
    const src=r.backend==='api'?ifaceName(r.interface):r.backend+' CLI'
    lines.push('第 '+(i+1)+' 行：'+src+' · '+(r.model||'未填模型')+' · 思考深度 '+reasonLabel(r.reasoning)+(r.enabled===false?'（停用）':''))
   })
  }else lines.push('并行模型行：无（未配置）')
  const coord=draft.swarm.coordinator
  if(coord.backend==='basic')lines.push('协调器：基础规则（无 AI 策略）'+(coordChanged?'  ← 已变更':''))
  else lines.push('协调器：'+coordBackendLabel(coord.backend)+' · '+(coord.backend==='api'?ifaceName(coord.interface)+' · ':'')+(coord.model||'未填模型')+' · 思考深度 '+reasonLabel(coord.reasoning)+(coordChanged?'  ← 已变更':''))
  sections.push({key:'swarm',title:'蜂群',badge:total?total+' 处变更':'未变化',changed:total>0,lines})
 }
 {
  const before=baseline.btfly.profiles,after=draft.btfly.profiles
  const diff=diffList(before,after,profileKey)
  const total=diff.added+diff.removed+diff.changed
  const lines:string[]=[]
  lines.push('档位：'+after.length+' 个'+(after.length?'（'+after.map(p=>p.name||'未命名').join('，')+'）':''))
  after.forEach(p=>{
   lines.push((p.name||'未命名')+(p.default?'（默认）':'')+'：'+ifaceName(p.interface)+' · '+(p.model||'未选模型')+' · '+(p.supports_images?'支持图片':'不支持图片'))
  })
  lines.push('思考深度：不支持（BTFLy 1.3.1 无此参数）')
  sections.push({key:'btfly',title:'BTFLy',badge:total?total+' 处变更':'未变化',changed:total>0,lines})
 }
 return sections
}
function AssignmentSummary({draft,baseline,info}:{draft:Assignments;baseline:Assignments;info:ModelsInfo}){
 const sections=buildSummary(draft,baseline,info)
 return <div className="mc-summary">
  {sections.map(s=><div className="mc-summary-sec" key={s.key}>
   <div className="mc-summary-head"><b>{s.title}</b><span className={'mc-pill'+(s.changed?' warn':'')}>{s.badge}</span></div>
   <ul>{s.lines.map((l,i)=><li key={i}>{l}</li>)}</ul>
  </div>)}
  <p className="mc-note">摘要只包含接口别名、模型与思考深度，不包含任何 API Key。</p>
 </div>
}

function valueText(v:unknown):string{
 if(v==null)return ''
 if(typeof v==='string')return v
 if(typeof v==='number'||typeof v==='boolean')return String(v)
 if(isObj(v)){
  const bits=[v.label,v.state,v.detail,v.error].filter((x):x is string=>typeof x==='string'&&!!x)
  if(v.ok===false&&!bits.some(b=>b.includes('失败')))bits.push('失败')
  if(bits.length)return bits.join(' · ')
  const entries=Object.entries(v)
  if(entries.length)return entries.map(([k,x])=>k+':'+(isObj(x)?JSON.stringify(x):String(x))).join(' ')
 }
 return ''
}
function resultText(r:Record<string,unknown>):string{
 return [str(r.label),str(r.note),str(r.reason),str(r.error),str(r.detail)].filter(Boolean).join('；')
}
function syncStatusFor(app:AppId,res:BindingSaveResult):{app:AppId;label:string;text:string}{
 const results=isObj(res.results)?res.results:null
 const bindings=isObj(res.bindings)?res.bindings:null
 const r=results&&isObj(results[app])?results[app] as Record<string,unknown>:null
 const b=bindings&&isObj(bindings[app])?bindings[app] as Record<string,unknown>:null
 const legacy=isObj(res.status)?res.status:(isObj(res.apply)?res.apply:null)
 const legacyText=legacy&&app in legacy?valueText(legacy[app]):''
 const missingRaw=r&&Array.isArray(r.missing_secret)?r.missing_secret:(b&&Array.isArray(b.missing_secret)?b.missing_secret:[])
 const missing=missingRaw.map(x=>typeof x==='string'?x:String(x)).filter(Boolean)
 let text=''
 if(app==='console'){
  if(r){
   if(r.ok===false)text='应用失败'+(resultText(r)?'：'+resultText(r):'')
   else if(r.configured===false||b?.configured===false)text='未配置（无需应用）'
   else if(r.applied===true)text='已应用（立即生效）'
   else text=resultText(r)||'未应用'
  }else if(legacyText)text=legacyText
  else if(b?.configured===false)text='未配置（无需应用）'
  else text='已保存（后台未返回同步结果）'
 }else{
  const applied=r?.applied===true||b?.applied===true
  const skipped=r?.skipped===true||b?.configured===false
  if(r?.ok===false)text='应用失败'+(resultText(r)?'：'+resultText(r):'')
  else if(skipped)text='未同步（'+((r&&str(r.reason))||'尚未配置')+'）'
  else if(applied)text='已更新（运行中需重启生效）'+(missing.length?'；缺少密钥未写入：'+missing.join('、'):'')
  else if(r||b)text='未同步'+(resultText((r??b)!)?'：'+resultText((r??b)!):'')
  else if(legacyText)text=legacyText
  else text='已保存（后台未返回同步结果）'
 }
 return {app,label:appNames[app],text}
}
function statusLines(res:BindingSaveResult){return (['console','swarm','btfly'] as AppId[]).map(app=>syncStatusFor(app,res))}
function SaveReportBlock({report}:{report:SaveReport}){
 const lines=statusLines(report.res)
 return <div className="mc-report" role="status">
  <div className="mc-report-head">
   <b>已保存并应用</b>
   <span className="mc-pill ok">成功</span>
   <small>{time(report.at)}</small>
  </div>
  <div className="mc-report-rows">
   {lines.map(l=><span key={l.app} data-sync-app={l.app}><b>{l.label}</b>：{l.text}</span>)}
  </div>
  <p className="mc-restart">当蜂群或 BTFLy 正在运行时，需要重启后才会使用新配置（本界面不会自动重启进程）。</p>
 </div>
}

// ---------------------------------------------------------------------------
// V-P1-15 余额自动查询（models-balance：自动识别供应商、缓存 10 分钟、中文状态）
// ---------------------------------------------------------------------------
const BALANCE_AUTO_MS=10*60*1000
function balanceLevel(w:BalanceWallet):'ok'|'warn'|'bad'|'muted'{
 if(w.status==='ok')return w.low_balance?'warn':'ok'
 if(['no_key','quota','rate_limit','unsupported'].includes(w.status))return 'warn'
 if(['key_error','auth','timeout','network','server','bad_response','not_supported'].includes(w.status))return 'bad'
 return 'muted'
}
function balanceStatusText(w:BalanceWallet):string{
 if(w.status==='ok')return w.low_balance?'余额偏低':'余额已更新'
 return w.status_label||'查询异常'
}
function balanceTimeLabel(w:BalanceWallet,nowMs:number):string{
 if(typeof w.checked_ms!=='number')return ''
 const age=Math.max(0,nowMs-w.checked_ms)
 const rel=age<60000?'刚刚更新':age<3600000?Math.floor(age/60000)+' 分钟前':Math.floor(age/3600000)+' 小时前'
 const expired=!!w.stale||(typeof w.expires_ms==='number'&&w.expires_ms<=nowMs)
 if(w.status!=='ok'){
  const head=typeof w.http_status==='number'?`查询失败（HTTP ${w.http_status}）`:(w.status==='timeout'?'查询超时':(w.status==='network'?'网络错误':'查询失败'))
  return head+' · '+rel
 }
 return rel+(expired?' · 已过期（将自动刷新）':'')
}
function BalanceSection({busy,interfacesKey}:{busy:boolean;interfacesKey:string}){
 const [data,setData]=useState<BalanceResult|null>(null)
 const [loading,setLoading]=useState(false)
 const [refreshing,setRefreshing]=useState(false)
 const [error,setError]=useState('')
 const [tick,setTick]=useState(()=>Date.now())
 const seqRef=useRef(0)
 async function load(force:boolean){
  const seq=++seqRef.current
  if(force)setRefreshing(true);else setLoading(true)
  setError('')
  try{
   const res=await api<BalanceResult>('models-balance',JSON.stringify(force?{force:true}:{}))
   if(seq===seqRef.current){setData(res);setTick(Date.now())}
  }catch(e){
   if(seq===seqRef.current)setError(e instanceof Error?e.message:String(e))
  }finally{
   if(seq===seqRef.current){setRefreshing(false);setLoading(false)}
  }
 }
 useEffect(()=>{
  if(!interfacesKey)return
  void load(false)
 },[interfacesKey])
 useEffect(()=>{
  const auto=window.setInterval(()=>{void load(false)},BALANCE_AUTO_MS)
  const rel=window.setInterval(()=>setTick(Date.now()),60000)
  return ()=>{window.clearInterval(auto);window.clearInterval(rel)}
 },[])
 const wallets=data?.wallets??[]
 const groups=data?.wallet_groups??[]
 const ifaceRows=data?.interfaces??[]
 const totalCny=typeof data?.total_cny==='number'&&Number.isFinite(data.total_cny)?data.total_cny:null
 const hasCny=data?.has_cny_balance===true&&totalCny!=null
 const low=data?.low===true
 const totalEntries=data?.total&&typeof data.total==='object'?Object.entries(data.total):[]
 return <section className="mc-section mc-balance-sec" aria-labelledby="mc-balance-title">
  <div className="mc-sec-head">
   <div>
    <h3 id="mc-balance-title">余额自动查询</h3>
    <small>从已保存接口自动识别供应商并使用本机已保存密钥只读查询官方余额接口；逐接口列示各自余额，聚合时同一 Key / 同厂商多 Key 按去重钱包只计一次（取首个成功读数，不重复累加）；失败/未知余额不按 0 计入。缓存 10 分钟、5 秒超时，密钥不回显、不写日志，也不改动 models.json。</small>
   </div>
   <button type="button" disabled={busy||refreshing} onClick={()=>void load(true)}><RefreshCw/>{refreshing?'查询中…':'刷新余额'}</button>
  </div>
  {error&&<p className="mc-balance-error" role="alert">余额查询失败：{error} <button type="button" disabled={busy||refreshing} onClick={()=>void load(true)}>重试</button></p>}
  {!data&&!error&&<p className="mc-empty">{loading?'正在读取余额…':'正在等待 API 接入结果…'}</p>}
  {data&&wallets.length===0&&<p className="mc-empty">尚未保存 API。添加模型 API 后会自动识别供应商并查询余额（首批支持 DeepSeek，其余平台如实显示「暂不支持自动查询」）。</p>}
  {data&&wallets.length>0&&<div className="mc-balance-summary" data-low={low?'true':'false'} data-has-cny={hasCny?'true':'false'} style={{border:'1px solid var(--line)',borderRadius:9,padding:'9px 11px',marginBottom:8,display:'grid',gap:6}}>
   <div className="mc-balance-head">
    <b>去重后钱包合计：</b>
    {hasCny&&totalCny!=null
     ?<strong style={low?{color:'var(--bad)'}:undefined}>CNY {totalCny.toFixed(2)}</strong>
     :<strong>CNY 余额未知（未把失败/未知当 0）</strong>}
    {low&&<span className="mc-pill bad">余额偏低（低于 ¥5）</span>}
   </div>
   {totalEntries.length>0&&<small>{totalEntries.map(([c,v])=>`${c} ${String(v)}`).join(' ／ ')}</small>}
   <small>接口 {data.deduped?.interfaces??ifaceRows.length} 个 · 凭证钱包 {data.deduped?.wallets??wallets.length} 个 · 去重钱包组 {data.deduped?.wallet_groups??groups.length} 个{(data.deduped?.merged_wallets??0)>0?` · 同厂商多 Key 合并 ${data.deduped?.merged_wallets} 个钱包只计一次`:''}</small>
   {groups.some(g=>(g.merged_wallets??1)>1||!!g.merged_reason)&&<p className="mc-balance-reason">
    钱包去重：{groups.filter(g=>(g.merged_wallets??1)>1||!!g.merged_reason).map(g=>`${g.provider_label||g.provider||'未知平台'}：${g.merged_reason||`${g.merged_wallets??1} 个钱包 / ${g.merged_interfaces??0} 个接口合并只计一次`}`).join('；')}
   </p>}
  </div>}
  {data&&ifaceRows.length>0&&<div className="capabilities mc-balance-ifaces"><table>
   <thead><tr><th>接口（逐接口列示）</th><th>厂商</th><th>状态</th><th>接口余额</th><th>钱包组</th></tr></thead>
   <tbody>{ifaceRows.map((it,i)=>{
    const bad=it.status!=='ok'&&it.status!=='unknown'
    const amounts=(it.balances??[]).map(b=>`${b.currency} ${b.total}`).join(' ／ ')
    return <tr key={(it.interface_id||it.alias||'if')+'-'+i} data-interface-alias={it.alias||''}>
     <td>{it.alias||it.interface_id||'未命名'}{it.shared&&<small>（同 Key 共用钱包）</small>}</td>
     <td>{it.provider_label||it.provider||'—'}</td>
     <td>{bad?'查询未成功':(it.status_label||(it.status==='ok'?'余额已更新':'—'))}</td>
     <td>{it.status==='ok'?(amounts||'—'):'—'}{it.low_balance===true&&<em style={{color:'var(--bad)'}}> 余额偏低</em>}</td>
     <td><code>{it.wallet_group_id||'—'}</code></td>
    </tr>})}</tbody>
  </table></div>}
  {data&&wallets.length>0&&<div className="mc-balance-list">
   {wallets.map((w,idx)=>{
    const level=balanceLevel(w)
    const balances=w.balances??[]
    return <article className={'mc-balance-card level-'+level} key={(w.provider||'')+':'+(w.key_fp||'')+':'+idx} data-balance-provider={w.provider||''}>
     <div className="mc-balance-head">
      <b>{w.provider_label||w.provider||'未识别平台'}</b>
      <span className={'mc-pill '+level}>{balanceStatusText(w)}</span>
      {w.low_balance===true&&<span className="mc-pill warn">余额偏低（低于 ¥5）</span>}
      {w.aliases.length>0&&<span className="mc-balance-aliases">接口：{w.aliases.join('、')}</span>}
      {w.source&&<span className="mc-balance-source">{w.source}</span>}
     </div>
     {w.status==='ok'&&balances.length>0&&<div className="mc-balance-amounts">
      {balances.map(b=><span className="mc-balance-amount" key={b.currency}>
       <b>{b.currency} {b.total}</b>
       {(b.topped_up||b.granted)&&<small>充值 {b.topped_up||'—'} · 赠送 {b.granted||'—'}</small>}
      </span>)}
     </div>}
     {w.status!=='ok'&&<p className="mc-balance-reason">{w.detail||w.status_label||'查询失败'}</p>}
     <div className="mc-balance-foot">
      {balanceTimeLabel(w,tick)&&<span>{balanceTimeLabel(w,tick)}</span>}
      {w.cached&&<span>缓存结果</span>}
      {typeof w.http_status==='number'&&w.status!=='ok'&&<span>HTTP {w.http_status}</span>}
      {w.endpoint&&<span className="mc-balance-endpoint">官方接口：{w.endpoint}</span>}
      {(w.status==='no_key'||w.status==='key_error'||w.status==='auth')&&<span className="mc-hint-inline">请在上方「API 接入」检查或填写密钥后点「刷新余额」。</span>}
     </div>
    </article>
   })}
  </div>}
 </section>
}

// ---------------------------------------------------------------------------
// 模型中心 v2 主组件
// ---------------------------------------------------------------------------
export function ModelsCenter({busy=false,notify}:{
 busy?:boolean;error?:string;
 run:(fn:()=>Promise<void>)=>void;
 notify:(text:string)=>void;
}){
 const [info,setInfo]=useState<ModelsInfo>()
 const [problem,setProblem]=useState('')
 const [draft,setDraft]=useState<Assignments>()
 const [baseline,setBaseline]=useState<Assignments>()
 const loadedRef=useRef(false)
 const [tab,setTab]=useState<AppId>('console')
 const [wiz,setWiz]=useState<{iface?:ModelInterface}|null>(null)
 const [confirm,setConfirm]=useState(false)
 const [savingBinding,setSavingBinding]=useState(false)
 const [applyError,setApplyError]=useState('')
 const [saveError,setSaveError]=useState('')
 const [saveReport,setSaveReport]=useState<SaveReport|null>(null)
 const [applying,setApplying]=useState(false)
 const assignRef=useRef<HTMLDivElement>(null)

 const [remove,setRemove]=useState<ModelInterface|null>(null)
 const [removeError,setRemoveError]=useState('')
 const [removing,setRemoving]=useState(false)
 // 能力批量探测（V-P1-17）：先 dry-run 展示候选，用户确认后才发送最小探测请求
 const [probePlan,setProbePlan]=useState<ProbeBatchResult|null>(null)
 const [probeResult,setProbeResult]=useState<ProbeBatchResult|null>(null)
 const [probeError,setProbeError]=useState('')
 const [autoProbeNote,setAutoProbeNote]=useState('')
 const autoProbeRef=useRef(false)
 const [probing,setProbing]=useState(false)
 const draftRef=useRef<Assignments|undefined>(undefined)
 const baselineRef=useRef<Assignments|undefined>(undefined)
 draftRef.current=draft
 baselineRef.current=baseline

 async function load(refreshAssignments=false){
  try{
   const v=await api<ModelsInfo>('models-info')
   setInfo(v);setProblem('')
   const dirtyNow=!!(draftRef.current&&baselineRef.current&&assignmentsKey(draftRef.current)!==assignmentsKey(baselineRef.current))
   if(!loadedRef.current||(refreshAssignments&&!dirtyNow)){
    loadedRef.current=true
    const next=normalizeAssignments(v.assignments,v)
    setDraft(next);setBaseline(next)
   }
  }catch(e){setProblem(e instanceof Error?e.message:String(e))}
 }
 useEffect(()=>{void load()},[])
 const reload=()=>load(true)
 useEffect(()=>{
  if(navigator.webdriver||autoProbeRef.current||!info)return
  const ifaces=(info.interfaces??[]).filter(i=>i.enabled!==false&&i.has_secret)
  if(!ifaces.length)return
  const hasPending=ifaces.some(i=>(i.models??[]).some(m=>m.chat_ok==null&&m.tools_ok==null&&m.reasoning_effort===undefined))
  if(!hasPending)return
  const pending=ifaces.map(i=>i.id+':'+(i.models??[]).map(m=>(m.chat_ok==null&&m.tools_ok==null&&m.reasoning_effort===undefined)?m.id:'_').join(',')).join('|')
  try{if(sessionStorage.getItem('ccb.models.autoProbeSig')===pending)return}catch{/* sessionStorage 不可用则本次仍尝试 */}
  autoProbeRef.current=true
  void (async()=>{
   let tested=0,rounds=0,lastSig=''
   try{
    if(typeof sessionStorage!=='undefined')sessionStorage.setItem('ccb.models.autoProbeSig',pending)
    setAutoProbeNote('正在自动短测模型可用性…')
    while(rounds<8){
     rounds++
     const plan=await api<ProbeBatchResult>('models-probe-batch','{}')
     const cands=plan.candidates??[]
     if(!cands.length)break
     const sig=cands.map(c=>c.interface_id+':'+c.model).join('|')
     if(sig===lastSig)break
     lastSig=sig
     const res=await api<ProbeBatchResult>('models-probe-batch',JSON.stringify({confirm:true}))
     tested+=res?.updated??res?.succeeded??0
     if(!(res?.succeeded??0)&&!(res?.failed??0))break
    }
    setAutoProbeNote(tested?`自动短测完成：已更新 ${tested} 项模型可用状态。`:'自动短测完成：模型可用性已是最新。')
    if(tested)await load(false)
   }catch(e){
    setAutoProbeNote('自动短测未完成：'+(e instanceof Error?e.message:String(e))+'（可点「一键探测未测接口」手动重试）')
   }
  })()
 },[info])

 const updateDraft:DraftUpdate=(fn)=>{setDraft(prev=>prev?fn(prev):prev)}
 const dirty=!!(draft&&baseline&&assignmentsKey(draft)!==assignmentsKey(baseline))
 const problems=draft&&info?validateDraft(draft,info):[]
 const effectiveReport=dirty?null:saveReport

 function refsFromDraft(id:string):string[]{
  const out:string[]=[]
  const d=draft
  if(!d)return out
  if(d.console.agent.interface===id)out.push('中控台 · Agent')
  if(d.console.assistant.interface===id)out.push('中控台 · AI 调度建议')
  if(d.console.autopilot.interface===id)out.push('中控台 · AI 自动值守')
  d.swarm.models.forEach((r,i)=>{if(r.backend==='api'&&r.interface===id)out.push('蜂群 · 并行模型 '+(i+1))})
  if(d.swarm.coordinator.backend==='api'&&d.swarm.coordinator.interface===id)out.push('蜂群 · 协调器')
  d.btfly.profiles.forEach(p=>{if(p.interface===id)out.push('BTFLy · 档位 '+(p.name||'未命名'))})
  return out
 }
 function gotoTab(t:AppId){
  setTab(t)
  window.setTimeout(()=>{assignRef.current?.scrollIntoView({behavior:'smooth',block:'start'})},60)
 }
 async function confirmRemoveInterface(){
  if(!remove||removing)return
  setRemoving(true);setRemoveError('')
  const target=remove
  try{
   await api('models-delete-interface',target.id)
   setRemove(null)
   await reload()
   notify('已删除接口「'+target.alias+'」及其已保存密钥。')
  }catch(e){setRemoveError(e instanceof Error?e.message:String(e))}
  finally{setRemoving(false)}
 }
 async function saveBindings(){
  if(!draft||savingBinding)return
  setSavingBinding(true);setSaveError('')
  try{
   // 只提交已配置/已改动的端：未配置的蜂群/空 BTFLy 占位不提交，否则后台会按
   // “至少一个模型行/档位”拒绝仅设置中控台的保存（后端支持部分 patch）。
   const payload: Record<string, unknown>={
    console:draft.console,
    apply:true,
   }
   const swarmTouched=draft.swarm.models.length>0||(baseline?.swarm.models.length??0)>0
   if(swarmTouched)payload.swarm={...draft.swarm,coordinator:coordPayload(draft.swarm.coordinator)}
   const btflyReal=(ps:BtflyProfile[]|undefined)=>!!ps&&ps.some(p=>(p.interface??'')!==''||(p.model??'').trim()!=='')
   const btflyChanged=!!baseline&&JSON.stringify(draft.btfly.profiles)!==JSON.stringify(baseline.btfly.profiles)
   if(btflyReal(draft.btfly.profiles)||btflyReal(baseline?.btfly.profiles)||btflyChanged)payload.btfly=draft.btfly
   const res=await api<BindingSaveResult>('models-binding-set',JSON.stringify(payload))
   if(res&&res.ok===false)throw new Error((res.errors??[]).join('；')||'后台拒绝了本次分配保存。')
   if(res?.errors?.length)throw new Error(res.errors.join('；'))
   const next=res?.assignments?normalizeAssignments(res.assignments,info!):draft
   setDraft(next);setBaseline(next)
   setSaveReport({at:Date.now(),res})
   setConfirm(false)
   notify('模型分配已保存并应用。')
   await reload()
  }catch(e){setSaveError(e instanceof Error?e.message:String(e))}
  finally{setSavingBinding(false)}
 }
 async function reapply(){
  if(busy||applying)return
  setApplying(true);setApplyError('')
  try{
   const res=await api<BindingSaveResult>('models-binding-apply','{}')
   if(res&&res.ok===false)throw new Error((res.errors??[]).join('；')||'后台拒绝应用当前分配。')
   if(res?.errors?.length)throw new Error(res.errors.join('；'))
   setSaveReport({at:Date.now(),res})
   notify('已重新应用保存的模型分配。')
   await reload()
  }catch(e){setApplyError(e instanceof Error?e.message:String(e))}
  finally{setApplying(false)}
 }

 useEffect(()=>{if(!confirm)setSaveError('')},[confirm])
 async function openProbePlan(){
  if(probing||busy)return
  setProbing(true);setProbeError('')
  try{
   const plan=await api<ProbeBatchResult>('models-probe-batch','{}')
   if(!plan.candidates?.length){
    const skippedCount=plan.skipped?.length??0
    notify('没有需要补测的接口'+(skippedCount?`（已跳过 ${skippedCount} 个：已探测/停用/缺密钥/协议不支持）`:'')+'，未发送任何请求。')
    return
   }
   setProbePlan(plan)
  }catch(e){setProbeError(e instanceof Error?e.message:String(e))}
  finally{setProbing(false)}
 }
 async function runProbe(){
  if(probing||busy)return
  setProbing(true);setProbeError('')
  try{
   const res=await api<ProbeBatchResult>('models-probe-batch',JSON.stringify({confirm:true}))
   setProbePlan(null)
   setProbeResult(res)
   await reload()
   notify(`能力探测完成：成功 ${res.succeeded??0}，失败 ${res.failed??0}`+(res.remaining?`，剩余 ${res.remaining} 个可再次探测`:'')+'。')
  }catch(e){setProbeError(e instanceof Error?e.message:String(e))}
  finally{setProbing(false)}
 }

 const delRefs=remove?refsFromDraft(remove.id):[]
 const interfacesKey=info?info.interfaces.map(i=>[i.id,i.base_url,i.has_secret?'1':'0',String(i.updated_ms??'')].join(':')).join('|')+'#ready':''

 return <section className="models models-v2">
  <h2>模型与接口</h2>
  <p>统一管理模型接入：先添加 API 并勾选可用模型，再在下方为「中控台 / 蜂群 / BTFLy」分配接口、模型与思考深度。API Key 只以本机加密方式保存，界面不回显、不写日志。</p>
  {problem&&<p role="alert">读取模型设置失败：{problem} <button type="button" onClick={()=>void load()}>重试</button></p>}
  {!info&&!problem&&<p>正在读取模型设置…</p>}
  {info&&draft&&baseline&&<>
   <section className="mc-section" aria-labelledby="mc-overview-title">
    <div className="mc-sec-head">
     <div>
      <h3 id="mc-overview-title">接入总览</h3>
      <small>中控台 / 蜂群 / BTFLy 各接入了哪些 API、模型与思考深度，一眼看懂；点卡片「修改」跳到下方对应分配。</small>
     </div>
    </div>
    <OverviewCards draft={draft} info={info} report={effectiveReport} busy={busy} onEdit={gotoTab} onAdd={()=>setWiz({})}/>
    <GlobalStatus draft={draft} info={info} report={saveReport} dirty={dirty}/>
   </section>

   <BalanceSection busy={busy} interfacesKey={interfacesKey}/>

   <ApiList info={info} busy={busy} onAdd={()=>setWiz({})} onEdit={i=>setWiz({iface:i})} onDelete={i=>{setRemoveError('');setRemove(i)}} onProbe={()=>void openProbePlan()} probing={probing}/>
   {probeError&&!probePlan&&<p className="mc-probe-error" role="alert">能力探测失败：{probeError}</p>}
   {autoProbeNote&&<p className="mc-auto-probe" role="status">{autoProbeNote}</p>}

   <div className="mc-assign" ref={assignRef} id="models-assign">
    <div className="mc-sec-head mc-assign-head">
     <div>
      <h3>应用分配</h3>
      <small>分别设置中控台、蜂群与 BTFLy 使用的接口、模型与思考深度；保存前会显示脱敏变更摘要。</small>
     </div>
     <div className="mc-tabs" role="tablist" aria-label="应用分配">
      {TAB_DEFS.map(t=><button type="button" role="tab" id={'mc-tab-'+t.id} aria-selected={tab===t.id} aria-controls={'mc-panel-'+t.id} key={t.id} className={tab===t.id?'active':''} onClick={()=>setTab(t.id)}>{t.label}</button>)}
     </div>
    </div>
    <div role="tabpanel" id={'mc-panel-'+tab} aria-labelledby={'mc-tab-'+tab} className="mc-tabpanel">
     {tab==='console'&&<ConsolePanel draft={draft} info={info} busy={busy} onChange={updateDraft}/>}
     {tab==='swarm'&&<SwarmPanel draft={draft} info={info} busy={busy} onChange={updateDraft}/>}
     {tab==='btfly'&&<BtflyPanel draft={draft} info={info} busy={busy} onChange={updateDraft}/>}
    </div>
    {saveReport&&!dirty&&<SaveReportBlock report={saveReport}/>}
    <div className="mc-savebar">
     <div className="mc-saveinfo">
      {dirty?<b className="mc-dirty">有未保存的分配修改</b>:<span>分配与已保存配置一致</span>}
      {problems.length>0&&<ul className="mc-problems">{problems.slice(0,4).map((p,i)=><li key={i}>{p}</li>)}</ul>}
      {applyError&&<p className="mc-warn-inline" role="alert">应用失败：{applyError}</p>}
     </div>
     <div className="actions">
      <button type="button" disabled={busy||dirty||applying} onClick={()=>void reapply()}><RefreshCw/>{applying?'应用中…':'重新应用已保存分配'}</button>
      <button type="button" className="primary" disabled={busy||!dirty||problems.length>0} onClick={()=>{setSaveError('');setConfirm(true)}}>保存分配…</button>
     </div>
    </div>
   </div>

  </>}

  {wiz&&info&&<ApiWizard key={wiz.iface?.id??'new'} info={info} initialIface={wiz.iface} busy={busy} reload={reload} notify={notify} close={()=>setWiz(null)} onGotoAssign={()=>gotoTab('console')} onApplied={res=>setSaveReport({at:Date.now(),res})}/>}

  {confirm&&draft&&baseline&&info&&<Modal title="确认保存模型分配" close={()=>{if(!savingBinding)setConfirm(false)}}>
   <div className="mc-confirm">
    <p>将保存以下分配并立即应用到各端（摘要不包含任何 API Key）：</p>
    <AssignmentSummary draft={draft} baseline={baseline} info={info}/>
    {saveError&&<p role="alert">{saveError}</p>}
    <p className="hint">保存后中控台立即生效；当蜂群或 BTFLy 正在运行时，需要重启后才会使用新配置（本界面不会自动重启进程）。</p>
    <footer>
     <button type="button" disabled={savingBinding} onClick={()=>setConfirm(false)}>取消</button>
     <button type="button" className="primary" disabled={savingBinding||busy} onClick={()=>void saveBindings()}>{savingBinding?'保存中…':'确认保存并应用'}</button>
    </footer>
   </div>
  </Modal>}

  {probePlan&&<Modal title="确认探测模型能力" close={()=>{if(!probing)setProbePlan(null)}}>
   <div className="mc-probe">
    <p>将向以下 {probePlan.candidates?.length??0} 个接口各发送一次最小能力探测（每个接口约 2 次极短请求：工具调用 + 思考参数），可能产生少量 token 费用；不会发送题目、日志或工作区内容。{(probePlan.remaining??0)>0&&` 单次最多探测 ${probePlan.limit??20} 个，剩余 ${probePlan.remaining} 个可在本次完成后再次探测。`}</p>
    <ul className="mc-probe-list">
     {(probePlan.candidates??[]).map(c=><li key={c.interface_id+':'+c.model}><b>{c.alias||c.interface_id}</b><code>{c.model}</code><span className="mc-probe-reason">{c.reason||'尚未探测'}</span></li>)}
    </ul>
    <p className="mc-probe-note">{probePlan.notice||'尚未发送任何请求，需你确认后才会发送。'}</p>
    {probeError&&<p role="alert" className="mc-warn-inline">{probeError}</p>}
    <footer>
     <button type="button" disabled={probing} onClick={()=>setProbePlan(null)}>取消</button>
     <button type="button" className="primary" disabled={probing||busy} onClick={()=>void runProbe()}>{probing?'探测中…':'确认探测（可能产生少量费用）'}</button>
    </footer>
   </div>
  </Modal>}

  {probeResult&&<Modal title="能力探测结果" close={()=>setProbeResult(null)}>
   <div className="mc-probe">
    <p>成功 {probeResult.succeeded??0} · 失败 {probeResult.failed??0}{(probeResult.remaining??0)>0?` · 剩余 ${probeResult.remaining} 个`:''}。成功项已写入 tools_ok / cap_checked_ms；失败项未写入任何能力字段。</p>
    <ul className="mc-probe-list">
     {(probeResult.results??[]).map((r,idx)=><li key={r.interface_id+':'+r.model+':'+idx}>
      <b>{r.alias||r.interface_id}</b><code>{r.model}</code>
      <span className={'mc-pill '+(r.ok?'ok':'bad')}>{r.ok?(r.tools_ok===false?'不支持工具调用':'工具调用已验证'):'探测失败'}</span>
      <span className="mc-probe-reason">{r.detail||''}</span>
     </li>)}
    </ul>
    {(probeResult.skipped?.length??0)>0&&<details className="mc-probe-skipped"><summary>跳过 {probeResult.skipped!.length} 个接口</summary><ul>{(probeResult.skipped??[]).map(s=><li key={s.interface_id}><b>{s.alias||s.interface_id}</b><span>{s.reason}</span></li>)}</ul></details>}
    <footer><button type="button" className="primary" onClick={()=>setProbeResult(null)}>关闭</button></footer>
   </div>
  </Modal>}

  {remove&&info&&<Modal title="删除 API" close={()=>{if(!removing)setRemove(null)}}>
   <div className="models-del">
    <p>确认删除 API「{remove.alias}」？将同时删除该接口已保存的密钥密文，且不可恢复。</p>
    {delRefs.length>0&&<p className="models-impact">该接口正被 {delRefs.join('、')} 引用。若仍被引用，后台会拒绝删除；请先在「应用分配」中改用其它接口。</p>}
    <p className="hint">删除只影响该 API 与密钥，不会回滚已经写入各端的 .env 文件。</p>
    {removeError&&<p role="alert">{removeError}</p>}
    <footer>
     <button type="button" disabled={removing} onClick={()=>{setRemoveError('');setRemove(null)}}>取消</button>
     <button type="button" className="primary" disabled={removing} onClick={()=>void confirmRemoveInterface()}>{removing?'删除中…':'确认删除'}</button>
    </footer>
   </div>
  </Modal>}

 </section>
}
