import {useCallback, useEffect, useMemo, useRef, useState} from 'react'
import {convertFileSrc, invoke, isTauri} from '@tauri-apps/api/core'
import {
  AlertTriangle, Camera, CheckCircle2, Download, FolderOpen, Loader2, Monitor, Play,
  RefreshCw, RotateCcw, Square, Video,
} from 'lucide-react'
import './obs.css'

export type ObsRecordingPanelProps = {
  /** 当前赛事编号（用于 <默认录像根目录>\<赛事编号>\ 与 recording-obs.json 按场保存） */
  contestId?: string
  /** 当前赛事名称；默认文件字样跟随它，标题为 <字样>-录像 */
  contestName?: string
  /** 默认录像根目录（沿用设置→存储里的 recordings 目录）；不传则由后端读取本机设置 */
  recordingsRoot?: string
}

type MonitorInfo = {id:string;name:string;label:string;device_name:string;width:number;height:number;x:number;y:number;primary:boolean;index:number}
type CameraInfo = {id:string;name:string;built_in:boolean}
type ObsInfo = {
  installed:boolean;version:string|null;path:string|null;source:string;running:boolean;state:string;state_text:string
  ready:boolean;connected:boolean;compatible:boolean;version_ok:boolean|null;split_supported:boolean|null
  websocket:{enabled:boolean;port:number|null;auth_required:boolean|null;reachable:boolean}
  download_url:string;releases_url:string;error:string|null;connect_attempts:number|null;notes:string[]
}
type SegmentRec = {index:number;start_ms:number;end_ms:number|null;temp_path:string|null;file_name:string|null;final_path:string|null;bytes:number|null;status:string}
type TestClip = {path:string;file_name:string;bytes:number;started_ms:number;ended_ms:number}
type ObsConfig = {contest_id:string;contest_name:string;label:string;label_custom:boolean;duration_min:number;segment_min:number;monitor_id:string;camera_id:string;camera_name:string;updated_ms:number}
type PathsInfo = {recordings_root:string|null;session_dir:string;test_dir:string;exists:boolean;writable:boolean;writable_error:string|null;probing_dir:string;free_bytes:number|null;required_bytes:number;free_ok:boolean|null}
type SessionInfo = {
  phase:string;session_id:string;contest_id:string;contest_name:string;label:string;title:string
  session_dir:string|null;test_dir:string|null;duration_min:number;segment_min:number
  monitor_id:string;monitor_label:string;camera_id:string;camera_name:string
  started_ms:number|null;ended_ms:number|null;elapsed_ms:number;remaining_ms:number
  segment_index:number;segment_started_ms:number|null;segment_elapsed_ms:number;next_split_ms:number
  segments:SegmentRec[];test_clip:TestClip|null;warnings:string[];error:string|null;manifest_path:string|null
  obs_version:string;obs_websocket_version:string;split_supported:boolean|null;last_saved:string[];preview_source:string
  write_bytes:number|null;write_bytes_per_sec:number|null;capacity_seconds:number|null;earliest_exhaust_ms:number|null
}
type Snapshot = {
  title:string;obs:ObsInfo;monitors:MonitorInfo[];cameras:CameraInfo[]
  devices_error:string|null;camera_error:string|null
  config:ObsConfig;config_path:string|null;config_error:string|null
  paths:PathsInfo;session:SessionInfo;checked_ms:number;frame?:string
}
type ClipData = {data_url:string;file_name:string;bytes:number}
type DiagItem = {severity:string;code:string;title:string;detail?:string;suggestion?:string}
type DiagResult = {ok?:boolean;checked_ms?:number;summary?:string;items?:DiagItem[];privacy?:string}

const LABEL_CHAR=/[\u3400-\u4DBF\u4E00-\u9FFF\uF900-\uFAFFA-Za-z0-9_-]/g
function sanitizeLabel(raw:string){
  const matched=(raw||'').match(LABEL_CHAR)??[]
  return Array.from(matched.join('')).slice(0,48).join('')
}
const asStr=(v:unknown,f='')=>typeof v==='string'?v:f
const asNum=(v:unknown,f=0)=>typeof v==='number'&&Number.isFinite(v)?v:f
const asBool=(v:unknown)=>v===true
const asStrArr=(v:unknown):string[]=>Array.isArray(v)?v.filter((x):x is string=>typeof x==='string'):[]
const asOptStr=(v:unknown)=>typeof v==='string'?v:null
const asOptNum=(v:unknown)=>typeof v==='number'&&Number.isFinite(v)?v:null
const asOptBool=(v:unknown)=>typeof v==='boolean'?v:null

