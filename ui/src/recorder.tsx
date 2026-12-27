import {useEffect,useState} from 'react'
import {invoke,isTauri} from '@tauri-apps/api/core'
import {Video,Square,FileCheck} from 'lucide-react'
import {pathName} from './archive'
import './obs.css'
type State={state:string;warning?:boolean;remaining_seconds?:number|null}
type Status={remaining_seconds:number;ending_soon:boolean;capacity_seconds:number|null;written:number;space_risk:boolean;writing:boolean;directory:string;frames:number;media_us:number;sealed:number;available:number;elapsed_ms:number;warnings:string[];state:string;camera_state:string|null;camera_written:number;camera_frames:number;camera_sealed:number}
type TestClip={directory:string;files:string[];screen_file:string|null;camera_file:string|null;bytes:number;seconds:number;elapsed_ms:number;generated_ms:number;opened:boolean;warnings?:string[]}
type Panel={available:number|null;disk_error:string|null;screens:string[];cameras:string[];camera_error:string|null;encoder:string|null;destination:string|null;last:Status|null;busy:boolean;error:string|null;test_running:boolean;test_state:string|null;test_elapsed_ms:number;test_clip:TestClip|null;test_error:string|null;test_dir:string|null;preview_running:boolean;preview_available:boolean;preview_error:string|null}
const causes={missing_media:'原片缺失',missing_seal:'缺少封存记录',invalid_seal:'封存记录损坏'}
type CameraAudit={segments?:number;verified?:number;missing_seals?:string[];invalid_seals?:string[];unsealed?:string[];gaps?:{previous_end_us:number;next_start_us:number}[];bytes?:number;end_us?:number;finalized?:boolean;needs_review?:boolean;warnings?:string[]}
type Audit={
 unverified_ranges:{file:string;start_us:number;end_us:number;reason:keyof typeof causes}[]
 tail:{start_us:number;observed_us:number}|null
 progress:{samples:number;max_drop:number;max_dup:number|null;last_media_us:number|null;regressions:number;damaged:boolean}|null
 needs_review:boolean;segments:number;end_us:number;continuous_us:number;unsealed:string[];gaps:{previous_end_us:number;next_start_us:number}[];partial:boolean;finalized:boolean;warnings:string[];missing_seals:string[];invalid_seals:string[];extra_seals:string[];started_ms:number;verified:{file:string;start_us:number;end_us:number;bytes:number}[]
 parts:string[];view?:string;camera?:CameraAudit}
