import {Fragment,useCallback,useEffect,useRef,useState,type SyntheticEvent} from 'react'
import {Download,ExternalLink,RefreshCw,Search,Send} from 'lucide-react'
import {invoke,isTauri} from '@tauri-apps/api/core'
import {api,time,type Contest} from './archive'
import './control.css'
import './platform.css'

// ---------- 平台同步与 BTFLy 派发面板（CTFd / 春秋网页 / 自动识别） ----------
export type PlatformKind='ctfd'|'none'|'chunqiu'
export type PlatformGateCheck={id?:string;label?:string;ok?:boolean|null;required?:boolean;detail?:string;skipped?:boolean;[key:string]:unknown}
export type PlatformGate={status?:'unchecked'|'ok'|'failed'|'unverified'|string;ok?:boolean;checked_ms?:number;checks?:PlatformGateCheck[];missing?:string[];error_kind?:string;message?:string}
export type PlatformHealth={last_ok_ms?:number;last_attempt_ms?:number;last_error?:string|null;error_kind?:string|null;retry_after_ms?:number;next_attempt_ms?:number;consecutive_failures?:number}
export type PlatformConfig={
 kind?:PlatformKind|string;
 kind_mode?:string;
 base_url?:string;
 contest_url?:string;
 contest_key?:string;
 has_token?:boolean;
 token_saved?:boolean;
 token_state?:string;
 contest?:string;
 auto_sync?:boolean;
 swarm_direct?:boolean;
 supported?:boolean;
 unverified?:boolean;
 paused?:boolean;
 pause_reason?:string;
 gate?:PlatformGate;
 health?:PlatformHealth;
 sync_interval_ms?:number;
 last_sync_ms?:number|null;
 last_error?:string|null;
 [key:string]:unknown;
}
export type PlatformLastRun={
 ok?:boolean;
 at_ms?:number|null;
 finished_ms?:number|null;
 elapsed_ms?:number|null;
 error?:string|null;
 running?:boolean;
 [key:string]:unknown;
}
export type PlatformTaskRow={
 external_id?:string|number|null;
 task:string;
 title?:string|null;
 category?:string|null;
 value?:number|string|null;
 solved?:boolean;
 synced_ms?:number|null;
 file_count?:number|null;
 error?:string|null;
 [key:string]:unknown;
}
export type PlatformCounts={challenges?:number; solved?:number; files?:number; bytes?:number}
export type PlatformInfo={
 ok?:boolean;
 config?:PlatformConfig|null;
 last_run?:PlatformLastRun|null;
 tasks?:PlatformTaskRow[];
 counts?:PlatformCounts;
 error?:string;
 message?:string;
 has_token?:boolean;
 sync_running?:boolean;
}
export type PlatformStatus={
 ok?:boolean;
 contest?:string;
 configured?:boolean;
 kind?:string;
 kind_label?:string;
 kind_mode?:string;
 supported?:boolean;
 unverified?:boolean;
 auto_sync?:boolean;
 paused?:boolean;
 connected?:boolean;
 sync_available?:boolean;
 status?:string;
 status_label?:string;
 gate?:PlatformGate;
 health?:PlatformHealth;
 last_ok_ms?:number|null;
 last_sync_ms?:number|null;
 last_check_ms?:number|null;
 last_error?:string|null;
 error_kind?:string;
 next_attempt_ms?:number;
 retry_after_ms?:number;
 sync_interval_ms?:number;
 revision?:number;
 blood_capability?:string;
 token_state?:string;
 has_token?:boolean;
 archive_changed?:boolean;
}
export type PlatformCheckResult={
 ok?:boolean;
 status?:string;
 checked_ms?:number;
 elapsed_ms?:number;
 checks?:PlatformGateCheck[];
 missing?:string[];
 error_kind?:string;
 message?:string;
 token_state?:string;
 blood_capability?:string;
 gate?:PlatformGate;
 error?:string;
}
export type PlatformTestResult={ok?:boolean; message?:string; challenge_count?:number; elapsed_ms?:number; error?:string}
export type PlatformSaveResult={
 ok?:boolean;
 saved?:boolean;
 supported?:boolean;
 unverified?:boolean;
 contest?:string;
 config?:PlatformConfig|null;
 token_saved?:boolean;
 swarm_env_updated?:boolean;
 swarm_env_path?:string;
 swarm_env_note?:string;
 check_required?:boolean;
 gate?:PlatformGate;
 warnings?:string[];
 error?:string;
 message?:string;
}
export type PlatformSyncError={id?:string|number; error?:string}
export type PlatformSyncResult={
 ok?:boolean;
 fetched?:number;
 created?:number;
 updated?:number;
 files_downloaded?:number;
 files_skipped?:number;
 bytes?:number;
 solved?:number;
 errors?:PlatformSyncError[];
 elapsed_ms?:number;
 archive_dir?:string;
 tasks?:PlatformTaskRow[];
 error?:string;
 message?:string;
}
export type PlatformDispatchItem={task?:string; ok?:boolean; handoff?:unknown; outbox?:unknown; error?:string}
export type PlatformDispatchResult={ok?:boolean; results?:PlatformDispatchItem[]; error?:string; message?:string}

export type PlatformPanelProps={
 contest?:Contest;
 disabled?:boolean;
 notify:(message:string)=>void;
 reload?:()=>Promise<void>|void;
}

type FormKind='ctfd'|'chunqiu'|'auto'
type FormState={kind:FormKind; base_url:string; contest_link:string; token:string; clear_token:boolean; auto_sync:boolean; sync_interval_s:string}
const EMPTY_FORM:FormState={kind:'ctfd', base_url:'', contest_link:'', token:'', clear_token:false, auto_sync:false, sync_interval_s:'2'}
type FilterKey='all'|'unsolved'|'solved'|'error'
const FILTERS:[FilterKey,string][]=[['all','全部'],['unsolved','未解'],['solved','已解'],['error','错误']]
type DispatchRowState={state:'running'|'ok'|'fail'; text:string}
type GateTone='ok'|'pending'|'bad'|'muted'

const CHUNQIU_HOST=/match\.ichunqiu\.com/i
const CHUNQIU_UNVERIFIED='待实机验证，不可用（可保存绑定，不发起真实同步）'
const TONE_LABEL:Record<GateTone,string>={ok:'已连通 · 自动同步可用',pending:'待自检',bad:'未连通 · 已暂停',muted:'待验证不可用'}
const STATUS_TONE:Record<string,GateTone>={ok:'ok',unchecked:'pending',failed:'bad',paused:'bad',unverified:'muted',unconfigured:'muted'}
const CHECK_LABELS:Record<string,string>={
 url_reachable:'平台地址可达',
 platform_recognized:'平台类型识别',
 credential_format:'凭据格式',
 auth_identity:'账号身份验证',
 challenges:'读取题目列表',
 my_solves:'读取已解记录',
 solves_board:'解出榜能力探测',
 submit_permission:'提交权限探测',
 contest_match:'赛事名称匹配',
}
const FIX_HINTS:Record<string,string>={
 url_reachable:'确认平台地址可从本机访问（地址拼写、网络、防火墙或代理）。',
 platform_recognized:'确认地址指向受支持的 CTFd 平台，或填写正确的春秋比赛链接。',
 credential_format:'重新检查 API Token / 春秋登录凭据格式后保存。',
 auth_identity:'确认 Token 有效且对应账号可访问该赛事（401/403 请重新保存凭据）。',
 challenges:'确认账号能看到该赛事题目列表、比赛已开放。',
 my_solves:'确认账号已加入该赛事/队伍，然后重试自检。',
 solves_board:'检查平台是否开放解出榜查询（可选能力，不影响连通）。',
 submit_permission:'确认账号具备提交权限、比赛未关闭提交（自检不会提交真实 flag）。',
 contest_match:'确认绑定赛事与平台比赛名称一致。',
}