function fillSegment(v:any):SegmentRec{
  return {
    index:asNum(v?.index),start_ms:asNum(v?.start_ms),end_ms:asOptNum(v?.end_ms),
    temp_path:asOptStr(v?.temp_path),file_name:asOptStr(v?.file_name),final_path:asOptStr(v?.final_path),
    bytes:asOptNum(v?.bytes),status:asStr(v?.status,'unknown'),
  }
}
function fillClip(v:any):TestClip{
  return {path:asStr(v?.path),file_name:asStr(v?.file_name),bytes:asNum(v?.bytes),started_ms:asNum(v?.started_ms),ended_ms:asNum(v?.ended_ms)}
}
function fillSnapshot(raw:any):Snapshot{
  const o=raw?.obs??{}
  const c=raw?.config??{}
  const s=raw?.session??{}
  const p=raw?.paths??{}
  const ws=o?.websocket??{}
  const monitors:MonitorInfo[]=Array.isArray(raw?.monitors)
    ?raw.monitors.filter((m:any)=>m&&typeof m.id==='string').map((m:any)=>({
      id:asStr(m.id),name:asStr(m.name),label:asStr(m.label,asStr(m.name)),device_name:asStr(m.device_name),
      width:asNum(m.width),height:asNum(m.height),x:asNum(m.x),y:asNum(m.y),primary:asBool(m.primary),index:asNum(m.index),
    })):[]
  const cameras:CameraInfo[]=Array.isArray(raw?.cameras)
    ?raw.cameras.filter((x:any)=>x&&typeof x.id==='string').map((x:any)=>({id:asStr(x.id),name:asStr(x.name,asStr(x.id)),built_in:asBool(x.built_in)})):[]
  return {
    title:asStr(raw?.title),
    obs:{
      installed:asBool(o.installed),version:asOptStr(o.version),path:asOptStr(o.path),source:asStr(o.source,'none'),
      running:asBool(o.running),state:asStr(o.state,'unknown'),state_text:asStr(o.state_text),ready:asBool(o.ready),
      connected:asBool(o.connected),compatible:asBool(o.compatible),version_ok:asOptBool(o.version_ok),
      split_supported:asOptBool(o.split_supported),
      websocket:{enabled:asBool(ws.enabled),port:asOptNum(ws.port),auth_required:asOptBool(ws.auth_required),reachable:asBool(ws.reachable)},
      download_url:asStr(o.download_url),releases_url:asStr(o.releases_url),error:asOptStr(o.error),connect_attempts:asOptNum(o.connect_attempts),notes:asStrArr(o.notes),
    },
    monitors,cameras,
    devices_error:asOptStr(raw?.devices_error),camera_error:asOptStr(raw?.camera_error),
    config:{
      contest_id:asStr(c.contest_id),contest_name:asStr(c.contest_name),label:asStr(c.label),label_custom:asBool(c.label_custom),
      duration_min:asNum(c.duration_min,60),segment_min:asNum(c.segment_min,60),monitor_id:asStr(c.monitor_id),
      camera_id:asStr(c.camera_id),camera_name:asStr(c.camera_name),updated_ms:asNum(c.updated_ms),
    },
    config_path:asOptStr(raw?.config_path),config_error:asOptStr(raw?.config_error),
    paths:{
      recordings_root:asOptStr(p.recordings_root),session_dir:asStr(p.session_dir),test_dir:asStr(p.test_dir),
      exists:asBool(p.exists),writable:asBool(p.writable),writable_error:asOptStr(p.writable_error),
      probing_dir:asStr(p.probing_dir),free_bytes:asOptNum(p.free_bytes),required_bytes:asNum(p.required_bytes),free_ok:asOptBool(p.free_ok),
    },
    session:{
      phase:asStr(s.phase,'idle'),session_id:asStr(s.session_id),contest_id:asStr(s.contest_id),contest_name:asStr(s.contest_name),
      label:asStr(s.label),title:asStr(s.title),session_dir:asOptStr(s.session_dir),test_dir:asOptStr(s.test_dir),
      duration_min:asNum(s.duration_min,60),segment_min:asNum(s.segment_min,60),
      monitor_id:asStr(s.monitor_id),monitor_label:asStr(s.monitor_label),camera_id:asStr(s.camera_id),camera_name:asStr(s.camera_name),
      started_ms:asOptNum(s.started_ms),ended_ms:asOptNum(s.ended_ms),elapsed_ms:asNum(s.elapsed_ms),remaining_ms:asNum(s.remaining_ms),
      segment_index:asNum(s.segment_index),segment_started_ms:asOptNum(s.segment_started_ms),
      segment_elapsed_ms:asNum(s.segment_elapsed_ms),next_split_ms:asNum(s.next_split_ms),
      segments:Array.isArray(s.segments)?s.segments.map(fillSegment):[],
      test_clip:s.test_clip&&typeof s.test_clip==='object'?fillClip(s.test_clip):null,
      warnings:asStrArr(s.warnings),error:asOptStr(s.error),manifest_path:asOptStr(s.manifest_path),
      obs_version:asStr(s.obs_version),obs_websocket_version:asStr(s.obs_websocket_version),split_supported:asOptBool(s.split_supported),
      last_saved:asStrArr(s.last_saved),preview_source:asStr(s.preview_source),
      write_bytes:asOptNum(s.write_bytes),write_bytes_per_sec:asOptNum(s.write_bytes_per_sec),
      capacity_seconds:asOptNum(s.capacity_seconds),earliest_exhaust_ms:asOptNum(s.earliest_exhaust_ms),
    },
    checked_ms:asNum(raw?.checked_ms),
    frame:typeof raw?.frame==='string'&&raw.frame?raw.frame:undefined,
  }
}

const PHASE_TEXT:Record<string,string>={
  idle:'待机',preview:'实时预览中',testing:'正在录测试短片',tested:'测试短片待确认',starting:'正在开始录制',
  recording:'录制中',stopping:'正在保存',stopped:'已保存',error:'录制异常',
}
function phaseText(phase:string){return PHASE_TEXT[phase]??phase}
function clock(ms:number){
  const s=Math.max(0,Math.floor(ms/1000))
  const h=Math.floor(s/3600)
  const mm=Math.floor(s/60)%60
  const ss=s%60
  const mmss=`${String(mm).padStart(2,'0')}:${String(ss).padStart(2,'0')}`
  return h>0?`${h}:${mmss}`:mmss
}
function bytes(v:number|null|undefined){
  if(v==null)return '—'
  if(v<1024)return `${v} B`
  if(v<1048576)return `${(v/1024).toFixed(1)} KiB`
  if(v<1073741824)return `${(v/1048576).toFixed(1)} MiB`
  return `${(v/1073741824).toFixed(2)} GiB`
}
function errText(e:unknown){return typeof e==='string'?e:(e instanceof Error?e.message:String(e))}
/** OBS 启动瞬间（WebSocket 已握手但 OBS 尚未就绪，代码 207）给出可操作提示，同时保留原始错误便于诊断。 */
function isNotReadyError(text:string){return /代码\s*207|not ready to perform the request|OBS 尚未就绪|未就绪/i.test(text||'')}
function friendlyAlert(text:string){return isNotReadyError(text)?`OBS 正在启动，稍候重试。原始错误：${text}`:text}
function spanText(sec:number){
  if(sec>=3600){const h=Math.floor(sec/3600),m=Math.round((sec%3600)/60);return `约 ${h} 小时 ${m} 分钟`}
  if(sec>=60)return `约 ${Math.floor(sec/60)} 分钟`
  return `约 ${sec} 秒`
}
function dateTimeText(ms:number){
  try{return new Date(ms).toLocaleString('zh-CN',{hour12:false})}catch{return ''}
}
function clampInt(raw:string,min:number,max:number){
  const n=Number(raw)
  if(!Number.isFinite(n))return min
  return Math.min(max,Math.max(min,Math.trunc(n)))
}
function timeOfDay(ms:number){
  try{return new Date(ms).toLocaleTimeString('zh-CN',{hour12:false})}catch{return ''}
}