function fillTestClip(v:any):TestClip|null{
 if(!v||typeof v!=='object'||typeof v.directory!=='string')return null
 const arr=(x:unknown):string[]=>Array.isArray(x)?x.filter((s:unknown):s is string=>typeof s==='string'):[]
 return {directory:v.directory,files:arr(v.files),screen_file:typeof v.screen_file==='string'?v.screen_file:null,camera_file:typeof v.camera_file==='string'?v.camera_file:null,bytes:Number(v.bytes)||0,seconds:Number(v.seconds)||5,elapsed_ms:Number(v.elapsed_ms)||0,generated_ms:Number(v.generated_ms)||0,opened:!!v.opened,warnings:arr(v.warnings)}
}
function fillPanel(v:any):Panel{
 const s=v?.last&&typeof v.last==='object'?v.last:null
 return {
  available:v?.available??null,disk_error:v?.disk_error??null,
  screens:Array.isArray(v?.screens)?v.screens.filter((x:unknown)=>typeof x==='string'):[],
  cameras:Array.isArray(v?.cameras)?v.cameras.filter((x:unknown)=>typeof x==='string'):[],
  camera_error:v?.camera_error??null,encoder:v?.encoder??null,destination:v?.destination??null,
  busy:!!v?.busy,error:v?.error??null,
  test_running:!!v?.test_running,test_state:typeof v?.test_state==='string'?v.test_state:null,test_elapsed_ms:Number(v?.test_elapsed_ms)||0,
  test_clip:fillTestClip(v?.test_clip),test_error:typeof v?.test_error==='string'?v.test_error:null,
  test_dir:typeof v?.test_dir==='string'?v.test_dir:null,
  preview_running:!!v?.preview_running,preview_available:!!v?.preview_available,preview_error:typeof v?.preview_error==='string'?v.preview_error:null,
  last:s?{remaining_seconds:Number(s.remaining_seconds)||0,ending_soon:!!s.ending_soon,capacity_seconds:s.capacity_seconds??null,written:Number(s.written)||0,space_risk:!!s.space_risk,writing:!!s.writing,directory:String(s.directory??''),frames:Number(s.frames)||0,media_us:Number(s.media_us)||0,sealed:Number(s.sealed)||0,available:Number(s.available)||0,elapsed_ms:Number(s.elapsed_ms)||0,warnings:Array.isArray(s.warnings)?s.warnings.filter((x:unknown)=>typeof x==='string'):[],state:String(s.state??''),camera_state:typeof s.camera_state==='string'?s.camera_state:null,camera_written:Number(s.camera_written)||0,camera_frames:Number(s.camera_frames)||0,camera_sealed:Number(s.camera_sealed)||0}:null
 }
}
function fillAudit(v:any):Audit{
 const arr=(x:unknown):any[]=>Array.isArray(x)?x:[]
 return {
  unverified_ranges:arr(v?.unverified_ranges),tail:v?.tail&&typeof v.tail==='object'?v.tail:null,
  progress:v?.progress&&typeof v.progress==='object'?v.progress:null,
  needs_review:!!v?.needs_review,segments:Number(v?.segments)||0,end_us:Number(v?.end_us)||0,
  continuous_us:Number(v?.continuous_us)||0,unsealed:arr(v?.unsealed),gaps:arr(v?.gaps),
  partial:!!v?.partial,finalized:!!v?.finalized,warnings:arr(v?.warnings).filter((x:unknown)=>typeof x==='string'),
  missing_seals:arr(v?.missing_seals),invalid_seals:arr(v?.invalid_seals),extra_seals:arr(v?.extra_seals),
  started_ms:Number(v?.started_ms)||0,verified:arr(v?.verified),
  parts:Array.isArray(v?.parts)?v.parts.filter((x:unknown)=>typeof x==='string'):['screen'],
  view:typeof v?.view==='string'?v.view:undefined,
  camera:v?.camera&&typeof v.camera==='object'?v.camera as CameraAudit:undefined
 }
}
function mediaTime(us:number){
 const ms=Math.floor(us/1000)
 const hms=[Math.floor(ms/3600000),Math.floor(ms/60000)%60,Math.floor(ms/1000)%60]
 return hms.map(v=>String(v).padStart(2,'0')).join(':')+'.'+String(ms%1000).padStart(3,'0')
}
const labels:Record<string,string>={idle:'未启动',waiting:'等待首帧',recording:'录制中',finishing:'正在封段',stopped:'已结束',lost:'状态失联',review:'需要复核',unknown:'状态未知'}
const cameraLabels:Record<string,string>={recording:'录制中',stopped:'已停止',failed:'失败'}
export function useRecording(){
 const [signal,update]=useState<State>({state:'idle'})
 const query=(open=false)=>{
  if(!isTauri()){if(open)update({state:'unknown'});return}
  invoke<State>('recording_panel',{open}).then(update).catch(()=>update({state:'unknown',warning:true}))
 }
 useEffect(()=>{query();const timer=setInterval(()=>query(),4000);return()=>clearInterval(timer)},[])
 return {label:labels[signal.state]??labels.unknown,open:()=>query(true),alert:signal.warning,remaining:signal.remaining_seconds,active:signal.state==='recording'}
}
export function Recorder(){
 const [auditing,inspecting]=useState(false)
 const [info,set]=useState<Panel>(),[screen,choose]=useState(''),[camera,setCamera]=useState(''),[minutes,limit]=useState(180),[busy,working]=useState(false),[error,warn]=useState(''),[audit,setAudit]=useState<Audit>()
 const cameras=info?.cameras??[]
 const cameraKey=cameras.join('\n')
 useEffect(()=>{
   if(busy)return
   let live=true
   const refresh=()=>invoke<Panel>('recorder',{op:'status',screen:'',minutes:1,camera}).then(v=>{if(live)set(fillPanel(v))}).catch(e=>{if(live)warn(String(e))})
   refresh()
   const timer=setInterval(refresh,1000)
   return()=>{live=false;clearInterval(timer)}
 },[busy,camera])
 useEffect(()=>{setCamera(prev=>{
   if(!cameras.length)return ''
   if(cameras.includes(prev))return prev
   return cameras[0]
 })},[cameraKey])
 async function request(op:string){
   working(true);inspecting(op==='audit');warn('');setAudit(undefined)
   try{
     const data=await invoke<any>('recorder',{op,screen:op==='cameras'?'':screen,minutes:op==='start'?minutes:1,camera})
     if(data&&typeof data==='object'&&'segments' in data)setAudit(fillAudit(data))
     else if(data&&typeof data==='object')set(fillPanel(data))
   }catch(e){warn(String(e))}
   finally{working(false);inspecting(false)}
 }
 const s=info?.last,recording=info?.busy
 const previewRunning=!!info?.preview_running,testRunning=!!info?.test_running,testClip=info?.test_clip??null
 const state=info?.error?'review':s?.state??(recording?'waiting':'idle')
 const ready=!!(info?.encoder&&info.destination&&info.available!==null&&info.available!==undefined&&info.available>=536870912&&info.screens.includes(screen)&&camera&&cameras.includes(camera)&&Number.isInteger(minutes)&&minutes>=1&&minutes<=1440)
 const checks=[
  {ok:!!info?.encoder,text:info?.encoder?'FFmpeg 已选择（将使用其同目录 ffplay 做预览）':'尚未选择 FFmpeg'},
  {ok:!!info?.destination,text:info?.destination?'保存目录已选择':'尚未选择保存目录'},
  {ok:!!info?.screens.includes(screen),text:info?.screens.includes(screen)?'显示器已选择':'尚未选择显示器'},
  {ok:!!(camera&&cameras.includes(camera)),text:camera&&cameras.includes(camera)?'前置摄像头已选择':'尚未选择可用摄像头'},
  {ok:Number.isInteger(minutes)&&minutes>=1&&minutes<=1440,text:'授权时长 1–1440 分钟'},
  {ok:info?.available!=null&&info.available>=536870912,text:info?.available!=null?(info.available>=536870912?'磁盘可用空间不少于 512 MiB':'磁盘可用空间不足 512 MiB，请更换目录'):'尚未读取磁盘可用空间'}
 ]
 const parts=audit?.parts??['screen']
 const hasCamera=parts.includes('camera')
 const cam=audit?.camera
 const camWarnings=cam?[...new Set((cam.warnings??[]).filter(Boolean))].filter(v=>!audit!.warnings.includes(v)):[]
 return <main className="recorder">
   <header><h1><Video/> 屏幕与摄像头录像</h1><strong className={state==='recording'?'live':''}>{labels[state]??labels.unknown}</strong></header>
   <p>屏幕 + 前置摄像头同步录制，两路独立文件，无声音。每小时连续分段，录制期间请保留本窗口，可最小化。</p>
   {(error||info?.error)&&<p role="alert">{error||info?.error}</p>}
   {s?.warnings.map(v=><p role="alert" key={v}>{v}</p>)}
   {s?.camera_state==='failed'&&!(s.warnings??[]).some(v=>v.includes('摄像头'))&&<p role="alert">摄像头录制中断：屏幕录像已保留，本次标记为待复核。请保留原目录并核验已有录像。</p>}
   {info?.camera_error&&<p role="alert">{info.camera_error}</p>}
   {info?.disk_error&&<p role="alert">无法使用当前目录。{info.disk_error}</p>}
   {info?.available!=null&&!recording&&<p role={info.available<536870912?'alert':undefined}>可用 {(info.available/1073741824).toFixed(2)} GiB　{info.available<536870912?'空间不足，请更换目录。':'保留 512 MiB 用于封段。'}</p>}
   <fieldset disabled={busy||recording}>
   <div className="row"><button onClick={()=>request('encoder')}>选择 FFmpeg</button><small>{info?.encoder?pathName(info.encoder):'选择可信的 ffmpeg.exe'}</small></div>
   <div className="row"><button onClick={()=>request('destination')}>保存目录</button><small>{info?.destination?pathName(info.destination):'请选择档案工作区之外的目录'}</small></div>
   <label>显示器<select aria-label="显示器" value={screen} onChange={e=>choose(e.target.value)}>
   <option value="">请选择要录制的屏幕</option>{info?.screens.map(name=><option value={name} key={name}>{name}</option>)}</select></label>
   <div className="camera-control">
     <label>前置摄像头<select aria-label="前置摄像头" value={camera} onChange={e=>setCamera(e.target.value)}>
       <option value="">请选择前置摄像头</option>
       {cameras.map(name=><option value={name} key={name}>{name}</option>)}
     </select></label>
     <button type="button" disabled={busy||recording} onClick={()=>request('cameras')}>刷新设备</button>
   </div>
   {info&&info.encoder&&!cameras.length&&!info.camera_error&&<p className="camera-note">未检测到摄像头：请确认电脑前置摄像头已连接，并允许应用使用摄像头</p>}
   <label>授权时长上限（分钟）<input type="number" min="1" max="1440" step="1" value={minutes||''} onChange={e=>limit(Number(e.target.value))}/></label>
   </fieldset>
   <section className="rec-steps" aria-label="录制流程">
     <h2>录制流程</h2>
     <ol>
       <li className={ready?'done':''}>1. 选择 FFmpeg、保存目录、显示器与前置摄像头并完成就绪校验</li>
       <li className={previewRunning||testClip||recording?'done':''}>2. 实时预览：用所选 FFmpeg 的 ffplay 独立窗口确认屏幕与摄像头画面{previewRunning?'（预览中）':''}</li>
       <li className={testClip?'done':''}>3. 录制 5 秒测试短片并回放确认（写入独立测试子目录，不进正式分段）</li>
       <li className={recording?'done':''}>4. 正式录制：屏幕与摄像头分别写入 {info?.destination?pathName(info.destination)+' 下 CCB-recording-* 目录':'保存目录下 CCB-recording-* 目录'}，每小时封段，可随时核验</li>
     </ol>
     <p className="rec-hint">保存目录：{info?.destination?pathName(info.destination):'未选择'}　测试短片目录：{info?.test_dir?pathName(info.test_dir):'保存目录/测试短片'}</p>
     <p className="rec-hint">文件命名：正式录像目录内为 segment-000000.mkv（屏幕）与 camera/camera-000000.mkv（摄像头）；测试短片只写入「测试短片」子目录，不进入正式录像分段。</p>
   </section>
   <section className="rec-ready" aria-label="就绪校验">
     <h2>就绪校验</h2>
     <ul>{checks.map((c,i)=><li key={i} data-ok={c.ok}>{c.ok?'✓':'✗'} {c.text}</li>)}</ul>
   </section>
   <section className="rec-preview" aria-label="实时预览">
     <h2>实时预览</h2>
     <p>使用所选 FFmpeg 同目录的 ffplay.exe 打开屏幕与摄像头两个独立预览窗口（不含声音）；关闭预览窗口或点“停止预览”即结束，开始录制或测试短片前会自动停止预览。</p>
     {info?.encoder&&!info.preview_available&&<p className="rec-note">所选的 FFmpeg 目录中未找到 ffplay.exe：仅支持包含 ffplay 的完整 FFmpeg 构建，实时预览不可用；仍可录制 5 秒测试短片确认画面。</p>}
     {info?.preview_error&&<p role="alert">{info.preview_error}</p>}
     <div className="actions">
       {previewRunning?<button type="button" disabled={busy||recording||testRunning} onClick={()=>request('preview_stop')}>停止预览</button>:
         <button type="button" disabled={busy||recording||testRunning||!ready} onClick={()=>request('preview_start')}>开始实时预览</button>}
       {previewRunning&&<span className="rec-hint">预览窗口运行中</span>}
     </div>
   </section>
   <section className="rec-test" aria-label="测试短片">
     <h2>测试短片（5 秒）</h2>
     <p>屏幕 + 前置摄像头同步录制 5 秒，写入独立的 {info?.test_dir?pathName(info.test_dir):'保存目录/测试短片'} 目录；完成后提示路径并自动尝试打开回放，不会污染正式录像分段。</p>
     {testRunning&&<p role="status">正在录制 5 秒测试短片…{info?.test_elapsed_ms?`（已运行 ${(info.test_elapsed_ms/1000).toFixed(1)} 秒${info.test_state?'，状态 '+info.test_state:''}）`:''}</p>}
     {info?.test_error&&<p role="alert">{info.test_error}　请核对设备后点击“重试测试短片”。</p>}
     {testClip&&<div className="rec-test-result">
       <p role="status">{testClip.opened?'已生成可回放测试片，并已尝试打开回放。':'已生成可回放测试片。'}（{testClip.seconds} 秒，{(testClip.bytes/1048576).toFixed(2)} MiB）</p>
       <p className="path">{pathName(testClip.directory)}</p>
       {testClip.screen_file&&<p className="path">屏幕：{pathName(testClip.screen_file)}</p>}
       {testClip.camera_file&&<p className="path">摄像头：{pathName(testClip.camera_file)}</p>}
       <button type="button" disabled={busy||recording||testRunning} onClick={()=>request('open_test_clip')}>打开测试片回放</button>
     </div>}
     <div className="actions">
       <button type="button" disabled={busy||recording||testRunning||!ready} onClick={()=>request('test_clip')}>{testClip||info?.test_error?'重试测试短片':'录制 5 秒测试短片'}</button>
     </div>
   </section>
   <div className="actions">
   {recording?<button className="primary" disabled={busy||state==='finishing'} onClick={()=>request('stop')}><Square/>停止并封段</button>:
     <button className="primary" disabled={busy||!ready||testRunning} onClick={()=>request('start')}><Video/>开始录像（屏幕 + 前置摄像头）</button>}
   <button disabled={busy||recording||testRunning} onClick={()=>request('audit')}><FileCheck/>核验已有录像</button></div>
   {s&&<><p>已运行 {Math.floor(s.elapsed_ms/1000)} 秒　{s.frames} 帧　已封存 {s.sealed} 段　剩余 {(s.available/1073741824).toFixed(1)} GiB</p><p className="path">{pathName(s.directory)}</p></>}
   {s&&recording&&state==='recording'&&<p role={s.ending_soon?'alert':'status'}>授权剩余 {Math.ceil(s.remaining_seconds/60)} 分钟以内（{s.remaining_seconds} 秒）。{s.ending_soon?'到时将自动停止并封段，继续录制需重新确认。':''}</p>}
   {s&&(recording||s.camera_state)&&<div className="dual-status">
     <p>屏幕：{state==='recording'?'录制中':(labels[state]??labels.unknown)} · 已写入 {(s.written/1048576).toFixed(1)} MiB</p>
     {s.camera_state&&<p>摄像头：{cameraLabels[s.camera_state]??labels.unknown} · 已写入 {(s.camera_written/1048576).toFixed(1)} MiB</p>}
   </div>}
   {s&&recording&&<p>{s.capacity_seconds==null?'采样中，10 秒后按平均写入速度估算容量。':'按平均写入速度估算还可保存约 '+Math.floor(s.capacity_seconds/60)+' 分钟。'}</p>}
   {s?.space_risk&&recording&&<p role="alert">预计空间不足以录到授权结束。请检查磁盘可用容量，保留所有已录原片。</p>}
   {auditing&&<p role="status">选择会话后将逐段读取原片，核对摘要和时间。大文件需要更长时间，请保留原目录。</p>}
   {audit&&<section className="audit">
    <p role={audit.needs_review?'alert':'status'}>{audit.needs_review?'需人工复核':'文件摘要核对通过'}　已核验 {audit.segments} 段。请另行核对画面。</p>
    <p>本次录像：{hasCamera?'屏幕 + 摄像头':'仅屏幕（旧录像）'}</p>
    {hasCamera&&<div className="camera-audit">
      {cam?<>
        <p>摄像头核验　已核验 {cam.verified??0} / {cam.segments??0} 段{cam.finalized===false?'　未完成封存':''}{cam.needs_review?'　需人工复核':''}</p>
        {camWarnings.map(v=><p key={v}>{v}</p>)}
      </>:<p role="alert">摄像头核验结果缺失，需人工复核。</p>}
    </div>}
    <p>从起点连续核验至 {mediaTime(audit.continuous_us)}{audit.end_us!==audit.continuous_us?'　最后核验位置 '+mediaTime(audit.end_us):''}</p>
    <p>开始于 {new Date(audit.started_ms).toLocaleString('zh-CN')}　{audit.finalized?'已结束并封存':'无完整封存或结束记录'}</p>
    {audit.gaps.map((g,i)=><p key={i}>时间{g.next_start_us>g.previous_end_us?'缺口':'重叠'}　{mediaTime(Math.min(g.previous_end_us,g.next_start_us))} 至 {mediaTime(Math.max(g.previous_end_us,g.next_start_us))}</p>)}
    {audit.unverified_ranges.map(v=><p key={v.file}>未核验时段　{mediaTime(v.start_us)} 至 {mediaTime(v.end_us)}　{causes[v.reason]} · {v.file}</p>)}
    {audit.tail&&<p>末尾待查　{mediaTime(audit.tail.start_us)} 至 {mediaTime(audit.tail.observed_us)}。统计时间超过分段清单，不能据此确认已有画面。</p>}
    {audit.progress&&audit.progress.samples>0?<p>过程统计　{audit.progress.samples} 条　报告丢帧最多 {audit.progress.max_drop??0} 帧　重复帧{audit.progress.max_dup==null?'未知':'最多 '+audit.progress.max_dup+' 帧'}{(audit.progress.regressions??0)>0?'　时间或帧数回退 '+audit.progress.regressions+' 次':''}</p>:<p>无可用过程统计，丢帧及重复帧未知。</p>}
    {audit.partial&&<p>分段清单缺失或末行不完整，仅核对可读取的完整条目。</p>}
    {[...new Set(audit.warnings)].map(v=><p key={v}>{v}</p>)}
    <details><summary>分段与封存明细</summary>
    {audit.missing_seals.map(v=><p key={v}>缺少封存记录　{v}</p>)}
    {audit.invalid_seals.map(v=><p key={v}>封存记录损坏或未写完　{v}。保留原片，勿将对应分段用作已核验材料。</p>)}
    {audit.extra_seals.map(v=><p key={v}>清单外封存记录　{v}</p>)}
    {audit.unsealed.map(v=><p key={v}>未核验原片　{v}</p>)}
    {audit.verified.map(v=><p key={v.file}>已核验　{v.file}　{mediaTime(v.start_us)} 至 {mediaTime(v.end_us)}　{v.bytes<104858?v.bytes.toLocaleString()+' B':(v.bytes/1048576).toFixed(1)+' MiB'}</p>)}
    </details>
   </section>}
 </main>
}