const errText=(e:unknown)=>e instanceof Error?e.message:String(e??'未知错误')
const clip=(s:string,n:number)=>s.length>n?s.slice(0,n-1)+'…':s
const asText=(v:unknown)=>typeof v==='string'?v:typeof v==='number'?String(v):v==null?'':(typeof v==='object'?JSON.stringify(v):String(v))
const isUrl=(v:string)=>/^https?:\/\//i.test(v)
const clampIntervalS=(v:number)=>Math.min(5,Math.max(1,Math.round(Number.isFinite(v)&&v>0?v:2)))
const parseIntervalS=(raw:string)=>{const n=Number(raw);return clampIntervalS(Number.isFinite(n)&&n>0?n:2)}
function detectAutoKind(raw:string):'ctfd'|'chunqiu'{
 const v=raw.trim()
 if(!v)return 'ctfd'
 if(CHUNQIU_HOST.test(v)||/[?&]k=[^&#\s]+/i.test(v))return 'chunqiu'
 if(!isUrl(v))return 'chunqiu'
 return 'ctfd'
}
function parseChunqiuLink(raw:string):{url?:string;key?:string}{
 const v=raw.trim()
 if(!v)return {}
 if(isUrl(v)){
  let key=''
  try{const u=new URL(v);key=u.searchParams.get('k')??''}catch{const m=/[?&]k=([^&#\s]+)/i.exec(v);if(m)key=decodeURIComponent(m[1])}
  return {url:v,key:key||undefined}
 }
 return {key:v}
}
function chunqiuJsonCredential(tok:string){
 if(!tok.startsWith('{'))return false
 try{JSON.parse(tok);return true}catch{return false}
}
function buildSavePayload(form:FormState,contestId:string):{payload?:Record<string,unknown>;error?:string}{
 const mode=form.kind
 const base=form.base_url.trim()
 const link=form.contest_link.trim()
 let effKind:'ctfd'|'chunqiu'
 let rawLink=''
 if(mode==='ctfd'){effKind='ctfd'}
 else if(mode==='chunqiu'){effKind='chunqiu';rawLink=link}
 else {rawLink=base;effKind=detectAutoKind(rawLink)}
 if(mode==='ctfd'){
  if(!base)return {error:'请填写平台地址（例如 http://127.0.0.1:8099）。'}
  if(!isUrl(base))return {error:'平台地址需以 http:// 或 https:// 开头。'}
  if(CHUNQIU_HOST.test(base))return {error:'该链接是春秋比赛链接，请把平台类型改为「春秋网页」或「自动识别」后再保存。'}
 }else if(effKind==='chunqiu'){
  if(!rawLink)return {error:'请填写春秋比赛链接（https://match.ichunqiu.com/index?k=…）或比赛 k。'}
  if(isUrl(rawLink)){
   if(!CHUNQIU_HOST.test(rawLink))return {error:'春秋比赛链接需为 match.ichunqiu.com 的链接（…/index?k=…），或仅填写比赛 k。'}
   const parsed=parseChunqiuLink(rawLink)
   if(!parsed.key)return {error:'春秋比赛链接中缺少 k 参数。'}
  }else{
   if(/\s/.test(rawLink)||rawLink.length>256)return {error:'比赛 k 格式不正确（不含空白，长度不超过 256）。'}
  }
 }else{
  if(!rawLink)return {error:'请填写平台地址或春秋比赛链接（自动识别按链接判断平台类型）。'}
  if(!isUrl(rawLink))return {error:'自动识别的平台地址需以 http:// 或 https:// 开头。'}
 }
 const tok=form.token.trim()
 if(tok&&!form.clear_token&&effKind==='chunqiu'){
  if(!/^login:match_/.test(tok)&&!chunqiuJsonCredential(tok))
   return {error:'春秋登录凭据仅接受以 login:match_ 开头的值或整段 JSON（password 字段）。'}
 }
 const payload:Record<string,unknown>={kind:mode,auto_sync:!!form.auto_sync,sync_interval_ms:parseIntervalS(form.sync_interval_s)*1000,apply_swarm:true}
 if(contestId)payload.contest=contestId
 if(mode==='ctfd'){
  payload.base_url=base
 }else if(effKind==='chunqiu'){
  const parsed=parseChunqiuLink(rawLink)
  if(parsed.url){payload.base_url=parsed.url;payload.contest_url=parsed.url}
  if(parsed.key)payload.contest_key=parsed.key
 }else{
  payload.base_url=base
 }
 if(form.clear_token)payload.clear_token=true
 else if(tok)payload.token=tok
 return {payload}
}
function asGate(v:unknown):PlatformGate|null{
 if(!v||typeof v!=='object')return null
 return v as PlatformGate
}
function normalizeCheckGate(r:PlatformCheckResult|null|undefined):PlatformGate|null{
 if(!r||typeof r!=='object')return null
 const g=asGate(r.gate)
 if(g)return g
 if(Array.isArray(r.checks)||typeof r.status==='string'){
  const st=typeof r.status==='string'&&r.status?r.status:(r.ok?'ok':'failed')
  return {status:st,ok:!!r.ok,checked_ms:r.checked_ms??Date.now(),checks:Array.isArray(r.checks)?r.checks:[],missing:Array.isArray(r.missing)?r.missing:[],error_kind:r.error_kind??'',message:r.message??r.error??''}
 }
 return null
}
function pickGate(p?:PlatformStatus|null,cr?:PlatformCheckResult|null,cfg?:PlatformConfig|null):PlatformGate|null{
 const list:PlatformGate[]=[]
 const a=asGate(p?.gate);if(a)list.push(a)
 const b=normalizeCheckGate(cr);if(b)list.push(b)
 const c=asGate(cfg?.gate);if(c)list.push(c)
 if(!list.length)return null
 list.sort((x,y)=>(Number(y.checked_ms)||0)-(Number(x.checked_ms)||0))
 return list[0]
}
function deriveGateView(input:{status?:string;statusLabel?:string;kind:string;configured:boolean;paused:boolean;unverified:boolean;gate:PlatformGate|null;saveFailed:boolean}):{tone:GateTone;label:string;unconfigured:boolean}{
 const {status,statusLabel,kind,configured,paused,unverified,gate,saveFailed}=input
 if(saveFailed)return {tone:'bad',label:TONE_LABEL.bad,unconfigured:false}
 if(unverified||kind==='chunqiu')return {tone:'muted',label:TONE_LABEL.muted,unconfigured:false}
 const st=typeof status==='string'?status:''
 if(st==='unconfigured')return {tone:'muted',label:'未配置',unconfigured:true}
 if(st&&STATUS_TONE[st]){
  const tone=STATUS_TONE[st]
  const label=typeof statusLabel==='string'&&statusLabel?statusLabel:TONE_LABEL[tone]
  return {tone,label,unconfigured:false}
 }
 if(paused&&gate?.status!=='unchecked')return {tone:'bad',label:TONE_LABEL.bad,unconfigured:false}
 if(!configured&&kind==='none')return {tone:'muted',label:'未配置',unconfigured:true}
 const gs=typeof gate?.status==='string'?gate.status:''
 if(gs==='ok')return {tone:'ok',label:TONE_LABEL.ok,unconfigured:false}
 if(gs==='failed')return {tone:'bad',label:TONE_LABEL.bad,unconfigured:false}
 if(gs==='unverified')return {tone:'muted',label:TONE_LABEL.muted,unconfigured:false}
 return {tone:'pending',label:TONE_LABEL.pending,unconfigured:false}
}
function gateCheckState(c:PlatformGateCheck):'ok'|'fail'|'skip'{
 if(c.skipped===true)return 'skip'
 if(c.ok===true)return 'ok'
 if(c.ok===false)return /^\s*跳过/.test(String(c.detail??''))?'skip':'fail'
 return 'skip'
}
function checkSummary(r:PlatformCheckResult):string{
 const st=typeof r.status==='string'?r.status:''
 if(st==='unverified'||r.error_kind==='unverified')return `春秋网页${CHUNQIU_UNVERIFIED}`
 if(r.ok===true&&st!=='failed')return '连通性自检通过，自动同步可用'
 const why=r.message||r.error||(Array.isArray(r.missing)&&r.missing.length?`缺失项 ${r.missing.join('、')}`:'未通过')
 return `连通性自检未通过：${clip(String(why),120)}`
}
function stamp(ms?:number|null){
 if(!ms)return '暂无同步'
 const d=new Date(ms),p=(n:number)=>String(n).padStart(2,'0')
 return `${p(d.getMonth()+1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`
}
function sizeText(n:number){
 if(!Number.isFinite(n)||n<=0)return '0 B'
 if(n<1024)return n+' B'
 if(n<1048576)return (n/1024).toFixed(1)+' KiB'
 if(n<1073741824)return (n/1048576).toFixed(2)+' MiB'
 return (n/1073741824).toFixed(2)+' GiB'
}
const kindLabel=(k?:string)=>k==='ctfd'?'CTFd（可验证）':k==='none'?'未启用':k==='chunqiu'?'春秋网页（待实机验证，不可用）':k?k:'未知'
function emitGoto(page:'tools'|'settings',tab:string){
 window.dispatchEvent(new CustomEvent('ccb-goto',{detail:{page,tab}}))
}
const bridgeHint=(msg:string)=>/bridge|交接|not\s*configured|未配置/i.test(msg)?'（请到「比赛工具 → 交接」配置交接目录）':'';


// ---------- 平台连接器（平台网桥 + 平台桥：本机总入口 / XCTF-AD 会话抓取 / 外部 Agent 推送） ----------
// 一个入口完成：平台网址 + 登录信息 → 配置本机平台桥 → 中枢平台连接指向本地桥 → 连接后自动启用蜂群直读 → 同步题目。
const BRIDGE_URL='http://127.0.0.1:17890'
const BRIDGE_TOKEN='ccb-local-bridge'
const BRIDGE_HEADERS:Record<string,string>={'Authorization':'Token '+BRIDGE_TOKEN}
type BridgeStatus={
 ok?:boolean;schema?:string;port?:number;token_configured?:boolean;challenge_count?:number;solved_count?:number;pending_submissions?:number;updated_ms?:number;
 source?:{kind?:string;race_name?:string;last_error?:string|null;last_ok_ms?:number;last_attempt_ms?:number};
 config?:{source?:string;race_url?:string;submit_configured?:boolean;interval_s?:number;has_token?:boolean};
}
type BridgePayload={ok?:boolean;error?:string;count?:number;skipped?:boolean;race_name?:string;result?:{ok?:boolean;count?:number;error?:string;race_name?:string};[key:string]:unknown}
type ConnectorLoginResult={ok?:boolean;opened?:boolean;already?:boolean;focused?:boolean;mode?:string;message?:string;token?:string}
type ConnectorLoginMode='browser'|'session'|'password'|'cookie'
const CONNECTOR_MODES:[ConnectorLoginMode,string][]=[['browser','本机浏览器检测'],['session','手动会话 Token'],['password','账号密码'],['cookie','手动 Cookie 兜底']]
const XCTF_PATH_RE=/\/(?:page\/mg\/ct\/contest\/flag|saas\/contest\/web\/contest\/flag|api\/ct\/web\/jeopardy_race)\//i
const isXctfUrl=(raw:string)=>{
 const v=raw.trim()
 if(!v)return false
 try{return XCTF_PATH_RE.test(new URL(v).pathname)}catch{return XCTF_PATH_RE.test(v)}
}
const extractCookieToken=(raw:string)=>{
 const m=/(?:^|[;\s])cr_jwttoken=([^;\s]+)/i.exec(raw)
 return m?m[1]:raw.trim()
}
async function bridgeGet(path:string):Promise<BridgeStatus>{
 const r=await fetch(BRIDGE_URL+path,{headers:BRIDGE_HEADERS})
 if(!r.ok)throw new Error('HTTP '+r.status)
 return await r.json() as BridgeStatus
}
async function bridgePost(path:string,payload:Record<string,unknown>):Promise<{ok:boolean;status:number;data:BridgePayload}>{
 const r=await fetch(BRIDGE_URL+path,{method:'POST',headers:{...BRIDGE_HEADERS,'Content-Type':'application/json'},body:JSON.stringify(payload??{})})
 let data:BridgePayload={}
 try{const j=await r.json();if(j&&typeof j==='object')data=j as BridgePayload}catch{/* 非 JSON 响应按 HTTP 状态判断 */}
 return {ok:r.ok&&data.ok!==false,status:r.status,data}
}
const tauriReady=()=>{try{return isTauri()}catch{return false}}
const commandMissing=(msg:string)=>/not found|unknown command|does not exist/i.test(msg)
async function connectorPasswordLogin(url:string,username:string,password:string):Promise<{ok:boolean;message?:string;token?:string}>{
 if(!tauriReady())return {ok:false,message:'当前不在 Windows 版 CTF-Astionax中枢 中'}
 try{
  const r=await invoke<ConnectorLoginResult>('connector_password_login',{url,username,password})
  if(!r||typeof r!=='object')return {ok:false,message:'后台未返回登录结果'}
  const ok=r.ok===true
  return {ok,message:typeof r.message==='string'&&r.message?r.message:(ok?'已登录':'登录失败'),token:typeof r.token==='string'&&r.token?r.token:undefined}
 }catch(e){
  const msg=errText(e)
  return {ok:false,message:commandMissing(msg)?'当前版本未提供账号密码登录命令':clip(msg,120)}
 }
}
// 内嵌登录窗口 URL 规范化（后端 connector_login_open 只接受带 http/https 的完整网址）：
// 用户只填域名/路径时补 https（本机地址补 http），空值或非 http(s) 协议直接给出明确提示。
type LoginUrlNorm={url:string;error?:string}
function normalizeLoginUrl(raw:string):LoginUrlNorm{
 const v=raw.trim()
 if(!v)return {url:'',error:'请先填写平台网址（或先保存平台地址），再打开内嵌登录窗口。'}
 if(/^(?:javascript|data|blob|file|mailto|tel):/i.test(v))return {url:'',error:'内嵌登录只支持 http/https 平台网址。'}
 let u=v
 if(u.startsWith('//'))u='https:'+u
 else if(!/^[a-z][a-z0-9+.-]*:\/\//i.test(u)){
  const local=/^(?:localhost|127\.0\.0\.1|\[::1\])(?::\d+)?(?:[/?#]|$)/i.test(u)
  u=(local?'http://':'https://')+u
 }
 let parsed:URL
 try{parsed=new URL(u)}catch{return {url:'',error:'平台网址格式无效：请填写完整网址（例如 https://ctf.example.com）。'}}
 if(parsed.protocol!=='http:'&&parsed.protocol!=='https:')return {url:'',error:'内嵌登录只支持 http/https 平台网址。'}
 const host=parsed.hostname
 const hostOk=!!host&&(host.includes('.')||host==='localhost'||/^\d{1,3}(?:\.\d{1,3}){3}$/.test(host)||host.startsWith('['))
 if(!hostOk)return {url:'',error:'平台网址缺少有效主机名（例如 https://ctf.example.com）。'}
 return {url:parsed.toString()}
}
type ConnectorOpenResult={ok:boolean;message?:string;opened?:boolean;already?:boolean;focused?:boolean}
async function connectorOpenLogin(url:string):Promise<ConnectorOpenResult>{
 if(!tauriReady())return {ok:false,message:'当前不在 Windows 版 CTF-Astionax中枢 中，无法打开内嵌登录窗口'}
 try{
  const r=await invoke<ConnectorLoginResult|null>('connector_login_open',{url})
  if(r&&typeof r==='object'){
   if(r.ok===false)return {ok:false,message:typeof r.message==='string'&&r.message?r.message:'后台返回登录窗口打开失败'}
   return {ok:true,opened:r.opened!==false,already:r.already===true,focused:r.focused===true,message:typeof r.message==='string'&&r.message?r.message:undefined}
  }
  // 现有 Rust 命令返回 Ok(())（无返回值）：视为已打开/已聚焦既有登录窗。
  return {ok:true,opened:true}
 }catch(e){
  const msg=errText(e)
  if(commandMissing(msg))return {ok:false,message:'当前版本未提供内嵌登录命令（connector_login_open），请更新到最新 Windows 版后重试'}
  return {ok:false,message:clip(msg,200)}
 }
}

type ConnectorSessionStatus={has_session?:boolean;token_configured?:boolean;saved_at_ms?:number;account_hint?:string}
async function connectorSessionStatus():Promise<ConnectorSessionStatus>{
 if(!tauriReady())return {}
 try{
  const r=await invoke<ConnectorSessionStatus>('connector_session_status')
  return r&&typeof r==='object'?r:{}
 }catch{return {}}
}

export function PlatformPanel({contest,disabled=false,notify,reload}:PlatformPanelProps){
 const [info,setInfo]=useState<PlatformInfo>()
 const [loadError,setLoadError]=useState('')
 const [loading,setLoading]=useState(false)
 const [busy,setBusy]=useState('')
 const [form,setForm]=useState<FormState>(EMPTY_FORM)
 const [testResult,setTestResult]=useState<PlatformTestResult|null>(null)
 const [testError,setTestError]=useState('')
 const [testNotice,setTestNotice]=useState('')
 const [saveError,setSaveError]=useState('')
 const [saveFailed,setSaveFailed]=useState(false)
 const [warnings,setWarnings]=useState<string[]>([])
 const [envUpdated,setEnvUpdated]=useState(false)
 const [syncError,setSyncError]=useState('')
 const [syncResult,setSyncResult]=useState<PlatformSyncResult|null>(null)
 const [syncErrors,setSyncErrors]=useState<Record<string,string>>({})
 const [elapsed,setElapsed]=useState(0)
 const [filter,setFilter]=useState<FilterKey>('all')
 const [query,setQuery]=useState('')
 const [dispatchStates,setDispatchStates]=useState<Record<string,DispatchRowState>>({})
 const [dispatchSummary,setDispatchSummary]=useState('')
 const [needBridge,setNeedBridge]=useState(false)
 const [pstatus,setPstatus]=useState<PlatformStatus|null>(null)
 const [checkResult,setCheckResult]=useState<PlatformCheckResult|null>(null)
 const [checkError,setCheckError]=useState('')
 const [connUrl,setConnUrl]=useState('')
 const [loginMode,setLoginMode]=useState<ConnectorLoginMode>('browser')
 const [connCred,setConnCred]=useState('')
 const [connUser,setConnUser]=useState('')
 const [connPass,setConnPass]=useState('')
 const [connBusy,setConnBusy]=useState('')
 const [connMsg,setConnMsg]=useState('')
 const [connTone,setConnTone]=useState<''|'ok'|'warn'|'fail'>('')
 const [loginState,setLoginState]=useState<{phase:'idle'|'opening'|'opened'|'failed';message:string;url?:string}>({phase:'idle',message:''})
 const [bridge,setBridge]=useState<BridgeStatus|null>(null)
 const [bridgeErr,setBridgeErr]=useState('')
 const [bridgeBusy,setBridgeBusy]=useState('')
 const [advOpen,setAdvOpen]=useState<boolean|null>(null)
 const alive=useRef(true)
 const dirty=useRef(false)
 const inflight=useRef(false)
 const statusInflight=useRef(false)
 const revRef=useRef<number|null>(null)
 const lastOkRef=useRef<number|null>(null)
 const autoCheckRef=useRef('')
 const connPrefill=useRef(false)
 const loadedContestRef=useRef('')
 const lock=useRef('')
 const loginWatch=useRef(0)
 const contestId=contest?.id??''

 const applyConfig=useCallback((c:PlatformConfig|null|undefined)=>{
  if(dirty.current)return
  const modeRaw=typeof c?.kind_mode==='string'?c.kind_mode:''
  const rawKind=typeof c?.kind==='string'?c.kind:'none'
  const kindChoice:FormKind=modeRaw==='auto'?'auto':rawKind==='chunqiu'?'chunqiu':'ctfd'
  const baseUrl=typeof c?.base_url==='string'?c.base_url:''
  const contestUrl=typeof c?.contest_url==='string'?c.contest_url:''
  const contestKey=typeof c?.contest_key==='string'?c.contest_key:''
  const rawMs=Number(c?.sync_interval_ms)
  setForm({
   kind:kindChoice,
   base_url:kindChoice==='chunqiu'?(contestUrl||baseUrl||''):(baseUrl||contestUrl||(kindChoice==='auto'?contestKey:'')||''),
   contest_link:kindChoice==='chunqiu'?(contestUrl||(rawKind==='chunqiu'&&baseUrl?baseUrl:'')||contestKey||''):'',
   token:'',
   clear_token:false,
   auto_sync:!!c?.auto_sync,
   sync_interval_s:String(rawMs>0?clampIntervalS(rawMs/1000):2),
  })
 },[])

 const loadInfo=useCallback(async(silent=false)=>{
  if(inflight.current)return
  inflight.current=true
  if(!silent)setLoading(true)
  try{
   const v=await api<PlatformInfo>('platform-info',JSON.stringify({contest:contestId}))
   if(!alive.current)return
   if(!v||typeof v!=='object')throw new Error('后台未返回平台信息')
   if(v.ok===false)throw new Error(v.error||v.message||'平台状态读取失败')
   if(loadedContestRef.current!==contestId){loadedContestRef.current=contestId;dirty.current=false}
   setInfo(v)
   setLoadError('')
   applyConfig(v.config??null)
  }catch(e){
   if(alive.current)setLoadError(errText(e))
  }finally{
   inflight.current=false
   if(alive.current)setLoading(false)
  }
 },[applyConfig,contestId])

 useEffect(()=>{
  alive.current=true
  return()=>{alive.current=false}
 },[])

 useEffect(()=>{
  loadedContestRef.current=''
  revRef.current=null
  lastOkRef.current=null
  connPrefill.current=false
  setConnUrl('')
  setConnCred('')
  setConnMsg('')
  setConnTone('')
  setLoginState({phase:'idle',message:''})
  setPstatus(null)
  setCheckResult(null)
  setCheckError('')
  setSaveFailed(false)
 },[contestId])

 useEffect(()=>{void loadInfo()},[loadInfo])

 // 初始不主动请求本地桥（避免未启动时刷错误）；用户点击按钮后才连接并在已连接时每 4 秒刷新状态。
 const loadBridge=useCallback(async()=>{
  try{
   const v=await bridgeGet('/api/bridge/status')
   setBridge(v);setBridgeErr('')
   const raceUrl=typeof v.config?.race_url==='string'?v.config.race_url:''
   if(raceUrl)setConnUrl(prev=>prev||raceUrl)
  }catch(e){
   setBridgeErr(e instanceof Error?e.message:'平台桥未启动')
  }
 },[])
 const bridgeUp=!!bridge
 useEffect(()=>{
  // 真机启动时桥进程可能比 WebView 晚 1–3 秒：仅在 Tauri 内做两次延迟探测，避免界面初始显示“未检测”。
  if(bridgeUp||!isTauri||navigator.webdriver)return
  const t1=window.setTimeout(()=>{void loadBridge()},2500)
  const t2=window.setTimeout(()=>{void loadBridge()},6000)
  return()=>{window.clearTimeout(t1);window.clearTimeout(t2)}
 },[bridgeUp,loadBridge])
 useEffect(()=>{
  if(!bridgeUp)return
  const timer=window.setInterval(()=>{void loadBridge()},4000)
  return()=>window.clearInterval(timer)
 },[bridgeUp,loadBridge])

 useEffect(()=>{
  if(connPrefill.current||!info)return
  connPrefill.current=true
  const saved=typeof info.config?.base_url==='string'?info.config.base_url.trim():''
  if(saved&&saved!==BRIDGE_URL)setConnUrl(saved)
 },[info])

 useEffect(()=>{
  if(busy!=='sync')return
  const timer=setInterval(()=>setElapsed(v=>v+1),1000)
  return()=>clearInterval(timer)
 },[busy])

 const syncReload=async():Promise<string|null>=>{
  try{await reload?.();return null}catch(e){return errText(e)}
 }

 const cfg=info?.config&&typeof info.config==='object'?info.config:null
 const kind=typeof cfg?.kind==='string'?cfg.kind:'none'
 const liveKind=typeof pstatus?.kind==='string'&&pstatus.kind?pstatus.kind:kind
 const kindMode=typeof pstatus?.kind_mode==='string'&&pstatus.kind_mode?pstatus.kind_mode:(typeof cfg?.kind_mode==='string'?cfg.kind_mode:'')
 const configured=liveKind==='ctfd'||liveKind==='chunqiu'||(liveKind!=='none'&&!!cfg?.base_url)||pstatus?.configured===true
 const hasToken=!!(cfg?.has_token??cfg?.token_saved??pstatus?.has_token??info?.has_token)
 const tokenState=typeof pstatus?.token_state==='string'&&pstatus.token_state?pstatus.token_state:(typeof cfg?.token_state==='string'&&cfg.token_state?cfg.token_state:(hasToken?'saved':'missing'))
 const hasTokenSaved=hasToken||tokenState==='saved'||tokenState==='expired'
 const tokenLabel=tokenState==='saved'?'已保存（不回显）':tokenState==='expired'?'已过期，请重新保存':'未保存'
 const unverified=!!(pstatus?.unverified??cfg?.unverified)||liveKind==='chunqiu'||(typeof cfg?.kind==='string'&&cfg.kind==='chunqiu')
 const paused=!!(pstatus?.paused??cfg?.paused)
 const gate=pickGate(pstatus,checkResult,cfg)
 const health=(pstatus?.health&&typeof pstatus.health==='object'?pstatus.health:null)??(cfg?.health&&typeof cfg.health==='object'?cfg.health:null)
 const gateView=deriveGateView({
  status:typeof pstatus?.status==='string'?pstatus.status:'',
  statusLabel:typeof pstatus?.status_label==='string'?pstatus.status_label:'',
  kind:liveKind,configured,paused,unverified,gate,saveFailed,
 })
 const tone=gateView.tone
 const gateChecks=gate?.checks
 const checkChecks=checkResult?.checks
 const checks:PlatformGateCheck[]=Array.isArray(gateChecks)?gateChecks:(Array.isArray(checkChecks)?checkChecks:[])
 const gateMissing=gate?.missing
 const checkMissing=checkResult?.missing
 const missingRaw=Array.isArray(gateMissing)?gateMissing:(Array.isArray(checkMissing)?checkMissing:[])
 const missingLabels=missingRaw.map(id=>{
  const hit=checks.find(c=>String(c.id??'')===String(id))
  return String(hit?.label||CHECK_LABELS[String(id)]||id)
 })
 const fixes:string[]=[]
 for(const c of checks){
  const st=gateCheckState(c)
  if(st==='fail'||(st==='skip'&&c.required===true)){
   const hint=FIX_HINTS[String(c.id??'')]
   if(hint&&!fixes.includes(hint))fixes.push(hint)
  }
 }
 if(missingLabels.length&&!fixes.length)fixes.push('按缺失项补齐配置后重新保存并重试自检。')
 const lastOkMs=Number(pstatus?.last_ok_ms??health?.last_ok_ms??0)||null
 const checkedMs=Number(gate?.checked_ms??pstatus?.last_check_ms??checkResult?.checked_ms??0)||0
 const consecutiveFailures=Number(health?.consecutive_failures??0)||0
 const lastErrRaw=health?(health.last_error??(gate?.status==='failed'?gate?.message??'':'')):(pstatus?.last_error??cfg?.last_error??(gate?.status==='failed'?gate?.message??'':''))
 const lastErr=String(lastErrRaw??'').trim()
 const pauseReason=String(cfg?.pause_reason??'').trim()
 const unavailableDetail=clip(pauseReason||(lastErr||''),160)
 const showGate=!!info&&(configured||!!checkResult||liveKind==='chunqiu'||pstatus?.configured===true||(!!gate&&gate.status!=='unchecked'))
 const swarmDirect=!!cfg?.swarm_direct||envUpdated
 const tasks=Array.isArray(info?.tasks)?info.tasks:[]
 const syncErrList=Array.isArray(syncResult?.errors)?syncResult.errors:[]
 const syncIntervalMs=Number(pstatus?.sync_interval_ms??cfg?.sync_interval_ms??0)||2000
 const lastSyncMs=cfg?.last_sync_ms??pstatus?.last_sync_ms??info?.last_run?.finished_ms??info?.last_run?.at_ms??null
 const autoPoll=!disabled&&!!contestId&&(!!cfg?.auto_sync||!!pstatus?.auto_sync||info?.sync_running===true||info?.last_run?.running===true)
 const showData=tasks.length>0||(configured&&!unverified&&liveKind!=='chunqiu')
 const locked=disabled||!!busy
 const busyKey=(key:string)=>busy===key

 const pollStatus=useCallback(async(force=false)=>{
  if(!contestId)return
  if(statusInflight.current)return
  if(!force&&typeof document!=='undefined'&&document.visibilityState==='hidden')return
  statusInflight.current=true
  try{
   const s=await api<PlatformStatus>('platform-status',JSON.stringify({contest:contestId}))
   if(!alive.current||!s||typeof s!=='object'||s.ok===false)return
   setPstatus(s)
   const rev=typeof s.revision==='number'?s.revision:null
   const lok=typeof s.last_ok_ms==='number'?s.last_ok_ms:(typeof s.health?.last_ok_ms==='number'?s.health.last_ok_ms:null)
   const prevRev=revRef.current
   const prevOk=lastOkRef.current
   if(rev!==null)revRef.current=rev
   if(lok!==null)lastOkRef.current=lok
   const revChanged=prevRev!==null&&rev!==null&&rev!==prevRev
   const okChanged=prevOk!==null&&lok!==null&&lok!==prevOk
   if(revChanged||okChanged)void loadInfo(true)
  }catch{
   // 轻量状态轮询失败不打断界面
  }finally{
   statusInflight.current=false
  }
 },[contestId,loadInfo])

 useEffect(()=>{
  if(disabled||!autoPoll||!contestId)return
  const timer=setInterval(()=>{void pollStatus()},3000)
  return()=>clearInterval(timer)
 },[disabled,autoPoll,contestId,pollStatus])

 useEffect(()=>{
  if(disabled)return
  const refresh=()=>{
   if(typeof document!=='undefined'&&document.visibilityState==='hidden')return
   void loadInfo(true)
   void pollStatus(true)
  }
  const onVis=()=>{if(document.visibilityState==='visible')refresh()}
  window.addEventListener('focus',refresh)
  document.addEventListener('visibilitychange',onVis)
  return()=>{
   window.removeEventListener('focus',refresh)
   document.removeEventListener('visibilitychange',onVis)
  }
 },[disabled,loadInfo,pollStatus])

 async function manualRefresh(){
  if(disabled)return
  void loadInfo()
  void pollStatus(true)
  if(contestId&&configured&&liveKind==='ctfd'&&!paused&&!unverified&&gate?.status==='ok'){
   try{
    await api('platform-refresh',JSON.stringify({contest:contestId}))
    void loadInfo(true)
    void pollStatus(true)
   }catch{
    // 轻量刷新失败不影响状态读取
   }
  }
 }

 function patchForm(patch:Partial<FormState>){
  dirty.current=true
  setForm(f=>({...f,...patch}))
 }

 const formEffKind:'ctfd'|'chunqiu'=form.kind==='ctfd'?'ctfd':form.kind==='chunqiu'?'chunqiu':detectAutoKind(form.base_url)
 const formKindLabel=form.kind==='auto'?`自动识别 → ${formEffKind==='chunqiu'?'春秋网页（待实机验证，不可用）':'CTFd（可验证）'}`:kindLabel(form.kind)

 async function testConnection(){
  if(lock.current||disabled)return
  setTestError('');setTestNotice('')
  if(form.kind==='chunqiu'||formEffKind==='chunqiu'){
   setTestResult(null)
   const msg=`春秋网页${CHUNQIU_UNVERIFIED}；不做真实网络测试。`
   setTestNotice(msg)
   notify(msg)
   return
  }
  const base=form.base_url.trim()
  const tok=form.token.trim()
  if(!base&&!configured){setTestError('请先填写平台地址。');return}
  lock.current='test';setBusy('test');setTestResult(null)
  const payload:Record<string,unknown>={}
  if(base)payload.base_url=base
  if(tok&&!form.clear_token)payload.token=tok
  if(contestId)payload.contest=contestId
  try{
   const v=await api<PlatformTestResult>('platform-test',JSON.stringify(payload))
   if(!v||typeof v!=='object')throw new Error('后台未返回测试结果')
   setTestResult(v)
   if(v.ok)notify(`连接成功：读取到 ${v.challenge_count??0} 题（${v.elapsed_ms??0} ms）。`)
   else notify(`连接失败：${v.message||v.error||'未知原因'}`)
  }catch(e){
   const msg=errText(e)
   setTestError(`测试连接失败：${msg}`)
   notify(`测试连接失败：${msg}`)
  }finally{
   lock.current='';setBusy('')
  }
 }

 async function runCheck(cid:string):Promise<PlatformCheckResult|null>{
  try{
   const r=await api<PlatformCheckResult>('platform-check',JSON.stringify({contest:cid}))
   if(!r||typeof r!=='object')throw new Error('后台未返回自检结果')
   setCheckResult(r)
   setCheckError('')
   return r
  }catch(e){
   setCheckError(errText(e))
   return null
  }
 }

 async function retryCheck(){
  if(lock.current||disabled)return
  const cid=contestId
  if(!cid){setCheckError('请先在顶部选择当前赛事，再执行连通性自检。');notify('请先选择当前赛事。');return}
  lock.current='check';setBusy('check');setCheckError('');setSaveFailed(false)
  try{
   const cr=await runCheck(cid)
   await loadInfo(true)
   await pollStatus(true)
   if(cr)notify(`连通性自检：${checkSummary(cr)}。`)
   else notify('连通性自检请求失败。')
  }finally{
   lock.current='';setBusy('')
  }
 }

 // 旧版配置迁移/页面启动后若连通性门禁仍是“待自检”，自动执行一次自检（仅在真机执行；失败不循环）。
 useEffect(()=>{
  if(navigator.webdriver||disabled||!contestId||!configured||liveKind!=='ctfd'||unverified||saveFailed||busy||lock.current)return
  if(!info||dirty.current)return
  const gateSt=typeof gate?.status==='string'?gate.status:''
  const statusSt=typeof pstatus?.status==='string'?pstatus.status:''
  if(gateSt!=='unchecked'&&statusSt!=='unchecked')return
  const key=`${contestId}:${pstatus?.revision??0}:${gate?.checked_ms??0}:${gate?.message??''}`
  if(autoCheckRef.current===key)return
  autoCheckRef.current=key
  void retryCheck()
 },[disabled,contestId,configured,liveKind,unverified,saveFailed,busy,info,pstatus,gate])

 type SaveOutcome={ok:boolean;error?:string;check?:PlatformCheckResult|null;swarm?:boolean}
 async function saveConfig(override?:FormState):Promise<SaveOutcome>{
  if(lock.current||disabled)return {ok:false,error:'正在处理中，请稍候'}
  setSaveError('');setWarnings([]);setEnvUpdated(false);setCheckError('')
  const built=buildSavePayload(override??form,contestId)
  if(built.error||!built.payload){
   const msg=built.error||'平台配置校验失败'
   setSaveFailed(true);setSaveError(msg)
   notify(`平台配置保存失败：${msg}`)
   return {ok:false,error:msg}
  }
  const payload=built.payload
  lock.current='save';setBusy('save');setSaveFailed(false);setCheckResult(null)
  try{
   const v=await api<PlatformSaveResult>('platform-save',JSON.stringify(payload))
   if(!v||typeof v!=='object')throw new Error('后台未返回保存结果')
   if(v.ok===false){
    const reason=v.error||v.message||'后台返回失败'
    setSaveFailed(true)
    setSaveError(`保存失败：${reason}`)
    if(Array.isArray(v.warnings))setWarnings(v.warnings.filter((x):x is string=>typeof x==='string'))
    notify(`平台配置保存失败：${reason}`)
    return {ok:false,error:reason}
   }
   const ws=Array.isArray(v.warnings)?v.warnings.filter((x):x is string=>typeof x==='string'):[]
   setWarnings(ws);setEnvUpdated(!!v.swarm_env_updated)
   dirty.current=false
    setForm(f=>({...f,token:'',clear_token:false}))
    setConnCred('')
    if(v.config)setInfo(prev=>prev?{...prev,config:v.config}:prev)
   await loadInfo(true)
   let checkMsg=''
   let cr:PlatformCheckResult|null=null
   if(contestId){
    setBusy('check')
    cr=await runCheck(contestId)
    checkMsg=cr?`；${checkSummary(cr)}`:'；连通性自检请求失败'
    await loadInfo(true)
    await pollStatus(true)
   }
   const reloadErr=await syncReload()
   const wroteEnv=!!v.swarm_env_updated||v.config?.swarm_direct===true||swarmDirect
   const savedKind=typeof v.config?.kind==='string'?v.config.kind:(override??form).kind
   const isChunqiu=savedKind==='chunqiu'
   const directText=isChunqiu
    ?'，蜂群直读（随连接自动启用）：未写入（春秋网页仅保存绑定）'
    :wroteEnv?'（连接后自动启用蜂群直读：已写入）':(v.config?.swarm_direct===false?'（连接后自动启用蜂群直读：未写入，请检查蜂群安装目录）':'')
   notify(`平台配置已保存${directText}${ws.length?`（有 ${ws.length} 条提示）`:''}${checkMsg}${reloadErr?`（档案刷新失败：${reloadErr}）`:''}。`)
   return {ok:true,check:cr,swarm:wroteEnv}
  }catch(e){
   const msg=errText(e)
   setSaveFailed(true)
   setSaveError(`保存失败：${msg}`)
   notify(`平台配置保存失败：${msg}`)
   return {ok:false,error:msg}
  }finally{
   lock.current='';setBusy('')
  }
 }

 async function syncCore(opts:{confirmFirst:boolean;skipPrecheck?:boolean}):Promise<{ok:boolean;message?:string;fetched?:number}>{
  if(lock.current||disabled)return {ok:false,message:'正在处理中，请稍候'}
  if(!opts.skipPrecheck){
   if(!configured){setSyncError('尚未配置平台：请先在上方填写平台地址与 API Token（或春秋绑定）并保存。');notify('尚未配置平台，请先保存平台绑定。');return {ok:false,message:'尚未配置平台'}}
   if(unverified||liveKind==='chunqiu'||paused||gate?.status==='failed'){
    const msg='平台未连通或自检未通过，自动同步与提交已暂停；请先完成连通性自检（重试自检）。'
    setSyncError(msg);notify(msg);return {ok:false,message:'平台未连通或自检未通过'}
   }
  }
  if(opts.confirmFirst&&!window.confirm('将从平台读取全部题目，并把全部附件下载到本机档案（可能耗时较久，附件较多时请耐心等待）。继续？'))return {ok:false,message:'已取消'}
  lock.current='sync';setBusy('sync');setSyncError('');setSyncResult(null);setSyncErrors({});setElapsed(0)
  try{
   const v=await api<PlatformSyncResult>('platform-sync',JSON.stringify({contest:contestId,include_files:true,mark_solved:true}))
   if(!v||typeof v!=='object')throw new Error('后台未返回同步结果')
   const errList=Array.isArray(v.errors)?v.errors:[]
   const map:Record<string,string>={}
   for(const e of errList)if(e&&e.id!=null)map[String(e.id)]=e.error?String(e.error):'未知错误'
   setSyncErrors(map);setSyncResult(v)
   const summary=`平台同步${v.ok===false?'未完全成功':'完成'}：读取 ${v.fetched??0} 题 · 新增 ${v.created??0} · 更新 ${v.updated??0} · 下载附件 ${v.files_downloaded??0}（跳过 ${v.files_skipped??0}，共 ${sizeText(v.bytes??0)}） · 已解 ${v.solved??0}${errList.length?` · 错误 ${errList.length} 项`:''}`
   await loadInfo(true)
   await pollStatus(true)
   const reloadErr=await syncReload()
   notify(`${summary}${reloadErr?`（档案刷新失败：${reloadErr}）`:''}。`)
   return {ok:v.ok!==false,fetched:v.fetched??0,message:summary}
  }catch(e){
   const msg=errText(e)
   setSyncError(`平台同步失败：${msg}`)
   notify(`平台同步失败：${msg}`)
   return {ok:false,message:msg}
  }finally{
   lock.current='';setBusy('')
  }
 }

 async function syncAll(){await syncCore({confirmFirst:true})}

 const errOf=(t:PlatformTaskRow):string=>{
  if(t.error)return String(t.error)
  if(syncErrors[t.task])return syncErrors[t.task]
  if(t.external_id!=null&&syncErrors[String(t.external_id)])return syncErrors[String(t.external_id)]
  return ''
 }
 const solvedCount=tasks.filter(t=>!!t.solved).length
 const errorCount=tasks.filter(t=>!!errOf(t)).length
 const filterCounts:Record<FilterKey,number>={all:tasks.length,unsolved:tasks.length-solvedCount,solved:solvedCount,error:errorCount}
 const q=query.trim().toLowerCase()
 const visible=tasks.filter(t=>{
  if(filter==='solved'&&!t.solved)return false
  if(filter==='unsolved'&&t.solved)return false
  if(filter==='error'&&!errOf(t))return false
  if(!q)return true
  return [t.external_id??'',t.task??'',t.title??'',t.category??''].join(' ').toLowerCase().includes(q)
 })
 const counts=info?.counts??{}
 const totalChallenges=typeof counts.challenges==='number'?counts.challenges:tasks.length
 const solvedPlatform=typeof counts.solved==='number'?counts.solved:solvedCount
 const archivedFiles=typeof counts.files==='number'?counts.files:tasks.reduce((n,t)=>n+(Number(t.file_count)||0),0)
 const archivedBytes=typeof counts.bytes==='number'?counts.bytes:0

 function describeOk(r:PlatformDispatchItem){
  const parts:string[]=['已交给 BTFLy']
  const h=asText(r.handoff)
  if(h)parts.push('交接单 '+clip(h,40))
  if(asText(r.outbox))parts.push('交接目录已写入')
  return parts.join(' · ')
 }

 async function dispatchOne(t:PlatformTaskRow){
  if(lock.current||disabled)return
  const cid=contest?.id
  if(!cid){setDispatchSummary('请先在顶部选择当前赛事，再派发到 BTFLy。');notify('请先选择当前赛事。');return}
  const key=t.task
  lock.current='dispatch';setBusy('dispatch')
  setNeedBridge(false)
  setDispatchStates(s=>({...s,[key]:{state:'running',text:'正在派发给 BTFLy…'}}))
  let message=''
  try{
   const v=await api<PlatformDispatchResult>('platform-dispatch-btfly',JSON.stringify({contest:cid,task:t.task,reason:'manual'}))
   if(!v||typeof v!=='object')throw new Error('后台未返回派发结果')
   const list=Array.isArray(v.results)?v.results:[]
   const r=list.find(x=>x&&x.task===t.task)??list[0]
   const ok=v.ok!==false&&(r?r.ok!==false:true)
   if(ok){
    const text=r?describeOk(r):'已交给 BTFLy'
    setDispatchStates(s=>({...s,[key]:{state:'ok',text}}))
    setDispatchSummary(`已派发 ${t.task} 到 BTFLy。`)
    message=`已派发 ${t.task} 到 BTFLy。`
   }else{
    const raw=(r?.error||v.error||v.message||'后台未返回成功结果').toString()
    const hint=bridgeHint(raw)
    if(hint)setNeedBridge(true)
    setDispatchStates(s=>({...s,[key]:{state:'fail',text:`派发失败：${raw}${hint}`}}))
    setDispatchSummary(`${t.task} 派发失败：${raw}`)
    message=`派发 ${t.task} 失败：${raw}`
   }
  }catch(e){
   const raw=errText(e)
   const hint=bridgeHint(raw)
   if(hint)setNeedBridge(true)
   setDispatchStates(s=>({...s,[key]:{state:'fail',text:`派发失败：${raw}${hint}`}}))
   setDispatchSummary(`${t.task} 派发失败：${raw}`)
   message=`派发 ${t.task} 失败：${raw}`
  }finally{
   lock.current='';setBusy('')
  }
  notify(message)
 }

 async function dispatchAll(){
  if(lock.current||disabled)return
  const cid=contest?.id
  if(!cid){setDispatchSummary('请先在顶部选择当前赛事，再派发到 BTFLy。');notify('请先选择当前赛事。');return}
  if(!tasks.length){notify('当前没有可派发的题目，请先同步平台题目。');return}
  if(!window.confirm(`将把全部 ${tasks.length} 道已归档题目交给 BTFLy 处理（仅派发题目，不改变蜂群状态，也不影响蜂群协调器）。继续？`))return
  lock.current='dispatch-all';setBusy('dispatch-all');setNeedBridge(false)
  const running:Record<string,DispatchRowState>={}
  for(const t of tasks)running[t.task]={state:'running',text:'正在派发…'}
  setDispatchStates(s=>({...s,...running}))
  let message=''
  try{
   const v=await api<PlatformDispatchResult>('platform-dispatch-btfly',JSON.stringify({contest:cid,all:true,reason:'manual'}))
   if(!v||typeof v!=='object')throw new Error('后台未返回派发结果')
   const list=Array.isArray(v.results)?v.results:[]
   const byTask=new Map<string,PlatformDispatchItem>()
   for(const r of list)if(r&&r.task)byTask.set(r.task,r)
   const genericOk=v.ok===true&&list.length===0
   const next:Record<string,DispatchRowState>={}
   let okCount=0,failCount=0,firstErr='',bridge=false
   for(const t of tasks){
    const r=byTask.get(t.task)
    let ok:boolean
    let text:string
    if(r){
     ok=v.ok!==false&&r.ok!==false
     if(ok){okCount++;text=describeOk(r)}
     else{
      const raw=(r.error||v.error||v.message||'后台返回失败').toString()
      failCount++
      if(!firstErr)firstErr=raw
      const hint=bridgeHint(raw)
      if(hint)bridge=true
      text=`派发失败：${raw}${hint}`
     }
    }else if(genericOk){
     ok=true;okCount++;text='已提交派发（后台未返回逐题详情）'
    }else{
     ok=false;failCount++
     if(!firstErr)firstErr='后台未返回该题结果'
     text='派发失败：后台未返回该题结果'
    }
    next[t.task]={state:ok?'ok':'fail',text}
   }
   setDispatchStates(s=>({...s,...next}))
   setNeedBridge(bridge)
   if(failCount===0)message=`已派发 ${okCount} 题到 BTFLy。`
   else if(okCount>0)message=`已派发 ${okCount} 题到 BTFLy，${failCount} 题失败（例如：${clip(firstErr,80)}）。`
   else message=`全部派发失败：${clip(firstErr||'后台返回失败',100)}`
   setDispatchSummary(message)
  }catch(e){
   const raw=errText(e)
   const hint=bridgeHint(raw)
   setNeedBridge(!!hint)
   const next:Record<string,DispatchRowState>={}
   for(const t of tasks)next[t.task]={state:'fail',text:`派发失败：${raw}${hint}`}
   setDispatchStates(s=>({...s,...next}))
   message=`全部派发失败：${raw}`
   setDispatchSummary(message)
  }finally{
   lock.current='';setBusy('')
  }
  notify(message)
 }

 const formLocked=disabled||busyKey('save')
 const advExpanded=advOpen??false
 const advExpandedRef=useRef(advExpanded);advExpandedRef.current=advExpanded
 const onAdvToggle=(e:SyntheticEvent<HTMLDetailsElement>)=>{const el=e.currentTarget;if(el.open!==advExpandedRef.current)setAdvOpen(el.open)}

 // ---------- 平台连接器：网址/登录 → 本地桥配置 → 中枢平台连接指向本地桥 → 连接后自动启用蜂群直读 → 同步题目 ----------
 const connUrlTrim=connUrl.trim()
 // 内嵌登录与浏览器检测共用的目标 URL：优先用户填写的平台网址，其次已保存的平台地址，再次平台桥上次使用的比赛地址。
 const connSavedUrl=(()=>{
  const base=typeof cfg?.base_url==='string'?cfg.base_url.trim():''
  if(base&&base!==BRIDGE_URL)return base
  const cu=typeof cfg?.contest_url==='string'?cfg.contest_url.trim():''
  return cu
 })()
 const connBridgeRaceUrl=typeof bridge?.config?.race_url==='string'?bridge.config.race_url.trim():''
 const connLoginRaw=connUrlTrim||connSavedUrl||connBridgeRaceUrl
 const connLoginSource=connUrlTrim?'':connSavedUrl?'已保存的平台地址':connBridgeRaceUrl?'平台桥上次使用的比赛地址':''
 const connLoginNorm=normalizeLoginUrl(connLoginRaw)
 const connLoginOpened=loginState.phase==='opened'
 const connXctf=isXctfUrl(connLoginRaw)
 const connKindLabel=connXctf?'XCTF/AD':'CTFd/通用'
 const connBridgeCount=typeof bridge?.challenge_count==='number'?bridge.challenge_count:null
 const connBridgeLastOk=Number(bridge?.source?.last_ok_ms??0)||null
 const connBridgeErr=String(bridge?.source?.last_error??'').trim()||bridgeErr
 const pointingBridge=typeof cfg?.base_url==='string'&&cfg.base_url.trim()===BRIDGE_URL
 const connRunLocked=disabled||!!connBusy||!!bridgeBusy
 const connBtnLocked=connRunLocked||locked

 function connNote(tone:''|'ok'|'warn'|'fail',text:string){setConnTone(tone);setConnMsg(text)}

 async function detectBrowserSession(){
  if(connRunLocked||lock.current)return
  if(!connLoginNorm.url){connNote('warn',connLoginNorm.error||'请先填写平台网址。');return}
  const url=connLoginNorm.url
  setBridgeBusy('detect');setConnMsg('')
  try{
   const r=await fetch(BRIDGE_URL+'/api/bridge/browser-session',{method:'POST',headers:{...BRIDGE_HEADERS,'Content-Type':'application/json'},body:JSON.stringify({url})})
   let v:BridgePayload={}
   try{const j=await r.json();if(j&&typeof j==='object')v=j as BridgePayload}catch{/* 非 JSON 响应按 HTTP 状态判断 */}
   if(r.status===404||!r.ok||v.ok===false){
    connNote('warn','未检测到本机浏览器会话：请点「内嵌登录…」在独立窗口登录平台，或改用「手动会话 Token」/「手动 Cookie」。')
    return
   }
   connNote('ok','已检测到本机浏览器会话；点「连接并同步」即可写入本地桥并保存中枢平台连接。')
   void loadBridge()
  }catch{
   connNote('warn','未检测到本机浏览器会话：可点「内嵌登录…」在独立窗口登录，或改用「手动会话 Token」/「手动 Cookie」（若平台桥未启动，请先启动：04-Setup\\bridge\\启动平台桥.cmd）。')
  }finally{
   setBridgeBusy('')
  }
 }

 // 内嵌登录完成后自动检测新会话 → 写入平台桥 → 连接并同步（无需手动点检测）
 function watchLoginSession(url:string,baseline:number){
  const gen=++loginWatch.current
  void (async()=>{
   for(let i=0;i<150;i++){
    await new Promise(res=>setTimeout(res,2000))
    if(gen!==loginWatch.current||!alive.current)return
    try{
     const st=await connectorSessionStatus()
     if(!st.has_session||st.token_configured===false)continue
     if((st.saved_at_ms??0)<=baseline)continue
     setBridgeBusy('detect')
     const res=await bridgePost('/api/bridge/browser-session',{url})
     setBridgeBusy('')
     if(!res.ok)continue
     setLoginState({phase:'idle',message:''})
     connNote('ok','已自动检测到平台登录会话并写入平台桥，正在连接并同步…')
     void loadBridge()
     await connectAndSync(url)
     return
    }catch{setBridgeBusy('')}
   }
   if(gen===loginWatch.current&&alive.current&&loginState.phase==='opened')
    connNote('warn','暂未检测到新的登录会话：完成登录（含验证码/扫码）后会自动连接；也可手动点「检测本机浏览器」或「连接并同步」。')
  })()
 }

 async function openLoginWindow(){
  if(connRunLocked)return
  const norm=connLoginNorm
  if(!norm.url){
   const msg=norm.error||'请先填写平台网址。'
   setLoginState({phase:'failed',message:msg})
   connNote('warn',msg)
   return
  }
  const url=norm.url
  setBridgeBusy('login');setConnMsg('')
  setLoginState({phase:'opening',message:`正在打开内嵌登录窗口：${url}`,url})
  let sessionBaseline=0
  try{sessionBaseline=Number((await connectorSessionStatus()).saved_at_ms)||0}catch{/* ignore */}
  try{
   const r=await connectorOpenLogin(url)
   if(!alive.current)return
   if(r.ok){
    const src=connLoginSource?`（来源：${connLoginSource}）`:''
    const reused=r.already||r.focused
    setLoginState({phase:'opened',message:`${reused?'已聚焦先前的内嵌登录窗口':'已打开内嵌登录窗口'}：${url}${src}`,url})
    watchLoginSession(url,sessionBaseline)
    connNote('ok',reused
     ?'已聚焦内嵌登录窗口：在该窗口完成登录（含验证码/扫码/两步验证）后回到这里点「检测本机浏览器」或「连接并同步」；会话由本机自动记录，无需复制 Cookie 到聊天或粘贴到输入框。'
     :'已打开内嵌登录窗口：在该窗口完成登录（含验证码/扫码/两步验证）后回到这里点「检测本机浏览器」或「连接并同步」；会话由本机自动记录，无需复制 Cookie 到聊天或粘贴到输入框。')
   }else{
    const reason=r.message||'未知原因'
    setLoginState({phase:'failed',message:`内嵌登录打开失败：${reason}。可改用「手动会话 Token」或「手动 Cookie」粘贴凭据；若提示命令缺失，请更新 Windows 版后重试。`,url})
    connNote('warn',`内嵌登录打开失败：${reason}。可改用「手动会话 Token」或「手动 Cookie」粘贴凭据。`)
   }
  }catch(e){
   const reason=errText(e)
   setLoginState({phase:'failed',message:`内嵌登录打开失败：${reason}。可改用「手动会话 Token」或「手动 Cookie」粘贴凭据。`,url})
   connNote('warn',`内嵌登录打开失败：${reason}。可改用「手动会话 Token」或「手动 Cookie」粘贴凭据。`)
  }finally{
   if(alive.current)setBridgeBusy('')
  }
 }

 async function refreshUpstream(){
  if(connRunLocked)return
  setBridgeBusy('refresh');setConnMsg('')
  try{
   const res=await bridgePost('/api/bridge/refresh',{})
   const d=res.data
   if(!res.ok)connNote('warn',`上游刷新失败：${d.error||d.result?.error||('HTTP '+res.status)}`)
   else if(d.skipped)connNote('warn','上游刷新尚未到间隔，已跳过（保留上次结果）。')
   else{
    connNote('ok',`已刷新上游：${d.count??d.result?.count??0} 题`)
    notify('平台桥已刷新')
   }
   void loadBridge()
  }catch(e){
   connNote('warn','无法连接平台桥（可能未启动）：'+(e instanceof Error?e.message:String(e)))
  }finally{
   setBridgeBusy('')
  }
 }

 async function connectAndSync(overrideUrl?:string){
  if(connBtnLocked||lock.current)return
  const url=(overrideUrl??connUrl).trim()
  setConnMsg('')
  if(!url){connNote('fail','请先填写平台网址：XCTF/AD 比赛页面或 CTFd 地址（http:// 或 https:// 开头）。');notify('请先填写平台网址。');return}
  if(!isUrl(url)){connNote('fail','平台网址需以 http:// 或 https:// 开头。');return}
  const xctf=isXctfUrl(url)
  let cred=connCred.trim()
  if(loginMode==='cookie'&&cred)cred=extractCookieToken(cred)
  if(loginMode==='password'&&(!connUser.trim()||!connPass)){connNote('fail','请填写账号与密码；或改用「手动会话 Token」。');return}
  setConnBusy('connect')
  try{
   if(loginMode==='password'){
    const r=await connectorPasswordLogin(url,connUser.trim(),connPass)
    setConnPass('')
    if(!r.ok){connNote('fail',`账号密码登录失败：${r.message||'未知原因'}。请改用「手动会话 Token」或「内嵌登录」。`);notify('账号密码登录失败。');return}
    if(r.token)cred=r.token
    else{
     connNote('','已打开登录窗口并尝试自动填入账号；如有验证码/扫码/两步验证请在该窗口完成，完成后自动继续…')
     let detected=false
     for(let i=0;i<20;i++){
      await new Promise(res=>setTimeout(res,1500))
      try{
       const res=await bridgePost('/api/bridge/browser-session',{url})
       if(res.ok){detected=true;void loadBridge();break}
      }catch{/* 继续等待窗口内完成登录 */}
     }
     if(!detected){
      connNote('warn','尚未检测到登录会话：请在内嵌登录窗口完成验证后，再点「本机浏览器检测」或「连接并同步」。')
      notify('尚未检测到平台会话，请完成登录窗口内的验证。')
      return
     }
    }
   }
   if(xctf){
    const payload:Record<string,unknown>={race_url:url,source:'xctf',interval_s:3}
    if(cred)payload.token=cred
    const res=await bridgePost('/api/bridge/config',payload)
    const d=res.data
    const got=d.result?.count??d.count??0
    if(!res.ok){
     connNote('fail',`平台桥配置失败：${d.error||d.result?.error||('HTTP '+res.status)}。请确认平台桥已启动（127.0.0.1:17890）。`)
     void loadBridge()
     return
    }
    setConnCred('')
    void loadBridge()
    const bridgeForm:FormState={...form,kind:'ctfd',base_url:BRIDGE_URL,token:BRIDGE_TOKEN,clear_token:false}
    dirty.current=true;setForm(bridgeForm)
    const saved=await saveConfig(bridgeForm)
    if(!saved.ok){connNote('fail',`本地桥已取到上游 ${got} 题，但中枢平台连接保存失败：${saved.error||'见下方提示'}`);return}
    const gateOk=!!saved.check&&saved.check.ok===true&&saved.check.status!=='failed'
    let syncText=''
    if(gateOk&&contestId){
     const sy=await syncCore({confirmFirst:false,skipPrecheck:true})
     syncText=sy.ok?`；已读取并保存 ${sy.fetched??0} 题`:`；题目同步未完成：${sy.message||'见下方提示'}`
    }else if(gateOk)syncText='；尚未选择当前赛事，未执行题目同步'
    else syncText='；连通性自检未通过（详见下方门禁），已跳过题目同步'
    connNote(gateOk?'ok':'warn',`已连接：本机平台桥收到上游 ${got} 题${d.result?.race_name?`（${clip(String(d.result.race_name),40)}）`:''}；中枢平台连接已指向本地桥并保存（连接后自动启用蜂群直读：${saved.swarm?'已写入':'未写入'}）${syncText}。`);
    notify('平台连接器：已连接，蜂群直读随连接自动启用。');
    return
   }
   const kindForUrl:FormKind=form.kind==='chunqiu'?(detectAutoKind(url)==='chunqiu'?'chunqiu':'ctfd'):form.kind
   const platForm:FormState={...form,kind:kindForUrl,base_url:kindForUrl==='chunqiu'?'':url,contest_link:kindForUrl==='chunqiu'?url:form.contest_link,token:cred||form.token,clear_token:false}
   dirty.current=true;setForm(platForm)
   const saved=await saveConfig(platForm)
   setConnCred('')
   if(!saved.ok){connNote('fail',`保存并应用平台连接失败：${saved.error||'见下方提示'}`);return}
   const gateOk=!!saved.check&&saved.check.ok===true&&saved.check.status!=='failed'
   let syncText=''
   if(gateOk&&contestId&&kindForUrl!=='chunqiu'){
    const sy=await syncCore({confirmFirst:false,skipPrecheck:true})
    syncText=sy.ok?`；已读取并保存 ${sy.fetched??0} 题`:`；题目同步未完成：${sy.message||'见下方提示'}`
   }else if(gateOk)syncText=kindForUrl==='chunqiu'?'；春秋网页待实机验证，未执行题目同步':'；尚未选择当前赛事，未执行题目同步'
   else syncText='；连通性自检未通过（详见下方门禁），已跳过题目同步'
   const directText=kindForUrl==='chunqiu'?`连接后自动启用蜂群直读：${saved.swarm?'已写入':'未写入（春秋网页仅保存绑定）'}`:`连接后自动启用蜂群直读：${saved.swarm?'已写入':'未写入'}`
   connNote(gateOk?'ok':'warn',`已连接并保存平台（${kindForUrl==='chunqiu'?'春秋网页':kindForUrl==='auto'?'自动识别':url}；${directText}）${syncText}。`);
   notify('平台连接器：平台连接已保存，蜂群直读随连接自动启用。');
  }catch(e){
   connNote('fail','连接失败：'+(e instanceof Error?e.message:String(e)))
  }finally{
   setConnBusy('')
  }
 }

 const configuredStatusText=configured?(tone==='bad'||paused?'已暂停':tone==='pending'?'待自检':tone==='muted'?'待验证':'已启用'):'未启用'
 const configuredStatusClass=tone==='ok'?'plat-ok':tone==='bad'?'plat-fail':tone==='pending'?'plat-warn':'plat-muted'
 const tokenClass=tokenState==='saved'?'plat-ok':tokenState==='expired'?'plat-fail':'plat-warn'
 const kindDisplay=typeof pstatus?.kind_label==='string'&&pstatus.kind_label?pstatus.kind_label:kindLabel(liveKind)
 const kindModeSuffix=kindMode==='auto'?' · 自动识别':(cfg?.kind_mode==='auto'?' · 自动识别':'')

 return <section className="plat-panel" aria-label="平台同步与派发" aria-busy={!!busy}>
  <header className="plat-head">
   <div>
    <h2>平台同步（CTFd / 春秋）</h2>
    <small>同步平台题面与附件、查看已解状态，并把已归档题目人工派发给 BTFLy；支持 CTFd、春秋网页绑定与自动识别{contest?.name?`　·　当前赛事：${contest.name}`:''}</small>
   </div>
   <button type="button" className="plat-refresh" disabled={disabled||loading} onClick={()=>void manualRefresh()} aria-label="刷新平台状态" title="刷新平台状态">
    <RefreshCw className={loading?'ctl-spin':''}/>{loading?'读取中…':'刷新'}
   </button>
  </header>

  <div className="plat-card plat-connector" aria-label="平台连接器">
   <div className="plat-card-head">
    <h3>平台连接器</h3>
    <div className="plat-tags">
     <span className="plat-tag muted" title="按平台网址自动识别平台类型">{connKindLabel}</span>
     <span className={'plat-tag'+(bridgeErr?' warn':'')} title="本机平台桥（127.0.0.1:17890）">{bridgeErr?'平台桥未连接':bridge?`平台桥已连接 · ${connBridgeCount??0} 题`:'平台桥未检测'}</span>
    </div>
   </div>
   <p className="plat-hint">填平台网址与登录信息（可用「内嵌登录…」在独立窗口登录平台），点「连接并同步」：连接后自动启用蜂群直读（写入蜂群环境），自动配置本机平台桥并保存中枢平台连接，随后自检并同步题目。</p>
   <div className="plat-form-grid">
    <label htmlFor="bridge-race-url" className="plat-span2">平台网址
     <input id="bridge-race-url" type="text" inputMode="url" value={connUrl} onChange={e=>setConnUrl(e.target.value)} placeholder="XCTF/AD：https://<host>/saas/contest/web/contest/flag/<race_id>/ContestPage（或 /page/mg/ct/...、/api/ct/web/jeopardy_race/race/<id>）；CTFd：http://127.0.0.1:8099" maxLength={1024} autoComplete="off" spellCheck={false}/>
     <small className="plat-field-hint">{connXctf?'检测到 XCTF/AD 比赛地址：会话会写入本机平台桥，中枢与蜂群改从本地桥取题与提交；连接后自动启用蜂群直读。':'按 CTFd/通用平台处理：保存平台地址与令牌，连接后自动启用蜂群直读；XCTF/AD 比赛页面地址会自动识别。'}</small>
    </label>
   </div>
   <div className="plat-login" role="group" aria-label="登录信息">
    <div className="plat-login-modes" role="group" aria-label="登录方式">
     {CONNECTOR_MODES.map(([key,label])=>
      <button type="button" key={key} className={'plat-mode'+(loginMode===key?' on':'')} aria-pressed={loginMode===key} onClick={()=>setLoginMode(key)}>{label}</button>)}
    </div>
    {loginMode==='browser'&&<p className="plat-hint">用本机已登录的浏览器会话取题；不采集、不上传密码。没有可用会话时，点下方「内嵌登录…」在独立窗口登录平台。</p>}
    {loginMode==='session'&&<div className="plat-form-grid">
     <label htmlFor="bridge-session" className="plat-span2">平台会话 Token / API Token（只写不回显）
      <input id="bridge-session" type="password" value={connCred} onChange={e=>setConnCred(e.target.value)} placeholder="留空沿用已保存会话；XCTF 填会话 token，CTFd 填 API Token" maxLength={4096} autoComplete="new-password" spellCheck={false}/>
      <small className="plat-field-hint">只写不回显，保存成功后清空输入框：XCTF 写入本机平台桥，CTFd/通用写入中枢平台配置。</small>
     </label>
    </div>}
    {loginMode==='cookie'&&<div className="plat-form-grid">
     <label htmlFor="conn-cookie" className="plat-span2">Cookie（只写不回显）
      <input id="conn-cookie" type="password" value={connCred} onChange={e=>setConnCred(e.target.value)} placeholder="粘贴 Cookie（如 cr_jwttoken=…）或会话 token" maxLength={4096} autoComplete="new-password" spellCheck={false}/>
      <small className="plat-field-hint">兜底方式：只在本机使用，自动从中提取 cr_jwttoken 作为会话令牌；保存成功后清空输入框。若能打开平台登录页，优先用下方「内嵌登录…」，无需手工复制 Cookie。</small>
     </label>
    </div>}
    {loginMode==='password'&&<div className="plat-form-grid">
     <label htmlFor="conn-username">账号
      <input id="conn-username" type="text" value={connUser} onChange={e=>setConnUser(e.target.value)} placeholder="平台登录账号" maxLength={256} autoComplete="off" spellCheck={false}/>
     </label>
     <label htmlFor="conn-password">密码（只用一次，不保存）
      <input id="conn-password" type="password" value={connPass} onChange={e=>setConnPass(e.target.value)} placeholder="点「连接并同步」时交给中枢登录命令" maxLength={512} autoComplete="new-password" spellCheck={false}/>
     </label>
     <small className="plat-field-hint plat-span2">密码不写入本地存储、日志或状态，仅由中枢登录命令（connector_password_login）一次性使用并自动填入登录窗口；遇到验证码/扫码/两步验证请在该窗口内完成，或改用下方「内嵌登录…」；失败可改用「手动会话 Token」。</small>
    </div>}
    <div className="ctl-row plat-login-actions" role="group" aria-label="内嵌登录与浏览器检测">
     <button type="button" className="plat-login-open" disabled={connRunLocked} title={connLoginNorm.url||connLoginNorm.error||undefined} onClick={()=>void openLoginWindow()}>
      {bridgeBusy==='login'?<><RefreshCw className="ctl-spin"/>正在打开登录窗…</>:connLoginOpened?<><ExternalLink/>再次打开登录窗</>:<><ExternalLink/>内嵌登录…</>}
     </button>
     <button type="button" disabled={connRunLocked} onClick={()=>void detectBrowserSession()}>{bridgeBusy==='detect'?<><RefreshCw className="ctl-spin"/>检测中…</>:'检测本机浏览器'}</button>
     <small className="plat-field-hint">{connLoginNorm.url?`登录窗将打开：${connLoginNorm.url}${connLoginSource?`（来源：${connLoginSource}）`:''}`:(connLoginNorm.error||'')}</small>
    </div>
    {loginState.phase!=='idle'&&<p className={'plat-msg '+(loginState.phase==='failed'?'fail':loginState.phase==='opened'?'ok':'warn')} role={loginState.phase==='failed'?'alert':'status'} data-phase={loginState.phase}>{loginState.message}</p>}
    <p className="plat-hint">内嵌登录在独立窗口打开平台登录页；在该窗口完成登录（含验证码/扫码/两步验证）后会话由本机自动记录，无需复制 Cookie 到聊天或粘贴到输入框，随后点「检测本机浏览器」或「连接并同步」。</p>
   </div>
   <div className="plat-form-grid plat-sync-opts">
    <label htmlFor="plat-sync-interval">同步间隔（秒，1–5）
     <input id="plat-sync-interval" type="number" min={1} max={5} step={1} value={form.sync_interval_s} disabled={formLocked} onChange={e=>patchForm({sync_interval_s:e.target.value})}/>
     <small className="plat-field-hint">自动同步约每 {parseIntervalS(form.sync_interval_s)} 秒一次（活跃比赛）；界面约 1 秒轻量轮询平台状态。</small>
    </label>
    <label className="plat-check" htmlFor="plat-auto-sync">
     <input id="plat-auto-sync" type="checkbox" checked={form.auto_sync} disabled={formLocked} onChange={e=>patchForm({auto_sync:e.target.checked})}/>
     开启自动同步（约 2 秒状态同步 · 活跃比赛；后台定时读取题目与已解状态，自检通过后生效）
    </label>
   </div>
   <div className="ctl-row plat-form-actions">
    <button type="button" className="primary" disabled={connBtnLocked||!connUrlTrim} onClick={()=>void connectAndSync()}>
     {connBusy==='connect'?<><RefreshCw className="ctl-spin"/>连接并同步中…</>:'连接并同步'}
    </button>
    <small className="plat-hint">连接后自动启用蜂群直读（写入蜂群环境），无需再单独保存或启用。</small>
   </div>
   {saveError&&<p className="plat-error" role="alert">{saveError}</p>}
   <div className="plat-conn-status" role="status" aria-label="平台连接器状态">
    <div><span>桥状态</span><b className={bridgeErr?'plat-fail':bridge?'plat-ok':'plat-muted'}>{bridgeErr?`未连接（${clip(bridgeErr,80)}）`:bridge?'已连接':'未检测'}</b></div>
    <div><span>上游题数</span><b>{bridge?`${connBridgeCount??0}`:'—'}</b></div>
    <div><span>最后成功</span><b title={connBridgeLastOk?time(connBridgeLastOk):''}>{connBridgeLastOk?stamp(connBridgeLastOk):'—'}</b></div>
    <div><span>最近错误</span><b className={connBridgeErr?'plat-fail':'plat-muted'} title={connBridgeErr}>{connBridgeErr?clip(connBridgeErr,90):'无'}</b></div>
    <div><span>蜂群直读（随连接自动启用）</span><b className={swarmDirect?'plat-ok':'plat-warn'}>{swarmDirect?'已写入':'未写入'}</b></div>
    <div><span>中枢平台连接</span><b className={pointingBridge?'plat-ok':'plat-muted'}>{pointingBridge?'已指向本地桥':(configured?`${kindDisplay} · 未指向本地桥`:'尚未配置')}</b></div>
    <div className="plat-conn-summary"><span>覆盖摘要</span><b className={pointingBridge?'plat-ok':'plat-muted'}>{pointingBridge?`中枢平台连接：CTFd · ${BRIDGE_URL} · Token 已内置（掩码） · 蜂群直读${swarmDirect?'已写入':'未写入'}`:(configured?`中枢平台连接：${kindDisplay} · ${cfg?.base_url||cfg?.contest_url||'—'}（未指向本地桥）`:'中枢平台连接尚未配置')}</b></div>
   </div>
   {connMsg&&<p className={'plat-msg '+(connTone==='ok'?'ok':connTone==='fail'?'fail':'warn')} role="status">{connMsg}</p>}
   <details className="plat-adv" open={advExpanded} onToggle={onAdvToggle}>
    <summary>高级选项（一般不用）：春秋手动绑定 / 手动平台配置 / 上游刷新</summary>
    <div className="plat-card">
     <div className="plat-card-head">
      <h3>手动平台绑定</h3>
      <span className={'plat-tag'+(formEffKind==='chunqiu'?' warn':'')}>{formKindLabel}</span>
     </div>
     <div className="plat-form-grid">
      <label htmlFor="plat-kind">平台类型
       <select id="plat-kind" value={form.kind} disabled={formLocked} onChange={e=>patchForm({kind:(e.target.value as FormKind)})}>
        <option value="ctfd">CTFd（可验证）</option>
        <option value="chunqiu">春秋网页（待实机验证，不可用）</option>
        <option value="auto">自动识别（按链接判断）</option>
       </select>
      </label>
      {form.kind==='chunqiu'
       ?<label htmlFor="plat-contest-link">比赛链接（k 或完整链接）
        <input id="plat-contest-link" type="text" inputMode="url" value={form.contest_link} disabled={formLocked} placeholder="k 或 https://match.ichunqiu.com/index?k=…" maxLength={512} autoComplete="off" spellCheck={false} onChange={e=>patchForm({contest_link:e.target.value})}/>
        <small className="plat-field-hint">可只填比赛 k，或整段 https://match.ichunqiu.com/index?k=… 链接；保存时自动解析 k。</small>
       </label>
       :<label htmlFor="plat-base">{form.kind==='auto'?'平台地址 / 链接（自动识别）':'平台地址'}
        <input id="plat-base" type="url" inputMode="url" value={form.base_url} disabled={formLocked} placeholder={form.kind==='auto'?'http://127.0.0.1:8099 或 https://match.ichunqiu.com/index?k=…':'http://127.0.0.1:8099'} maxLength={512} autoComplete="off" spellCheck={false} onChange={e=>patchForm({base_url:e.target.value})}/>
        {form.kind==='auto'&&<small className="plat-field-hint">按链接判断：match.ichunqiu.com 或带比赛 k → 春秋网页；其余 http(s) 地址 → CTFd。</small>}
       </label>}
      <label htmlFor="plat-token" className="plat-span2">{formEffKind==='chunqiu'?'登录凭据（password）':'API Token'}
       <input id="plat-token" type="password" value={form.token} disabled={formLocked||form.clear_token} placeholder={form.clear_token?(formEffKind==='chunqiu'?'将清除已保存的登录凭据':'将清除已保存的令牌'):hasTokenSaved?'已保存，留空沿用':formEffKind==='chunqiu'?'粘贴 login:match_… 或整段 JSON（password）':'粘贴 CTFd API Token'} maxLength={2048} autoComplete="new-password" spellCheck={false} onChange={e=>patchForm({token:e.target.value})}/>
       <small className="plat-field-hint">{formEffKind==='chunqiu'
        ?`登录凭据只写不回显、可清除；仅接受以 login:match_ 开头的值或整段 JSON（password 字段）；加密保存，不发起真实网络请求。春秋网页${CHUNQIU_UNVERIFIED}。`
        :`令牌只写不回显；${hasTokenSaved?'已有保存的令牌，留空表示沿用已存令牌。':'尚未保存令牌。'}保存时同步写入蜂群直读环境（apply_swarm）。`}</small>
      </label>
      <label className="plat-check" htmlFor="plat-clear-token">
       <input id="plat-clear-token" type="checkbox" checked={form.clear_token} disabled={formLocked||!hasTokenSaved} onChange={e=>{const checked=e.target.checked;dirty.current=true;setForm(f=>({...f,clear_token:checked,token:checked?'':f.token}))}}/>
       {formEffKind==='chunqiu'?'清除已保存的登录凭据（勾选后不发送 token，仅发送 clear_token）':'清除已保存的令牌（勾选后不发送 token，仅发送 clear_token）'}
      </label>
     </div>
     {(form.kind==='chunqiu'||formEffKind==='chunqiu')&&<p className="plat-msg warn" role="status">春秋网页：待实机验证，不可用（可保存绑定，不发起真实同步）。保存仅校验凭据格式，不访问真实春秋网络。</p>}
     <p className="plat-hint">春秋网页（chunqiu）待实机验证、不可用，可保存绑定但不发起真实同步。保存绑定无需单独启用蜂群直读（CTFd 会自动写入蜂群环境，春秋仅保存绑定）；保存后自动执行连通性自检，自检通过前自动同步与提交保持暂停。</p>
     {kind==='chunqiu'&&<p className="plat-msg warn" role="status">已保存的平台类型为春秋网页（chunqiu），待实机验证、不可用（仅保存绑定，不发起真实同步）。</p>}
     <div className="ctl-row plat-form-actions">
      <button type="button" disabled={locked||busyKey('test')} onClick={()=>void testConnection()}>
       {busyKey('test')?<><RefreshCw className="ctl-spin"/>测试中…</>:'测试连接'}
      </button>
      <button type="button" className="primary" disabled={locked||busyKey('save')} onClick={()=>void saveConfig()}>
       {busyKey('save')?<><RefreshCw className="ctl-spin"/>保存中…</>:busyKey('check')?<><RefreshCw className="ctl-spin"/>保存并自检…</>:'保存绑定'}
      </button>
      <button type="button" disabled={connRunLocked} onClick={()=>void refreshUpstream()}>{bridgeBusy==='refresh'?'刷新中…':'立即刷新上游'}</button>
      {cfg?.base_url&&<small className="plat-hint">当前已存地址：{cfg.base_url}</small>}
     </div>
     {testError&&<p className="plat-error" role="alert">{testError}</p>}
     {testNotice&&<p className="plat-msg warn" role="status">{testNotice}</p>}
     {testResult&&<p className={'plat-msg '+(testResult.ok?'ok':'fail')} role={testResult.ok?'status':'alert'}>
      {testResult.ok?`连接成功：读取到 ${testResult.challenge_count??0} 题 · ${testResult.elapsed_ms??0} ms${testResult.message?' · '+testResult.message:''}`:`连接失败：${testResult.message||testResult.error||'未知原因'}`}
     </p>}
     {warnings.length>0&&<ul className="plat-warnings">{warnings.map((w,i)=><li key={i}>{w}</li>)}</ul>}
    </div>
   </details>
  </div>

  {loadError&&<div className="plat-banner" role="alert">
   <span>无法读取平台状态：{loadError}{info?'（显示上次读取结果）':''}</span>
   <button type="button" disabled={loading} onClick={()=>void loadInfo()}>重试</button>
  </div>}

  {showGate&&<div className={'plat-card plat-gate'} data-tone={tone}>
   <div className="plat-card-head">
    <h3>连通性门禁</h3>
    <span className={'plat-gate-badge '+tone} role="status">{gateView.label}</span>
   </div>
   {(paused||gate?.status==='failed'||(tone==='bad'&&!saveFailed))&&
    <p className="plat-gate-alert" role="alert">平台未连通/自检未通过，自动同步与提交已暂停{unavailableDetail?`：${unavailableDetail}`:''}</p>}
   {(liveKind==='chunqiu'||unverified)&&<p className="plat-msg warn" role="status">春秋网页待实机验证，不可用（可保存绑定，不发起真实同步）。</p>}
   {checks.length>0
    ?<ul className="plat-gate-checks" aria-label="连通性自检项目">{checks.map((c,i)=>{
      const st=gateCheckState(c)
      const label=String(c.label||CHECK_LABELS[String(c.id??'')]||c.id||('检查项 '+(i+1)))
      return <li key={String(c.id??i)} className={'plat-gate-check '+st}>
       <span className="plat-check-mark" aria-hidden="true">{st==='ok'?'✓':st==='fail'?'✗':'跳过'}</span>
       <span className="plat-check-label">{label}</span>
       <span className="plat-check-req">{c.required===false?'可选':'必需'}</span>
       {c.detail!==undefined&&c.detail!==''&&<span className="plat-check-detail">{String(c.detail)}</span>}
      </li>
     })}</ul>
    :<p className="plat-gate-sub">{tone==='pending'?'尚未执行连通性自检：保存后会自动自检，也可点击「重试自检」。':tone==='muted'?'春秋网页仅可保存绑定，不发起真实网络自检。':'暂无自检项目明细。'}</p>}
   {missingLabels.length>0&&<p className="plat-gate-missing" role="alert">缺失项：{missingLabels.join('、')}</p>}
   {fixes.length>0&&<div>
    <p className="plat-gate-sub">修复建议</p>
    <ul className="plat-gate-fixes">{fixes.map((f,i)=><li key={i}>{f}</li>)}</ul>
   </div>}
   {gate?.message&&tone==='muted'&&<p className="plat-gate-sub">{String(gate.message)}</p>}
   {checkError&&<p className="plat-error" role="alert">自检请求失败：{checkError}</p>}
   <div className="plat-gate-meta">
    <span>最后成功：<b title={lastOkMs?time(lastOkMs):''}>{lastOkMs?stamp(lastOkMs):'暂无'}</b></span>
    <span>最近自检：<b title={checkedMs?time(checkedMs):''}>{checkedMs?stamp(checkedMs):'未自检'}</b></span>
    {consecutiveFailures>0&&<span>连续失败：<b>{consecutiveFailures}</b> 次</span>}
   </div>
   {lastErr&&<p className="plat-gate-meta plat-gate-err">最后错误：<span title={lastErr}>{clip(lastErr,200)}</span></p>}
   <div className="ctl-row">
    <button type="button" disabled={locked||!contest?.id} title={!contest?.id?'请先在顶部选择当前赛事':undefined} onClick={()=>void retryCheck()}>
     {busyKey('check')?<><RefreshCw className="ctl-spin"/>自检中…</>:'重试自检'}
    </button>
    <small className="plat-hint">自检通过前自动同步与提交保持暂停；自检不会提交真实 flag。</small>
   </div>
  </div>}

  {info&&<div className="plat-card">
   <div className="plat-card-head"><h3>当前配置与直读状态</h3></div>
   <div className="plat-kv">
    <div><span>配置状态</span><b className={configuredStatusClass}>{configuredStatusText}</b></div>
    <div><span>平台类型</span><b>{kindDisplay}{kindModeSuffix}</b></div>
    <div><span>平台地址</span><b>{cfg?.base_url||cfg?.contest_url||'—'}</b></div>
    {(liveKind==='chunqiu'||cfg?.contest_key)&&<div><span>春秋比赛 k</span><b>{cfg?.contest_key||'—'}</b></div>}
    <div><span>{liveKind==='chunqiu'?'登录凭据':'API Token'}</span><b className={tokenClass}>{tokenLabel}</b></div>
    <div><span>自动同步</span><b>{(cfg?.auto_sync??pstatus?.auto_sync)?'已开启（约 2 秒状态同步·活跃比赛）':'未开启'}</b></div>
    <div><span>同步间隔</span><b>约 {Math.round(syncIntervalMs/1000)} 秒</b></div>
    <div><span>自检门禁</span><b className={tone==='ok'?'plat-ok':tone==='bad'?'plat-fail':tone==='pending'?'plat-warn':'plat-muted'}>{gateView.label}</b></div>
    <div><span>蜂群直读（随连接自动启用）</span><b className={swarmDirect?'plat-ok':'plat-warn'}>{swarmDirect?'已写入':'未写入'}</b></div>
    <div><span>最近同步</span><b title={lastSyncMs?time(lastSyncMs):''}>{lastSyncMs?stamp(lastSyncMs):'暂无记录'}</b></div>
    <div><span>平台赛事</span><b>{cfg?.contest||pstatus?.contest||'—'}</b></div>
    <div className="plat-kv-wide"><span>最近错误</span><b className={lastErr?'plat-fail':'plat-muted'}>{lastErr?clip(lastErr,200):'无'}</b></div>
   </div>
   <p className="plat-callout">中控台读题用于同步进度/完整留档/转给 BTFLy；蜂群直读优先，不经中控台；中控台不干预蜂群协调器。自动同步开启后默认约 2 秒同步一次状态（活跃比赛，间隔可在上方设为 1–5 秒）。</p>
  </div>}

  {showData&&<div className="plat-stats" role="group" aria-label="平台题目统计">
   <div className="plat-stat"><span>平台题数</span><b>{totalChallenges}</b><small>{tasks.length} 题已写入本机平台索引</small></div>
   <div className="plat-stat"><span>平台已解</span><b>{solvedPlatform}</b><small>来自平台已解状态</small></div>
   <div className="plat-stat"><span>本机已建档题数</span><b>{tasks.length}</b><small>已同步到本机档案的任务</small></div>
   <div className="plat-stat"><span>已归档附件数</span><b>{archivedFiles}</b><small title={sizeText(archivedBytes)}>{sizeText(archivedBytes)}</small></div>
   <div className="plat-stat"><span>最近同步</span><b className="plat-stat-stamp" title={lastSyncMs?time(lastSyncMs):''}>{lastSyncMs?stamp(lastSyncMs):'暂无同步'}</b><small>{lastSyncMs?time(lastSyncMs):'尚未读取平台题目'}</small></div>
  </div>}

  {showData&&<div className="plat-card">
   <div className="plat-card-head">
    <h3>平台题目（{tasks.length}）</h3>
    <div className="ctl-row">
     <button type="button" disabled={locked||!tasks.length||!contest?.id} title={!contest?.id?'请先在顶部选择当前赛事':!tasks.length?'暂无可派发题目':undefined} onClick={()=>void dispatchAll()}>
      {busyKey('dispatch-all')?<><RefreshCw className="ctl-spin"/>正在派发…</>:<><Send/>全部派发到 BTFLy</>}
     </button>
    </div>
   </div>
   <div className="plat-toolbar">
    <div className="plat-filters" role="group" aria-label="按状态筛选平台题目">
     {FILTERS.map(([key,label])=><button type="button" key={key} aria-pressed={filter===key} onClick={()=>setFilter(key)}>{label} {filterCounts[key]}</button>)}
    </div>
    <label className="plat-search"><Search/><input type="search" aria-label="搜索平台题目" placeholder="题号、外部 ID、题名或分类" value={query} onChange={e=>setQuery(e.target.value)}/></label>
   </div>
   <p className="plat-hint">「发给 BTFLy」只把已完整归档的题目交给 BTFLy 处理（仅人工点击时派发，不自动派发），不改变蜂群状态，也不影响蜂群协调器。{!contest?.id&&' 请先在顶部选择当前赛事后再派发。'}</p>
   {dispatchSummary&&<p className={'plat-msg '+(needBridge?'warn':/失败/.test(dispatchSummary)?'fail':'ok')} role="status">
    {dispatchSummary}
    {needBridge&&<> <button type="button" className="plat-linkbtn" onClick={()=>emitGoto('tools','handoff')}>去「比赛工具 → 交接」配置</button></>}
   </p>}
   {!tasks.length
    ?<p className="plat-emptyline">尚未同步题目。点击上方「读取并保存全部题目」从平台读取题面与附件。</p>
    :!visible.length
     ?<p className="plat-emptyline">{q||filter!=='all'?'没有匹配筛选条件的题目。':'暂无可显示的题目。'}</p>
     :<div className="plat-table-wrap"><table className="plat-table">
       <thead><tr><th>题号</th><th>外部 ID</th><th>题名</th><th>分类</th><th className="plat-num">分值</th><th className="plat-num">附件</th><th>状态</th><th>操作</th></tr></thead>
       <tbody>{visible.map(t=>{
         const key=String(t.task)+':'+String(t.external_id??'')
         const err=errOf(t)
         const d=dispatchStates[t.task]
         return <Fragment key={key}>
          <tr>
           <td className="plat-task-id">{t.task||'—'}</td>
           <td className="plat-ext">{t.external_id!=null&&t.external_id!==''?String(t.external_id):'—'}</td>
           <td className="plat-title">{t.title||'（无题名）'}</td>
           <td className="plat-cat" title={t.category??''}>{t.category||'—'}</td>
           <td className="plat-num">{t.value!=null&&t.value!==''?String(t.value):'—'}</td>
           <td className="plat-num">{t.file_count??0}</td>
           <td>{err?<span className="plat-badge err" title={err}>错误</span>:t.solved?<span className="plat-badge solved">平台已解出</span>:<span className="plat-badge synced">已同步</span>}</td>
           <td className="plat-actions"><button type="button" className="plat-dispatch" disabled={locked||!contest?.id} title={!contest?.id?'请先在顶部选择当前赛事':undefined} onClick={()=>void dispatchOne(t)}>{d?.state==='running'?'派发中…':'发给 BTFLy'}</button></td>
          </tr>
          {(d||err)&&<tr className={'plat-result-row '+(d?.state??'fail')}><td colSpan={8}>{d?d.text:`同步错误：${err}`}</td></tr>}
         </Fragment>
       })}</tbody>
      </table></div>}
  </div>}

  {!info&&loading&&<p className="plat-emptyline" role="status">正在读取平台状态…</p>}

  {!info&&!loading&&loadError&&<div className="plat-empty">
   <b>无法读取平台状态</b>
   <p>{loadError}</p>
   <p>请确认归档后台已连接；若尚未配置平台，请在上方选择平台类型、填写平台地址与凭据并保存。</p>
   <div className="ctl-row">
    <button type="button" onClick={()=>void loadInfo()}><RefreshCw/>重试</button>
    <button type="button" onClick={()=>emitGoto('settings','models')}><ExternalLink/>去模型中心</button>
    <button type="button" onClick={()=>emitGoto('tools','handoff')}><ExternalLink/>去比赛工具→交接</button>
   </div>
  </div>}

  {info&&!showData&&<div className="plat-empty">
   <b>{unverified||liveKind==='chunqiu'?'当前平台类型（春秋网页）待实机验证，不可用（可保存绑定，不发起真实同步）':'尚未配置平台（CTFd / 春秋）'}</b>
   <p>{unverified||liveKind==='chunqiu'?'春秋网页绑定已保存，但待实机验证、不可用；不发起真实网络请求与真实同步。可改用 CTFd 平台地址与 API Token 后保存。':'填写上方平台网址与登录信息，点击「连接并同步」后会自动启用蜂群直读并执行连通性自检；自检通过后这里会显示同步结果、平台已解状态与题目表。'}</p>
   <p>派发给 BTFLy 前需先在「比赛工具 → 交接」配置交接目录；BTFLy / 蜂群模型在「设置 → 模型中心」配置。</p>
   <div className="ctl-row">
    <button type="button" onClick={()=>emitGoto('settings','models')}><ExternalLink/>去模型中心</button>
    <button type="button" onClick={()=>emitGoto('tools','handoff')}><ExternalLink/>去比赛工具→交接</button>
    <button type="button" onClick={()=>emitGoto('tools','platform')}><ExternalLink/>打开平台同步工具页</button>
   </div>
  </div>}

  <div className="plat-links">
   <span>相关设置：</span>
   <button type="button" onClick={()=>emitGoto('settings','models')}>设置 → 模型中心</button>
   <button type="button" onClick={()=>emitGoto('tools','handoff')}>比赛工具 → 交接</button>
   <button type="button" onClick={()=>emitGoto('tools','platform')}>比赛工具 → 平台同步</button>
  </div>
 </section>
}