export function ObsRecordingPanel({contestId='',contestName='',recordingsRoot=''}:ObsRecordingPanelProps){
  const [snap,setSnap]=useState<Snapshot|null>(null)
  const [error,setError]=useState('')
  const [notice,setNotice]=useState('')
  const [busy,setBusy]=useState('')
  const [frame,setFrame]=useState('')
  const [frameAt,setFrameAt]=useState(0)
  const [frameErr,setFrameErr]=useState('')
  const [clipData,setClipData]=useState<ClipData|null>(null)
  const [clipErr,setClipErr]=useState('')
  const [playing,setPlaying]=useState<{path:string;name:string}|null>(null)
  const [playerErr,setPlayerErr]=useState('')
  const [hours,setHours]=useState(1)
  const [minutes,setMinutes]=useState(0)
  const [segmentMin,setSegmentMin]=useState(60)
  const [labelRaw,setLabelRaw]=useState('')
  const [labelTouched,setLabelTouched]=useState(false)
  const [monitorId,setMonitorId]=useState('')
  const [cameraId,setCameraId]=useState('')
  const [cameraInvalid,setCameraInvalid]=useState(false)
  const [confirmTest,setConfirmTest]=useState(false)
  const [testOk,setTestOk]=useState(false)
  const [diag,setDiag]=useState<DiagResult|null>(null)
  const [diagBusy,setDiagBusy]=useState(false)
  const busyRef=useRef(false)
  const pollRef=useRef(false)
  const initedRef=useRef(false)
  const hasSnapRef=useRef(false)
  const saveTimer=useRef<number|undefined>(undefined)

  const contestKey=`${contestId}|${contestName}`
  const phase=snap?.session.phase??'idle'
  const obs=snap?.obs
  const monitors=snap?.monitors??[]
  const cameras=snap?.cameras??[]
  const locked=useMemo(()=>['preview','testing','tested','starting','recording','stopping'].includes(phase),[phase])

  const apply=useCallback((raw:any)=>{
    if(!raw||typeof raw!=='object')return null
    const next=fillSnapshot(raw)
    hasSnapRef.current=true
    setSnap(next)
    if(typeof raw.frame==='string'&&raw.frame){setFrame(raw.frame);setFrameAt(Date.now());setFrameErr('')}
    return next
  },[])

  const ctxArgs=useCallback((extra:Record<string,unknown>={})=>({
    contest_id:contestId,contest_name:contestName,recordings_root:recordingsRoot,...extra,
  }),[contestId,contestName,recordingsRoot])

  const fieldArgs=useCallback(()=>{
    const clean=sanitizeLabel(labelRaw)
    return {
      label:labelTouched?labelRaw:'',
      label_custom:labelTouched&&clean.length>0,
      duration_min:hours*60+minutes,
      segment_min:segmentMin,
      monitor_id:monitorId,
      camera_id:cameraId,
      camera_name:snap?.cameras.find(c=>c.id===cameraId)?.name??'',
    }
  },[labelRaw,labelTouched,hours,minutes,segmentMin,monitorId,cameraId,snap])

  const invokeOp=useCallback(async(op:string,extra:Record<string,unknown>={},busyLabel='')=>{
    if(!isTauri()){setError('请在 CTF-Astionax中枢 桌面应用中打开 OBS 录像面板');return null}
    if(busyRef.current)return null
    busyRef.current=true
    setBusy(busyLabel||op)
    setError('')
    try{
      const raw:any=await invoke('obs_op',{op,args:ctxArgs(extra)})
      apply(raw)
      return raw
    }catch(e){setError(errText(e));return null}
    finally{busyRef.current=false;setBusy('')}
  },[apply,ctxArgs])

  // 赛事切换：重置表单初始化标记与本次流程显示
  useEffect(()=>{
    initedRef.current=false
    setLabelTouched(false)
    setTestOk(false)
    setConfirmTest(false)
    setClipData(null)
    setClipErr('')
    setFrame('')
    setFrameErr('')
    setError('')
    setNotice('')
    setDiag(null)
  },[contestKey])

  // 状态轮询
  useEffect(()=>{
    if(!isTauri())return
    let live=true
    const load=async()=>{
      if(busyRef.current||pollRef.current)return
      pollRef.current=true
      try{
        const raw:any=await invoke('obs_op',{op:'status',args:ctxArgs()})
        if(live&&raw)apply(raw)
      }catch(e){
        if(live&&!hasSnapRef.current)setError(errText(e))
      }finally{pollRef.current=false}
    }
    void load()
    const timer=window.setInterval(()=>{void load()},1500)
    return ()=>{live=false;window.clearInterval(timer)}
  },[contestKey,ctxArgs,apply])

  // 首次拿到快照后，用 recording-obs.json 回填表单（只初始化一次）
  useEffect(()=>{
    if(!snap||initedRef.current)return
    if(snap.session.phase!=='idle'&&snap.session.phase!=='stopped'&&snap.session.phase!=='error')return
    const c=snap.config
    setHours(Math.floor(c.duration_min/60))
    setMinutes(c.duration_min%60)
    setSegmentMin(c.segment_min)
    if(c.label_custom){setLabelTouched(true);setLabelRaw(c.label)}
    else{setLabelTouched(false);setLabelRaw(contestName||c.label)}
    const ms=snap.monitors
    const savedMonitor=ms.find(m=>m.id===c.monitor_id)
    setMonitorId(savedMonitor?savedMonitor.id:(c.monitor_id||ms.find(m=>m.primary)?.id||ms[0]?.id||''))
    const cs=snap.cameras
    const savedCamera=cs.find(x=>x.id===c.camera_id)
    if(savedCamera){setCameraId(savedCamera.id);setCameraInvalid(false)}
    else if(c.camera_id){setCameraId(c.camera_id);setCameraInvalid(true)}
    else{const def=cs.find(x=>x.built_in)??cs[0];setCameraId(def?.id??'');setCameraInvalid(false)}
    initedRef.current=true
  },[snap,contestName])

  // 摄像头列表晚到/为空时自动选默认（不用静默替换已失效的旧选择）
  useEffect(()=>{
    if(!snap||!initedRef.current||locked)return
    if(!cameraId&&cameras.length&&!cameraInvalid){
      const def=cameras.find(x=>x.built_in)??cameras[0]
      setCameraId(def.id)
    }
  },[snap,cameras,cameraId,cameraInvalid,locked])

  // 字段改动后自动保存到本场 recording-obs.json
  useEffect(()=>{
    if(!isTauri()||!initedRef.current)return
    if(!['idle','tested','stopped','error'].includes(phase))return
    const total=hours*60+minutes
    if(!Number.isInteger(total)||total<1||total>4320)return
    if(!Number.isInteger(segmentMin)||segmentMin<1||segmentMin>1440)return
    if(saveTimer.current)window.clearTimeout(saveTimer.current)
    saveTimer.current=window.setTimeout(()=>{
      void invoke('obs_op',{op:'save_config',args:ctxArgs(fieldArgs())}).then((raw:any)=>{
        if(raw&&raw.config)setSnap(prev=>prev?{...prev,config:{...prev.config,...raw.config}}:prev)
      }).catch(()=>{})
    },700)
    return ()=>{if(saveTimer.current)window.clearTimeout(saveTimer.current)}
  },[hours,minutes,segmentMin,labelRaw,labelTouched,monitorId,cameraId,phase,contestKey,ctxArgs,fieldArgs])

  // 预览帧轮询（约 1 fps，OBS GetSourceScreenshot）
  useEffect(()=>{
    if(phase!=='preview'||!isTauri())return
    let live=true
    let timer:number|undefined
    const tick=async()=>{
      if(!busyRef.current){
        try{
          const res:any=await invoke('obs_op',{op:'preview_frame',args:{}})
          if(live&&res?.frame){setFrame(res.frame);setFrameAt(Date.now());setFrameErr('')}
        }catch(e){if(live)setFrameErr(errText(e))}
      }
      if(live)timer=window.setTimeout(tick,900)
    }
    timer=window.setTimeout(tick,300)
    return ()=>{live=false;if(timer)window.clearTimeout(timer)}
  },[phase])

  // 测试短片回放数据
  useEffect(()=>{
    if(phase!=='tested'||!isTauri()){setClipData(null);setClipErr('');return}
    let live=true
    setClipData(null)
    setClipErr('')
    void invoke('obs_op',{op:'test_clip',args:{}}).then((res:any)=>{
      if(live&&res?.data_url)setClipData({data_url:asStr(res.data_url),file_name:asStr(res.file_name),bytes:asNum(res.bytes)})
    }).catch((e:unknown)=>{if(live)setClipErr(errText(e))})
    return ()=>{live=false}
  },[phase,snap?.session.test_clip?.path])

  const totalMin=hours*60+minutes
  const durationOk=Number.isInteger(totalMin)&&totalMin>=1&&totalMin<=4320
  const segmentOk=Number.isInteger(segmentMin)&&segmentMin>=1&&segmentMin<=1440
  const contestClean=sanitizeLabel(contestName)
  const labelClean=sanitizeLabel(labelRaw)
  const effectiveLabel=(labelTouched&&labelClean)?labelClean:(contestClean||(snap?.config.label&&!labelTouched?sanitizeLabel(snap.config.label):'')||'未命名赛事')
  const title=`${effectiveLabel}-录像`
  const monitorValid=!!monitorId&&monitors.some(m=>m.id===monitorId)
  const monitor=monitors.find(m=>m.id===monitorId)
  const cameraValid=!!cameraId&&cameras.some(c=>c.id===cameraId)&&!cameraInvalid
  const camera=cameras.find(c=>c.id===cameraId)
  const noCamera=cameras.length===0
  const defaultCamera=cameras.find(c=>c.built_in)??cameras[0]
  const working=!!busy
  const session=snap?.session
  const pathsOk=!snap?.paths||(snap.paths.writable&&snap.paths.free_ok!==false)
  const freeBytes=snap?.paths?.free_bytes??null
  const writeBps=session?.write_bytes_per_sec??null
  const capacitySec=session?.capacity_seconds??null
  const earliestMs=session?.earliest_exhaust_ms??null
  const capacityKnown=capacitySec!=null
  const exhaustSooner=capacityKnown&&session?.remaining_ms!=null&&capacitySec*1000<session.remaining_ms
  const playableFiles=useMemo(()=>{
    const segs=session?.segments??[]
    const saved=session?.last_saved??[]
    const paths=saved.length?saved:segs.filter(s=>s.final_path).map(s=>s.final_path as string)
    const seen=new Set<string>()
    const out:{path:string;name:string;bytes:number|null}[]=[]
    for(const p of paths){
      if(!p||seen.has(p))continue
      seen.add(p)
      const seg=segs.find(s=>s.final_path===p)
      out.push({path:p,name:p.split(/[\\/]/).pop()||p,bytes:seg?.bytes??null})
    }
    return out
  },[session])

  const startBlockReason=useMemo(()=>{
    if(!isTauri())return '请在 CTF-Astionax中枢 桌面应用中使用'
    if(!snap)return '正在检测 OBS 与设备…'
    if(!obs)return '正在检测 OBS…'
    if(!obs.installed)return '未安装 OBS Studio：请先点击“下载 OBS”安装官方版本（不会退回旧的内置 FFmpeg 录制）'
    if(obs.state==='incompatible')return 'OBS 版本过旧：需要 28 及以上，推荐 31+（支持 SetRecordDirectory 与 SplitRecordFile）'
    if(!contestClean&&!(labelTouched&&labelClean))return '未填写赛事名称，无法开始录像'
    if(noCamera)return '未检测到摄像头，无法开始录制'
    if(!cameraValid)return cameraInvalid?'上次选择的摄像头已不可用，未自动更换：请重新选择或点“改用当前摄像头”':'请选择摄像头'
    if(!monitorValid)return monitorId?'所选显示器已不存在，请重新选择':'请选择显示器'
    if(!durationOk)return '总时长必须在 1 到 4320 分钟之间（1 分钟–72 小时）'
    if(!segmentOk)return '分段间隔必须在 1 到 1440 分钟之间'
    if(snap.paths&&!snap.paths.writable)return snap.paths.writable_error||'保存目录不可写'
    if(snap.paths&&snap.paths.free_ok===false)return '保存目录可用空间不足，请清理磁盘或缩短总时长'
    return ''
  },[isTauri(),snap,obs,contestClean,labelTouched,labelClean,noCamera,cameraValid,cameraInvalid,monitorValid,monitorId,durationOk,segmentOk])

  const canStartPreview=!working&&!startBlockReason&&['idle','stopped','error'].includes(phase)

  async function refresh(){await invokeOp('refresh',fieldArgs(),'正在重新检测 OBS 与设备…')}
  async function openDownload(){
    if(!isTauri()){setError('请在桌面应用中打开官方下载页面');return}
    try{
      const r:any=await invoke('obs_op',{op:'download_page',args:{}})
      setNotice(r?.note||'已打开 OBS 官方下载页面')
    }catch(e){setError(errText(e))}
  }
  async function runDiagnose(){
    if(!isTauri()){setError('请在桌面应用中运行问题诊断');return}
    if(diagBusy)return
    setDiagBusy(true);setError('')
    try{
      const r:any=await invoke('obs_op',{op:'diagnose',args:ctxArgs(fieldArgs())})
      if(r&&typeof r==='object')setDiag(r as DiagResult)
    }catch(e){setError(errText(e))}
    finally{setDiagBusy(false)}
  }
  async function saveFields(){
    try{await invoke('obs_op',{op:'save_config',args:ctxArgs(fieldArgs())})}catch{/* 开始动作会再次校验并报错 */}
  }
  async function startPreview(){
    setTestOk(false);setConfirmTest(false);setClipData(null);setClipErr('');setFrame('');setFrameAt(0);setFrameErr('')
    setNotice('')
    await saveFields()
    await invokeOp('preview_start',fieldArgs(),'正在准备 OBS 专属配置并启动预览…')
  }
  async function stopPreview(){setConfirmTest(false);await invokeOp('preview_stop',fieldArgs(),'正在停止预览…')}
  async function startTest(){
    setConfirmTest(false);setTestOk(false)
    await invokeOp('test_start',fieldArgs(),'正在录制约 5 秒测试短片…')
  }
  async function retest(){
    setTestOk(false);setClipData(null);setClipErr('');setFrameErr('')
    await invokeOp('preview_start',fieldArgs(),'正在重新预览…')
  }
  async function startFormal(){
    await invokeOp('record_start',fieldArgs(),'正在开始正式录制…')
  }
  async function stopFormal(){
    await invokeOp('record_stop',fieldArgs(),'正在保存并封存…')
  }
  async function resetSession(){
    setTestOk(false);setConfirmTest(false);setClipData(null);setClipErr('');setFrame('');setFrameErr('')
    await invokeOp('reset',fieldArgs(),'正在回到待机…')
  }
  async function restartFromError(){
    setTestOk(false);setConfirmTest(false);setClipData(null);setClipErr('');setFrame('');setFrameErr('')
    const ok=await invokeOp('reset',fieldArgs(),'正在重置…')
    if(ok)await startPreview()
  }
  async function openTarget(target:string,path?:string){
    if(!isTauri()){setError('请在桌面应用中打开');return}
    try{await invoke('obs_op',{op:'open_path',args:target?{target}:{path:path??''}})}
    catch(e){setError(errText(e))}
  }
  async function openSystemPlayer(path:string){
    if(!isTauri()){setError('请在桌面应用中打开');return}
    if(!path){setError('缺少要打开的文件路径');return}
    try{await invoke('open_system_player',{path})}
    catch(e){setError(errText(e))}
  }
  function playFile(path:string,name:string){
    if(!isTauri()){setError('请在桌面应用中打开');return}
    setPlayerErr('')
    setPlaying({path,name})
  }
  useEffect(()=>{
    if(!playing)return
    const onKey=(e:KeyboardEvent)=>{if(e.key==='Escape')setPlaying(null)}
    window.addEventListener('keydown',onKey)
    return ()=>window.removeEventListener('keydown',onKey)
  },[playing])
  const mediaSrc=playing&&isTauri()?convertFileSrc(playing.path,'ccbmedia'):''

  return <section className="obs-panel" aria-label="OBS 录像">
    <header className="obs-head">
      <div>
        <h2><Video size={20}/> {title}</h2>
        <p className="obs-sub">新录像统一走 OBS Studio（专属 Profile/场景 <code>CCB-Record</code>，不录麦克风，不改你原有的 OBS 配置）。</p>
      </div>
      <span className={`obs-phase phase-${phase}`}>{phaseText(phase)}</span>
    </header>

    {!isTauri()&&<p role="alert" className="obs-alert">请在 CTF-Astionax中枢 桌面应用中打开 OBS 录像面板。</p>}

    {/* OBS 状态 */}
    <section className={`obs-card obs-obs-card state-${obs?.state??'loading'}`}>
      <div className="obs-card-head">
        <Monitor size={16}/><h3>OBS 状态</h3>
        <span className={`obs-badge ${obs?.ready?'ok':obs?.installed?'warn':'bad'}`}>{obs?.state_text??'正在检测…'}</span>
      </div>
      {obs?.installed?<p className="obs-meta">
        版本 <strong>{obs.version??'未知'}</strong> · {obs.running?'正在运行':'未运行'}
        {obs.connected?' · 已连接 WebSocket':''}
        {obs.connect_attempts!=null&&obs.connect_attempts>1?` · 启动握手已自动重试（GetVersion 尝试 ${obs.connect_attempts} 次）`:''}
      </p>:null}
      {obs?.path?<p className="obs-meta obs-path" title={obs.path}>{obs.path}</p>:null}
      {obs?.installed&&!obs.running&&obs.state==='installed_not_running'?<p className="obs-hint">
        已安装但未运行：点击“开始实时预览”时由中枢使用专属配置 <code>CCB-Record</code> 启动并连接；若 OBS 已在别处运行，请先退出后再试。
      </p>:null}
      {obs?.websocket&&(obs.websocket.enabled||obs.running)?<p className="obs-meta">
        本机 WebSocket：{obs.websocket.enabled?`端口 ${obs.websocket.port??'未知'} · ${obs.websocket.reachable?'可连接':'未响应'}`:'未启用'}
      </p>:null}
      {obs?.installed&&obs.state==='incompatible'?<p role="alert" className="obs-err">{obs.state_text}</p>:null}
      {obs?.error?<p role="alert" className="obs-err">{obs.error}</p>:null}
      <div className="obs-actions">
        {(!obs?.installed||obs?.state==='incompatible')&&<button type="button" className="obs-btn primary" disabled={working} onClick={()=>void openDownload()}>
          <Download size={15}/>下载 OBS（官网）
        </button>}
        <button type="button" className="obs-btn" disabled={working||phase==='recording'||phase==='stopping'||phase==='testing'||phase==='starting'} onClick={()=>void refresh()}>
          <RefreshCw size={15}/>重试检测
        </button>
        <button type="button" className="obs-btn" disabled={diagBusy} onClick={()=>void runDiagnose()} title="本地规则检测 + 修复建议；默认不上传任何预览帧或测试视频画面">
          <AlertTriangle size={15}/>{diagBusy?'诊断中…':'诊断问题'}
        </button>
      </div>
      {obs?.notes?.length?<details className="obs-notes"><summary>当前版本边界说明（未完成项不伪装）</summary>
        <ul>{obs.notes.map(n=><li key={n}>{n}</li>)}</ul>
      </details>:null}
    </section>

    {/* 设备核对（C29）：枚举全部显示器与摄像头，不截断 */}
    <section className="obs-card obs-devices-card">
      <div className="obs-card-head">
        <Monitor size={16}/><h3>设备核对</h3>
        <span className={`obs-badge ${snap?.devices_error||snap?.camera_error||monitors.length===0||cameras.length===0?'warn':(obs?.ready?'ok':'warn')}`}>
          {snap?`显示器 ${monitors.length} 台 · 摄像头 ${cameras.length} 个 · OBS ${obs?.ready?'已就绪':(obs?.state_text||'未就绪')}`:'正在枚举设备…'}
        </span>
      </div>
      {snap?.devices_error?<p role="alert" className="obs-err">显示器枚举异常：{snap.devices_error}</p>:null}
      {snap?.camera_error?<p role="alert" className="obs-err">摄像头枚举异常：{snap.camera_error}</p>:null}
      <div className="obs-device-cols">
        <div>
          <h4>显示器（{monitors.length} 台）</h4>
          {monitors.length?<ul className="obs-device-list">{monitors.map(m=><li key={m.id}>
            <span>{m.label}{m.primary?'（主显示器）':''}</span><small>{m.width}×{m.height} · 坐标 {m.x},{m.y}</small>
          </li>)}</ul>:<p className="obs-hint">未检测到显示器。</p>}
        </div>
        <div>
          <h4>摄像头（{cameras.length} 个）</h4>
          {cameras.length?<ul className="obs-device-list">{cameras.map(c=><li key={c.id}>
            <span>{c.name}{c.built_in?'（内置）':''}</span><small>{c.id}</small>
          </li>)}</ul>:<p className="obs-hint">未检测到摄像头。</p>}
        </div>
      </div>
      <p className="obs-meta">
        OBS 状态：{obs?.ready?'已就绪':(obs?.state_text??'正在检测…')}
        {obs?.connect_attempts!=null&&obs.connect_attempts>1?` · 启动握手已自动重试，GetVersion 共尝试 ${obs.connect_attempts} 次（含首次）`:''}
        {' '}· 已列出全部设备，未截断。
      </p>
    </section>

    {/* 空间与最早耗尽（C30）：按 OBS 实测写入速度与磁盘剩余估算；无数据如实“未知” */}
    <section className="obs-card obs-space-card">
      <div className="obs-card-head">
        <AlertTriangle size={16}/><h3>空间与最早耗尽</h3>
        <span className={`obs-badge ${capacityKnown?(exhaustSooner?'bad':'ok'):'warn'}`}>
          {capacityKnown?(exhaustSooner?'最早耗尽早于授权结束':(earliestMs!=null?'按实测速度估算':'最早耗尽时刻未知')):'未知'}
        </span>
      </div>
      <div className="obs-space-grid">
        <p><span>磁盘剩余</span><strong>{freeBytes!=null?bytes(freeBytes):'未知'}</strong></p>
        <p><span>写入速度</span><strong>{writeBps!=null?`${bytes(writeBps)}/s`:'未知'}</strong></p>
        <p><span>预计可用</span><strong>{capacityKnown?spanText(capacitySec):'未知'}</strong></p>
        <p><span>最早耗尽</span><strong>{earliestMs!=null?dateTimeText(earliestMs):'未知'}</strong></p>
      </div>
      {capacityKnown
        ?<p className="obs-hint">
          按 OBS 实测写入速度{writeBps!=null?`（${bytes(writeBps)}/s）`:''}、当前磁盘剩余{freeBytes!=null?`（${bytes(freeBytes)}）`:''}与 512 MiB 保留余量估算：预计还可用 {spanText(capacitySec)}，
          最早耗尽时刻{earliestMs!=null?`约 ${dateTimeText(earliestMs)}`:'未知（状态未提供 earliest_exhaust_ms）'}。
          {exhaustSooner?'预计早于授权结束耗尽，请尽快清理磁盘或缩短总时长。':'预计可覆盖本次授权时长。'}
        </p>
        :<p className="obs-hint">未在录制，或状态尚无写入速度/容量数据：预计可用时长与最早耗尽时刻如实显示“未知”，不做估算。</p>}
    </section>

    {/* 问题检测与修复建议（V-P0-11） */}
    {diag&&<section className={'obs-card obs-diag-card '+((diag.items?.length??0)===0?'is-ok':'has-issues')}>
      <div className="obs-card-head">
        {((diag.items?.length??0)===0)?<CheckCircle2 size={16}/>:<AlertTriangle size={16}/>}
        <h3>问题检测与 AI 修复建议</h3>
        <span className={'obs-badge '+((diag.ok)?'ok':'warn')}>{diag.summary||'检测完成'}</span>
      </div>
      {((diag.items?.length??0)===0)
        ?<p className="obs-meta">检测通过：OBS、显示器、摄像头、目录与流程状态未发现阻塞问题。</p>
        :<ul className="obs-diag-list">
          {(diag.items??[]).map((it,idx)=><li key={it.code+':'+idx} className={'obs-diag-item sev-'+it.severity}>
            <div><b>{it.title||it.code}</b><span className={'obs-diag-sev '+it.severity}>{it.severity==='error'?'严重':it.severity==='warning'?'警告':'建议'}</span></div>
            {it.detail?<p>{it.detail}</p>:null}
            {it.suggestion?<p className="obs-diag-fix">修复建议：{it.suggestion}</p>:null}
          </li>)}
        </ul>}
      <p className="obs-hint">{diag.privacy||'本地规则诊断，仅使用本机结构化状态/指标；不上传预览帧或测试视频画面。'}</p>
    </section>}

    {/* 录制设置 */}
    <section className="obs-card">
      <div className="obs-card-head">
        <Video size={16}/><h3>录制设置</h3>
        <span className="obs-meta">{locked?'录制流程进行中，参数已锁定':'改动自动保存到本场 recording-obs.json'}</span>
      </div>
      <div className="obs-grid">
        <label className="obs-field">
          <span>显示器</span>
          {monitors.length>1?<select aria-label="显示器" value={monitorId} disabled={locked} onChange={e=>setMonitorId(e.target.value)}>
            {!monitorValid&&monitorId?<option value={monitorId}>（已失效）{monitorId}</option>:null}
            {monitors.map(m=><option key={m.id} value={m.id}>{m.label}</option>)}
          </select>:monitors.length===1?<div className="obs-readonly">{monitors[0].label}</div>:
            <div className="obs-readonly obs-bad">{snap?.devices_error??'未检测到显示器'}</div>}
          {monitor?<small>原生 {monitor.width}×{monitor.height}</small>:null}
          {monitors.length>1&&!monitorValid?<small className="obs-err">所选显示器已不存在，请重新选择</small>:null}
        </label>

        <div className="obs-field">
          <span>摄像头</span>
          {cameras.length>1&&!cameraInvalid?<select aria-label="摄像头" value={cameraId} disabled={locked} onChange={e=>{setCameraId(e.target.value);setCameraInvalid(false)}}>
            {cameras.map(c=><option key={c.id} value={c.id}>{c.name}{c.built_in?'（内置）':''}</option>)}
          </select>:cameras.length>0&&cameraValid?<div className="obs-readonly">{camera?.name??cameraId}{camera?.built_in?'（内置）':''}</div>:
            cameras.length===0?<div className="obs-readonly obs-bad">未检测到摄像头，无法开始录制</div>:null}
          {cameraInvalid&&cameras.length>0?<div className="obs-warnline">
            <small>上次选择的摄像头已不可用（未自动更换）：{cameraId}</small>
            <button type="button" className="obs-link" onClick={()=>{if(defaultCamera){setCameraId(defaultCamera.id);setCameraInvalid(false)}}}>
              改用当前摄像头（{defaultCamera?.name??'默认'}）
            </button>
          </div>:null}
          {snap?.camera_error?<small className="obs-err">{snap.camera_error}</small>:null}
          {!cameraInvalid&&cameras.length===1?<small>仅检测到一个摄像头，默认使用系统内置摄像头</small>:null}
        </div>

        <div className="obs-field">
          <span>总时长（1 分钟–72 小时）</span>
          <div className="obs-duration">
            <input type="number" aria-label="总时长小时" min={0} max={72} step={1} value={hours} disabled={locked}
              onChange={e=>setHours(clampInt(e.target.value,0,72))}/>
            <span>小时</span>
            <input type="number" aria-label="总时长分钟" min={0} max={59} step={1} value={minutes} disabled={locked}
              onChange={e=>setMinutes(clampInt(e.target.value,0,59))}/>
            <span>分钟</span>
          </div>
          {!durationOk?<small className="obs-err">总时长必须在 1 到 4320 分钟之间（1 分钟–72 小时）</small>:
            <small>默认 1 小时；到点由 OBS 自动停止并保存当前段</small>}
        </div>

        <label className="obs-field">
          <span>分段间隔（分钟，1–1440）</span>
          <input type="number" aria-label="分段间隔" min={1} max={1440} step={1} value={segmentMin} disabled={locked}
            onChange={e=>setSegmentMin(clampInt(e.target.value,1,1440))}/>
          {!segmentOk?<small className="obs-err">分段间隔必须在 1 到 1440 分钟之间</small>:
            segmentMin>=totalMin?<small>分段间隔 ≥ 总时长：本次只录一段</small>:
              <small>每 {segmentMin} 分钟自动分段（需 OBS WebSocket 5.5+ 的 SplitRecordFile）</small>}
        </label>

        <label className="obs-field obs-wide">
          <span>文件字样（默认赛事名，可改；开始预览后锁定）</span>
          <input type="text" aria-label="文件字样" value={labelRaw} disabled={locked} maxLength={80}
            placeholder={contestName||'默认取当前赛事名'}
            onChange={e=>{setLabelTouched(true);setLabelRaw(e.target.value)}}/>
          {labelTouched&&!labelRaw.trim()?<small>已清空：将回退为赛事名「{contestClean||'未命名赛事'}」</small>:null}
          {labelRaw!==labelClean?<small className="obs-warnline">
            非法字符已清洗（只保留中英文、数字、_、-，最长 48 字符）：<code>{labelClean||'（空）'}</code>
          </small>:null}
          <small>文件示例：<code>9-10_{labelClean||contestClean||'未命名赛事'}.mp4</code>（测试片在“测试”子目录并加 <code>_测试</code>）</small>
        </label>

        <div className="obs-field obs-wide">
          <span>保存目录（只读，本场默认录像目录）</span>
          <div className="obs-readonly obs-path" title={snap?.paths.session_dir}>{snap?.paths.session_dir||'—'}</div>
          {snap?.paths?<small className={snap.paths.writable?'':'obs-err'}>
            {snap.paths.writable?'目录可写':(snap.paths.writable_error||'目录不可写')}
            {snap.paths.free_bytes!=null?` · 可用 ${bytes(snap.paths.free_bytes)} · 预计需要 ${bytes(snap.paths.required_bytes)}`:''}
            {snap.paths.free_ok===false?' · 空间不足，请清理磁盘或缩短总时长':''}
          </small>:null}
          {snap?.config_error?<small className="obs-err">录像配置读取失败（已用默认值）：{snap.config_error}</small>:null}
          {snap?.config_path?<small>配置保存位置：<code>{snap.config_path}</code></small>:null}
        </div>
      </div>
    </section>

    {/* 流程区 */}
    <section className="obs-card obs-flow-card">
      <div className="obs-card-head">
        <Play size={16}/><h3>录制流程</h3>
        <span className="obs-meta">开始实时预览 → 测试短片回放确认 → 正式开始录制</span>
      </div>

      {error?<p role="alert" className="obs-alert">{friendlyAlert(error)}</p>:null}
      {error&&isNotReadyError(error)?<p className="obs-hint">OBS 正在启动中：稍候数秒后点击上方“重试检测”，或再次点击“开始实时预览”（重试按钮已保留）；GetVersion 遇到代码 207 会自动退避重试约 12 秒，无需重启中枢。</p>:null}
      {notice?<p className="obs-notice">{notice}</p>:null}
      {session?.error?<p role="alert" className="obs-alert">{friendlyAlert(session.error)}</p>:null}
      {session?.warnings?.length?<ul className="obs-warnings">
        {session.warnings.map(w=><li key={w}><AlertTriangle size={14}/><span>{w}</span></li>)}
      </ul>:null}

      {['idle','stopped','error'].includes(phase)&&!working?<div className="obs-stage">
        {phase==='stopped'?<div className="obs-saved">
          <h4><CheckCircle2 size={16}/> 录制已保存</h4>
          <p className="obs-meta">已录制 {clock(session?.elapsed_ms??0)} · 共 {playableFiles.length} 段 · 点击文件名即可在中枢内回放 · 文件清单：
            <code>{session?.manifest_path??'本场目录\\recording-session.json'}</code></p>
          {playableFiles.length?<ul className="obs-filelist obs-playlist">
            {playableFiles.map(f=><li key={f.path}>
              <button type="button" className="obs-playlink" title="在中枢内回放" onClick={()=>playFile(f.path,f.name)}>
                <Play size={13}/><span>{f.name}</span>
              </button>
              {f.bytes!=null?<span className="obs-filemeta"> · {bytes(f.bytes)}</span>:null}
              <button type="button" className="obs-link" onClick={()=>void openSystemPlayer(f.path)}>系统播放器</button>
            </li>)}
          </ul>:<p className="obs-hint">未找到已封存的成片路径：请打开保存目录查看：<code>{session?.session_dir??'—'}</code></p>}
          <div className="obs-actions">
            <button type="button" className="obs-btn primary" disabled={working} onClick={()=>void resetSession()}>
              <RotateCcw size={15}/>开始新的录制
            </button>
            <button type="button" className="obs-btn" disabled={working} onClick={()=>void openTarget('session_dir')}>
              <FolderOpen size={15}/>打开保存目录
            </button>
          </div>
        </div>:null}

        {phase==='error'?<div className="obs-errorbox">
          <h4><AlertTriangle size={16}/> 录制异常</h4>
          <p>{friendlyAlert(session?.error??error??'录制流程出现异常，请重试')}</p>
          {session?.segments?.some(s=>s.status==='interrupted'||s.status==='rename_failed')?<p className="obs-meta">
            {session.segments.filter(s=>s.status==='interrupted'||s.status==='rename_failed').map(s=><span key={s.index}>
              第 {s.index} 段（{s.status==='interrupted'?'中断':'封存失败'}）：临时文件 <code>{s.temp_path??'（未知）'}</code>{' '}
            </span>)}
            已保留，未删除。
          </p>:null}
          {playableFiles.length?<div>
            <p className="obs-meta">已封存成片（点击文件名在中枢内回放）：</p>
            <ul className="obs-filelist obs-playlist">
              {playableFiles.map(f=><li key={f.path}>
                <button type="button" className="obs-playlink" title="在中枢内回放" onClick={()=>playFile(f.path,f.name)}>
                  <Play size={13}/><span>{f.name}</span>
                </button>
                {f.bytes!=null?<span className="obs-filemeta"> · {bytes(f.bytes)}</span>:null}
                <button type="button" className="obs-link" onClick={()=>void openSystemPlayer(f.path)}>系统播放器</button>
              </li>)}
            </ul>
          </div>:null}
          <div className="obs-actions">
            <button type="button" className="obs-btn primary" disabled={working||!!startBlockReason} onClick={()=>void restartFromError()}>
              <RefreshCw size={15}/>重新开始预览
            </button>
            <button type="button" className="obs-btn" disabled={working} onClick={()=>void openTarget('session_dir')}>
              <FolderOpen size={15}/>打开保存目录
            </button>
            <button type="button" className="obs-btn" disabled={working} onClick={()=>void resetSession()}>
              <RotateCcw size={15}/>重置为待机
            </button>
          </div>
        </div>:null}

        {phase!=='stopped'&&phase!=='error'?<div className="obs-idlebox">
          <p className="obs-meta">开始前会校验 OBS 就绪、显示器/摄像头仍存在、总时长与分段合法、保存目录可写且空间足够；校验失败不会启动 OBS 录制。</p>
          {startBlockReason?<p className="obs-hint obs-warn">{startBlockReason}</p>:null}
          <div className="obs-actions">
            <button type="button" className="obs-btn primary big" disabled={!canStartPreview||working} onClick={()=>void startPreview()}>
              {working?<Loader2 size={16} className="obs-spin"/>:<Play size={16}/>}开始实时预览
            </button>
          </div>
        </div>:null}
      </div>:null}

      {working&&!['preview','recording','stopping'].includes(phase)?<div className="obs-busy" role="status">
        <Loader2 size={16} className="obs-spin"/><span>{busy}</span>
      </div>:null}

      {phase==='preview'?<div className="obs-stage">
        <div className="obs-preview">
          {frame?<img src={frame} alt="OBS 实时预览画面"/>:<div className="obs-preview-empty">
            <Loader2 size={20} className="obs-spin"/><span>正在从 OBS 获取预览画面…</span>
          </div>}
          <div className="obs-preview-info">
            <span><Monitor size={13}/> {monitor?.label??session?.monitor_label??'—'}</span>
            <span><Camera size={13}/> {camera?.name??session?.camera_name??'—'}</span>
            <span>场景 <code>{session?.preview_source||'CCB 录制'}</code></span>
            {frameAt?<span>最近刷新 {timeOfDay(frameAt)}</span>:null}
          </div>
        </div>
        {frameErr?<p role="alert" className="obs-alert">预览画面获取失败：{frameErr}</p>:null}
        <p className="obs-hint">请确认小窗里屏幕完整清晰、摄像头画面正常。预览来自 OBS 专属场景（每约 1 秒刷新一帧），此时尚未开始录制，也不会写正式文件。</p>
        {confirmTest?<div className="obs-confirm" role="alert">
          <strong><AlertTriangle size={15}/> 即将录制约 5 秒测试视频，请检查画面</strong>
          <p>测试片保存到 <code>{session?.test_dir??'本场目录\\测试'}</code>，文件名带 <code>_测试</code>，不计入总时长与正式录像。</p>
          <div className="obs-actions">
            <button type="button" className="obs-btn primary" disabled={working} onClick={()=>void startTest()}>
              <Video size={15}/>开始录制测试片
            </button>
            <button type="button" className="obs-btn" disabled={working} onClick={()=>setConfirmTest(false)}>取消</button>
          </div>
        </div>:null}
        <div className="obs-actions">
          <button type="button" className="obs-btn primary big" disabled={working} onClick={()=>setConfirmTest(true)}>
            <CheckCircle2 size={16}/>预览没问题，开始测试
          </button>
          <button type="button" className="obs-btn" disabled={working} onClick={()=>void refresh()}>
            <AlertTriangle size={15}/>有问题，重新检测
          </button>
          <button type="button" className="obs-btn" disabled={working} onClick={()=>void stopPreview()}>停止预览</button>
        </div>
      </div>:null}

      {phase==='testing'?<div className="obs-stage obs-busy" role="status">
        <Loader2 size={18} className="obs-spin"/>
        <span>正在录制约 5 秒测试视频，请检查画面…（不启动总时长/分段计时，不隐藏到托盘）</span>
      </div>:null}

      {phase==='tested'?<div className="obs-stage">
        <div className="obs-test-result">
          <h4><CheckCircle2 size={16}/> 测试短片已生成 — 请回放确认</h4>
          {clipData?<video className="obs-video" controls autoPlay playsInline src={clipData.data_url}/>:
            clipErr?<p role="alert" className="obs-alert">测试短片回放加载失败：{clipErr}</p>:
              <div className="obs-preview-empty"><Loader2 size={18} className="obs-spin"/><span>正在加载测试短片…</span></div>}
          <p className="obs-meta">
            文件：<code>{session?.test_clip?.file_name??'—'}</code>
            {session?.test_clip?<span> · {bytes(session.test_clip.bytes)}</span>:null}
          </p>
          <p className="obs-meta obs-path" title={session?.test_clip?.path}>{session?.test_clip?.path}</p>
          {clipErr?<p className="obs-hint">若内嵌回放被系统策略拦截，可点“用系统播放器打开”查看实际测试文件。</p>:null}
        </div>
        <div className="obs-actions">
          <button type="button" className="obs-btn" disabled={working} onClick={()=>void openSystemPlayer(session?.test_clip?.path??'')}>
            <FolderOpen size={15}/>用系统播放器打开
          </button>
          <button type="button" className="obs-btn" disabled={working} onClick={()=>void retest()}>
            <RefreshCw size={15}/>重测
          </button>
          <button type="button" className="obs-btn primary" disabled={working||testOk} onClick={()=>setTestOk(true)}>
            <CheckCircle2 size={15}/>{testOk?'已确认测试无误':'测试无误'}
          </button>
        </div>
        {testOk?<div className="obs-final">
          <p><strong>即将正式开始录制：{session?.title||title}</strong></p>
          <p className="obs-meta">总时长 {Math.floor((session?.duration_min??totalMin)/60)} 小时 {(session?.duration_min??totalMin)%60} 分钟，
            每 {session?.segment_min??segmentMin} 分钟分段
            {(session?.segment_min??segmentMin)>=(session?.duration_min??totalMin)?'（本次只录一段）':''}；
            正式计时从 OBS 确认开始录制时重新计算，不含测试片时间。</p>
          <div className="obs-actions">
            <button type="button" className="obs-btn primary big" disabled={working} onClick={()=>void startFormal()}>
              <Video size={16}/>正式开始录制
            </button>
            <button type="button" className="obs-btn" disabled={working} onClick={()=>setTestOk(false)}>返回重看</button>
          </div>
        </div>:null}
      </div>:null}

      {phase==='starting'?<div className="obs-stage obs-busy" role="status">
        <Loader2 size={18} className="obs-spin"/><span>正在开始正式录制…</span>
      </div>:null}

      {(phase==='recording'||phase==='stopping')&&session?<div className="obs-stage obs-recording">
        <div className="obs-rec-head">
          <span className="obs-rec-dot"/> <strong>{session.title||title}</strong>
          <span className="obs-phase phase-recording">{phase==='stopping'?'正在保存…':'录制中'}</span>
        </div>
        <div className="obs-timers">
          <div><span>已录</span><strong>{clock(session.elapsed_ms)}</strong></div>
          <div><span>剩余</span><strong>{clock(session.remaining_ms)}</strong></div>
          <div><span>当前第</span><strong>{session.segment_index||1} 段</strong></div>
        </div>
        <div className="obs-progress" aria-hidden="true">
          <div className="obs-progress-bar" style={{width:`${Math.min(100,Math.max(0,(session.elapsed_ms/Math.max(1,session.duration_min*60000))*100))}%`}}/>
        </div>
        <p className="obs-meta">
          {session.segment_min<session.duration_min
            ?<>本段已录 {clock(session.segment_elapsed_ms)} · 距下次分段 {clock(session.next_split_ms)}</>
            :<>分段间隔 ≥ 总时长：本次只录一段</>}
          {' '}· 输出 {session.session_dir??'—'}
        </p>
        <p className="obs-meta">本段按实际开始/结束时间重命名为 <code>开始-结束_{effectiveLabel}.mp4</code>；旁路清单 <code>recording-session.json</code> 同步记录。</p>
        <div className="obs-actions">
          <button type="button" className="obs-btn danger big" disabled={working||phase==='stopping'} onClick={()=>void stopFormal()}>
            {working||phase==='stopping'?<Loader2 size={16} className="obs-spin"/>:<Square size={16}/>}
            {working||phase==='stopping'?'正在保存…':'结束录制'}
          </button>
        </div>
        {working?<p className="obs-hint" role="status"><Loader2 size={14} className="obs-spin"/> {busy}</p>:null}
      </div>:null}
    </section>

    {playing&&<div className="obs-modal-backdrop" onClick={()=>setPlaying(null)}>
      <div className="obs-modal" role="dialog" aria-modal="true" aria-label={`回放 ${playing.name}`} onClick={e=>e.stopPropagation()}>
        <header className="obs-modal-head">
          <h3><Play size={16}/> 中枢内回放：{playing.name}</h3>
          <button type="button" className="obs-btn" onClick={()=>setPlaying(null)}>关闭</button>
        </header>
        <video
          key={playing.path}
          className="obs-video obs-modal-video"
          controls
          autoPlay
          playsInline
          src={mediaSrc}
          onError={()=>setPlayerErr('中枢内回放加载失败：文件可能不是浏览器可解码的 MP4/H.264，可点“用系统播放器打开”。')}
        />
        {playerErr?<p role="alert" className="obs-alert">{playerErr}</p>:null}
        <p className="obs-meta obs-path" title={playing.path}>{playing.path}</p>
        <div className="obs-actions">
          <button type="button" className="obs-btn primary" onClick={()=>void openSystemPlayer(playing.path)}>
            <FolderOpen size={15}/>用系统播放器打开
          </button>
          <button type="button" className="obs-btn" onClick={()=>setPlaying(null)}>关闭</button>
        </div>
      </div>
    </div>}
  </section>
}

export default ObsRecordingPanel
