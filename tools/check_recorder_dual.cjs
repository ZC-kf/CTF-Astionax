// V-P0-06 录像双视角（屏幕 + 前置摄像头）UI 回归。
// 用法：PW_CORE=<playwright-core 所在目录> node tools/check_recorder_dual.cjs
// 纯 mock __TAURI_INTERNALS__ + 本地静态服务器服务 ui/dist，不依赖 release 二进制、真实摄像头或系统 GUI。
const fs=require('node:fs'),path=require('node:path'),http=require('node:http'),assert=require('node:assert/strict'),os=require('node:os')

const root=path.resolve(__dirname,'..'),dist=path.join(root,'ui','dist')

function findPlaywrightDir(){
 const roots=[process.env.PW_SEARCH_ROOT,root,os.homedir()].filter(Boolean)
 const skip=new Set(['.git','target','dist','AppData','.cache','.rustup','.cargo','.npm','.config','.local','.vscode','Applications','Windows','Program Files','Program Files (x86)','$Recycle.Bin','System Volume Information'])
 const seen=new Set()
 let visited=0
 for(const r of roots){
  if(!fs.existsSync(r))continue
  const stack=[[r,0]]
  while(stack.length&&visited<20000){
   const [dir,depth]=stack.pop()
   if(seen.has(dir))continue
   seen.add(dir);visited+=1
   const cand=path.join(dir,'node_modules','playwright-core')
   if(fs.existsSync(path.join(cand,'package.json')))return cand
   if(path.basename(dir)==='playwright-core'&&fs.existsSync(path.join(dir,'package.json')))return dir
   if(depth>=6)continue
   let entries=[]
   try{entries=fs.readdirSync(dir,{withFileTypes:true})}catch{continue}
   for(const e of entries){
    if(!e.isDirectory()||skip.has(e.name)||e.name.startsWith('.')||e.name==='node_modules')continue
    stack.push([path.join(dir,e.name),depth+1])
   }
  }
 }
 return null
}
function loadPlaywright(){
 const tried=[]
 const attempt=p=>{try{return require(p)}catch(e){tried.push(String(p))}}
 for(const m of ['playwright-core','playwright']){const pw=attempt(m);if(pw)return pw}
 if(process.env.PW_CORE){const pw=attempt(process.env.PW_CORE);if(pw)return pw}
 if(process.env.NODE_PATH){
  for(const base of process.env.NODE_PATH.split(path.delimiter).filter(Boolean)){
   for(const m of ['playwright-core','playwright']){const pw=attempt(path.join(base,m));if(pw)return pw}
  }
 }
 const found=findPlaywrightDir()
 if(found){const pw=attempt(found);if(pw)return pw}
 throw new Error('未找到 playwright-core（尝试：'+tried.join(', ')+'）。可设置 PW_CORE 或 NODE_PATH 指向 playwright-core。')
}
function chromePath(){
 if(process.env.CHROME_PATH&&fs.existsSync(process.env.CHROME_PATH))return process.env.CHROME_PATH
 const base=path.join(process.env.LOCALAPPDATA||'','ms-playwright')
 if(fs.existsSync(base)){
  const dirs=fs.readdirSync(base).filter(d=>/^chromium-\d+$/.test(d)).sort().reverse()
  for(const d of dirs){
   const exe=path.join(base,d,'chrome-win64','chrome.exe')
   if(fs.existsSync(exe))return exe
  }
 }
 return undefined
}
const MIME={'.html':'text/html; charset=utf-8','.js':'text/javascript; charset=utf-8','.css':'text/css; charset=utf-8','.svg':'image/svg+xml','.png':'image/png','.json':'application/json','.woff2':'font/woff2'}
function startServer(){
 return new Promise(resolve=>{
  const server=http.createServer((req,res)=>{
   const u=new URL(req.url,'http://127.0.0.1')
   if(u.pathname==='/favicon.ico'){res.writeHead(204);return res.end()}
   const rel=u.pathname==='/'?'index.html':u.pathname.replace(/^\/+/,'')
   const file=path.join(dist,rel)
   if(!file.startsWith(dist)||!fs.existsSync(file)){res.writeHead(404);return res.end('not found')}
   res.writeHead(200,{'content-type':MIME[path.extname(file)]||'application/octet-stream'})
   fs.createReadStream(file).pipe(res)
  })
  server.listen(0,'127.0.0.1',()=>resolve({server,url:`http://127.0.0.1:${server.address().port}/`}))
 })
}

async function main(){
 assert.ok(fs.existsSync(path.join(dist,'index.html')),'缺少 ui/dist/index.html，请先在 ui/ 运行 npm run build')
 const {chromium}=loadPlaywright()
 const {server,url}=await startServer()
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-recorder-dual-'))
 const browser=await chromium.launch({headless:true,executablePath:chromePath(),args:['--force-device-scale-factor=1']})
 const page=await browser.newPage({viewport:{width:720,height:720}})
 let passed=0
 const ok=(cond,msg)=>{assert.ok(cond,msg);passed+=1;console.log('  ✓ '+msg)}
 const errors=[],calls=[],bad=[]
 page.on('pageerror',e=>errors.push('pageerror: '+e.message))
 page.on('console',m=>{if(m.type()==='error')errors.push('console: '+m.text())})

 let scenario={}
 const recordingLast=over=>({remaining_seconds:6000,ending_soon:false,capacity_seconds:3600,written:0,space_risk:false,writing:true,directory:'D:\\CCB-recordings\\CCB-recording-mock',frames:0,media_us:0,sealed:0,available:10*1073741824,elapsed_ms:1000,warnings:[],state:'recording',camera_state:'recording',camera_written:0,camera_frames:0,camera_sealed:0,...over})
 const panel=()=>({available:scenario.available??10*1073741824,disk_error:null,screens:scenario.screens??['DISPLAY-1'],cameras:scenario.cameras??[],camera_error:scenario.camera_error??null,encoder:scenario.encoder??'C:\\Tools\\ffmpeg.exe',destination:scenario.destination??'D:\\CCB-recordings',last:scenario.last??null,busy:!!scenario.busy,error:scenario.error??null,test_running:!!scenario.test_running,test_state:scenario.test_running?'recording':null,test_elapsed_ms:scenario.test_running?1200:0,test_clip:scenario.test_clip??null,test_error:scenario.test_error??null,test_dir:'D:/CCB-recordings/测试短片',preview_running:!!scenario.preview_running,preview_available:scenario.preview_available!==false,preview_error:scenario.preview_error??null})
 await page.exposeFunction('recorderBridge',async(cmd,payload)=>{
  if(cmd!=='recorder')bad.push('非 recorder 命令：'+cmd)
  if(!payload||typeof payload!=='object'||!Object.prototype.hasOwnProperty.call(payload,'camera'))bad.push('invoke 缺少 camera 参数：'+JSON.stringify(payload))
  calls.push({cmd,...payload})
  const op=payload?.op
  if(op==='audit')return scenario.audit??null
  if(op==='cameras'){
   if(Array.isArray(scenario.camerasAfter))scenario.cameras=scenario.camerasAfter
   return panel()
  }
  if(op==='start'){
   if(scenario.startThrows)throw new Error(scenario.startThrows)
   if(scenario.onStart)return scenario.onStart(payload)
   scenario.busy=true
   scenario.last=recordingLast({written:1024,camera_written:512})
   return panel()
  }
  if(op==='preview_start'){
   if(scenario.previewThrows)throw new Error(scenario.previewThrows)
   scenario.preview_error=scenario.previewError??null
   scenario.preview_running=!scenario.preview_error
   return panel()
  }
  if(op==='preview_stop'){scenario.preview_running=false;scenario.preview_error=null;return panel()}
  if(op==='test_clip'){
   if(scenario.testThrows){const m=scenario.testThrows;scenario.testThrows=null;scenario.test_error=m;throw new Error(m)}
   scenario.test_error=null
   scenario.test_clip={directory:'D:\\\\CCB-recordings\\\\测试短片\\\\CCB-recording-1',files:['D:\\\\CCB-recordings\\\\测试短片\\\\CCB-recording-1\\\\segment-000000.mkv','D:\\\\CCB-recordings\\\\测试短片\\\\CCB-recording-1\\\\camera\\\\camera-000000.mkv'],screen_file:'D:\\\\CCB-recordings\\\\测试短片\\\\CCB-recording-1\\\\segment-000000.mkv',camera_file:'D:\\\\CCB-recordings\\\\测试短片\\\\CCB-recording-1\\\\camera\\\\camera-000000.mkv',bytes:2621440,seconds:5,elapsed_ms:5100,generated_ms:Date.now(),opened:true,warnings:[]}
   return panel()
  }
  if(op==='open_test_clip'){if(!scenario.test_clip)throw new Error('尚未生成测试短片');return panel()}
  if(op==='stop'){
   scenario.busy=false
   scenario.last=recordingLast({state:'stopped',camera_state:'stopped',written:2048,camera_written:1024})
   return panel()
  }
  return panel()
 })
 await page.addInitScript(()=>{
  window.__CCB_RECORDER__=true
  window.isTauri=true
  window.__TAURI_INTERNALS__={invoke:window.recorderBridge}
 })

 const until=async(fn,msg,timeout=5000)=>{const t0=Date.now();while(Date.now()-t0<timeout){if(fn())return;await new Promise(r=>setTimeout(r,50))}throw new Error(msg)}
 const open=async cfg=>{
  calls.length=0
  scenario=cfg
  await page.setViewportSize({width:720,height:720})
  await page.goto(url,{waitUntil:'domcontentloaded'})
  await page.locator('main.recorder h1').waitFor({timeout:15000})
 }
 const overflow=async()=>page.evaluate(()=>{
  const bad=[]
  const check=(name,el)=>{if(el&&el.scrollWidth>el.clientWidth+1)bad.push(name+`(${el.scrollWidth}>${el.clientWidth})`)}
  check('body',document.body);check('main',document.querySelector('main'));check('recorder',document.querySelector('main.recorder'))
  return bad
 })
 const checkViewports=async label=>{
  for(const vp of [{width:720,height:720},{width:560,height:520}]){
   await page.setViewportSize(vp)
   const bad=await overflow()
   ok(bad.length===0,`${label} · ${vp.width}x${vp.height} 无横向溢出${bad.length?'：'+bad.join(', '):''}`)
  }
 }

 try{
  console.log('A 无摄像头')
  await open({screens:['DISPLAY-1'],cameras:[],camera_error:null,busy:false,last:null})
  await page.getByText(/未检测到摄像头/).first().waitFor()
  const textA=await page.locator('main.recorder').innerText()
  ok(textA.includes('屏幕与摄像头录像'),'标题为「屏幕与摄像头录像」')
  ok(textA.includes('屏幕 + 前置摄像头同步录制，两路独立文件，无声音'),'说明含双路同步录制、无声音')
  ok(textA.includes('未检测到摄像头：请确认电脑前置摄像头已连接，并允许应用使用摄像头'),'显示未检测到摄像头提示')
  ok(!textA.includes('无摄像头'),'不再出现旧「无摄像头」文案')
  const startA=page.getByRole('button',{name:'开始录像（屏幕 + 前置摄像头）',exact:true})
  await startA.waitFor()
  ok(await startA.isDisabled(),'无摄像头时开始按钮禁用')
  ok(await page.getByLabel('前置摄像头').locator('option').count()===1,'摄像头下拉仅占位项')
  await checkViewports('A')

  console.log('B 单摄像头自动选中与开始参数')
  await open({screens:['DISPLAY-1','DISPLAY-2'],cameras:['Integrated Camera'],camera_error:null,busy:false,last:null})
  const camSel=page.getByLabel('前置摄像头')
  await page.waitForFunction(()=>document.querySelector('select[aria-label="前置摄像头"]')?.value==='Integrated Camera')
  ok(await camSel.inputValue()==='Integrated Camera','单摄像头自动选中')
  await page.getByLabel('显示器').selectOption('DISPLAY-1')
  const startB=page.getByRole('button',{name:'开始录像（屏幕 + 前置摄像头）',exact:true})
  await page.waitForFunction(()=>{const b=[...document.querySelectorAll('main.recorder button')].find(x=>x.textContent&&x.textContent.includes('开始录像'));return !!b&&!b.disabled})
  ok((await startB.innerText()).trim()==='开始录像（屏幕 + 前置摄像头）','开始按钮文案正确')
  const markB=calls.length
  await startB.click()
  await until(()=>calls.slice(markB).some(c=>c.op==='start'),'点击开始后未触发 op=start')
  const startCall=calls.slice(markB).find(c=>c.op==='start')
  ok(startCall.camera==='Integrated Camera','start 携带 camera=Integrated Camera')
  ok(startCall.screen==='DISPLAY-1'&&startCall.minutes===180,'start 携带已选屏幕与授权分钟数')
  await page.getByRole('button',{name:'停止并封段',exact:true}).waitFor()
  ok(true,'start 返回 busy 后显示停止并封段')
  await checkViewports('B')

  console.log('B2 流程提示、就绪校验、实时预览与 5 秒测试短片')
  await open({screens:['DISPLAY-1'],cameras:['Integrated Camera'],camera_error:null,busy:false,last:null,preview_available:true})
  await page.waitForFunction(()=>document.querySelector('select[aria-label="前置摄像头"]')?.value==='Integrated Camera')
  await page.getByLabel('显示器').selectOption('DISPLAY-1')
  const flowText=await page.locator('main.recorder').innerText()
  ok(flowText.includes('录制流程')&&flowText.includes('就绪校验'),'显示录制流程与就绪校验')
  ok(flowText.includes('保存目录：')&&flowText.includes('测试短片目录：')&&flowText.includes('文件命名')&&flowText.includes('segment-000000.mkv'),'显示保存目录、测试目录与文件命名')
  const readyText=await page.locator('.rec-ready').innerText()
  ok(readyText.includes('FFmpeg 已选择')&&readyText.includes('前置摄像头已选择')&&readyText.includes('磁盘可用空间不少于 512 MiB'),'就绪校验逐项通过')
  const markP=calls.length
  await page.getByRole('button',{name:'开始实时预览',exact:true}).click()
  await until(()=>calls.slice(markP).some(c=>c.op==='preview_start'),'点击预览未触发 op=preview_start')
  const prevCall=calls.slice(markP).find(c=>c.op==='preview_start')
  ok(prevCall.screen==='DISPLAY-1'&&prevCall.camera==='Integrated Camera'&&prevCall.minutes===1,'预览调用携带所选屏幕/摄像头')
  await page.getByRole('button',{name:'停止预览',exact:true}).waitFor()
  ok((await page.locator('.rec-preview').innerText()).includes('预览窗口运行中'),'预览中显示运行状态与停止按钮')
  const markPS=calls.length
  await page.getByRole('button',{name:'停止预览',exact:true}).click()
  await until(()=>calls.slice(markPS).some(c=>c.op==='preview_stop'),'点击停止预览未触发 op=preview_stop')
  await page.getByRole('button',{name:'开始实时预览',exact:true}).waitFor()
  ok(true,'停止预览后恢复开始预览按钮')
  const markT=calls.length
  await page.getByRole('button',{name:'录制 5 秒测试短片',exact:true}).click()
  await until(()=>calls.slice(markT).some(c=>c.op==='test_clip'),'点击测试短片未触发 op=test_clip')
  const testCall=calls.slice(markT).find(c=>c.op==='test_clip')
  ok(testCall.screen==='DISPLAY-1'&&testCall.camera==='Integrated Camera','测试短片调用携带所选屏幕/摄像头')
  await page.getByText(/已生成可回放测试片/).first().waitFor()
  const testText=await page.locator('.rec-test').innerText()
  ok(testText.includes('已生成可回放测试片')&&testText.includes('segment-000000.mkv')&&testText.includes('camera-000000.mkv'),'测试短片完成提示路径（屏幕与摄像头文件）')
  const markO=calls.length
  await page.getByRole('button',{name:'打开测试片回放',exact:true}).click()
  await until(()=>calls.slice(markO).some(c=>c.op==='open_test_clip'),'点击打开测试片回放未触发 op=open_test_clip')
  ok(true,'测试短片可再次打开回放')
  await checkViewports('B2')

  console.log('B3 ffplay 缺失提示与测试短片失败重试')
  await open({screens:['DISPLAY-1'],cameras:['Integrated Camera'],camera_error:null,busy:false,last:null,preview_available:false,previewError:'所选 FFmpeg 目录中未找到 ffplay.exe：仅支持包含 ffplay 的完整 FFmpeg 构建'})
  await page.waitForFunction(()=>document.querySelector('select[aria-label="前置摄像头"]')?.value==='Integrated Camera')
  await page.getByLabel('显示器').selectOption('DISPLAY-1')
  await page.getByText(/所选的 FFmpeg 目录中未找到 ffplay.exe/).first().waitFor()
  ok(true,'ffplay 缺失时明确提示仅支持含 ffplay 的 FFmpeg 构建')
  await page.getByRole('button',{name:'开始实时预览',exact:true}).click()
  await page.locator('.rec-preview [role=alert]').filter({hasText:'ffplay.exe'}).first().waitFor()
  ok(true,'ffplay 缺失点预览显示明确提示而不崩溃')
  await open({screens:['DISPLAY-1'],cameras:['Integrated Camera'],camera_error:null,busy:false,last:null,testThrows:'测试短片录制失败：模拟错误'})
  await page.waitForFunction(()=>document.querySelector('select[aria-label="前置摄像头"]')?.value==='Integrated Camera')
  await page.getByLabel('显示器').selectOption('DISPLAY-1')
  await page.getByRole('button',{name:'录制 5 秒测试短片',exact:true}).click()
  await page.locator('.rec-test [role=alert]').filter({hasText:'测试短片录制失败：模拟错误'}).first().waitFor({timeout:5000})
  const retryBtn=page.getByRole('button',{name:'重试测试短片',exact:true})
  await retryBtn.waitFor()
  ok(await retryBtn.isEnabled(),'测试短片失败后显示错误与重试按钮')
  await retryBtn.click()
  await page.getByText(/已生成可回放测试片/).first().waitFor({timeout:5000})
  ok(true,'重试测试短片成功后显示已生成可回放测试片')
  await checkViewports('B3')

  console.log('C 多摄像头切换与刷新设备')
  await open({screens:['DISPLAY-1'],cameras:['Integrated Camera','USB Camera'],camera_error:null,busy:false,last:null,camerasAfter:['USB Camera','Integrated Camera','External Camera']})
  const camC=page.getByLabel('前置摄像头')
  await page.waitForFunction(()=>document.querySelectorAll('select[aria-label="前置摄像头"] option').length===3)
  ok(await camC.inputValue()==='Integrated Camera','多摄像头时默认选中第一项')
  await camC.selectOption('USB Camera')
  await page.waitForFunction(()=>document.querySelector('select[aria-label="前置摄像头"]')?.value==='USB Camera')
  ok(await camC.inputValue()==='USB Camera','可切换到 USB Camera')
  const markC=calls.length
  await page.getByRole('button',{name:'刷新设备',exact:true}).click()
  await until(()=>calls.slice(markC).some(c=>c.op==='cameras'),'点击刷新设备未触发 op=cameras')
  const refreshCall=calls.slice(markC).find(c=>c.op==='cameras')
  ok(refreshCall.screen===''&&refreshCall.minutes===1&&refreshCall.camera==='USB Camera','刷新设备调用参数正确（camera=USB Camera）')
  await page.waitForFunction(()=>document.querySelectorAll('select[aria-label="前置摄像头"] option').length===4)
  ok(await camC.inputValue()==='USB Camera','刷新后设备列表更新且保留已选设备')
  await camC.selectOption('External Camera')
  await page.waitForFunction(()=>document.querySelector('select[aria-label="前置摄像头"]')?.value==='External Camera')
  ok(await camC.inputValue()==='External Camera','切换新设备更新 camera')
  await until(()=>calls.some(c=>c.op==='status'&&c.camera==='External Camera'),'切换设备后状态请求未携带新 camera')
  ok(true,'切换设备后 invoke 携带新 camera')
  await checkViewports('C')

  console.log('D 录制中双状态行')
  const writtenD=12*1048576,cameraWrittenD=3.5*1048576
  await open({screens:['DISPLAY-1'],cameras:['Integrated Camera'],camera_error:null,busy:true,last:recordingLast({written:writtenD,camera_written:cameraWrittenD,camera_state:'recording',state:'recording',frames:360,camera_frames:90,sealed:1,camera_sealed:1,elapsed_ms:6000})})
  await page.getByText('屏幕：录制中 · 已写入 12.0 MiB',{exact:true}).waitFor()
  ok(true,'显示屏幕状态行：屏幕：录制中 · 已写入 12.0 MiB')
  await page.getByText('摄像头：录制中 · 已写入 3.5 MiB',{exact:true}).waitFor()
  ok(true,'显示摄像头状态行：摄像头：录制中 · 已写入 3.5 MiB')
  await page.getByRole('button',{name:'停止并封段',exact:true}).waitFor()
  ok(true,'录制中显示停止并封段')
  ok(await page.getByRole('button',{name:/开始录像/}).count()===0,'录制中不显示开始按钮')
  await checkViewports('D')

  console.log('E 摄像头失败告警')
  await open({screens:['DISPLAY-1'],cameras:['Integrated Camera'],camera_error:null,busy:false,last:recordingLast({state:'review',camera_state:'failed',written:12*1048576,camera_written:1.5*1048576,warnings:[]})})
  const failAlert=page.locator('main.recorder [role=alert]').filter({hasText:/中断/})
  await failAlert.first().waitFor()
  const failText=await failAlert.first().innerText()
  ok(failText.includes('中断')&&failText.includes('待复核'),'camera_state=failed 显示中断/待复核 alert')
  await page.getByText('摄像头：失败 · 已写入 1.5 MiB',{exact:true}).waitFor()
  ok(true,'摄像头状态行显示失败')
  ok((await page.locator('main.recorder header strong').innerText()).trim()==='需要复核','头部状态显示需要复核')
  await checkViewports('E')

  console.log('F 旧 format1 核验')
  const baseAudit={
   segments:2,
   verified:[{file:'segment-000000.mkv',start_us:0,end_us:3600000000,bytes:1024},{file:'segment-000001.mkv',start_us:3600000000,end_us:5400000000,bytes:512}],
   continuous_us:5400000000,end_us:5400000000,started_ms:1700000000000,finalized:true,needs_review:false,
   warnings:[],missing_seals:[],invalid_seals:[],extra_seals:[],unsealed:[],gaps:[],unverified_ranges:[],tail:null,partial:false,
   progress:{samples:12,max_drop:2,max_dup:null,last_media_us:5400000000,regressions:0,damaged:false}
  }
  await open({screens:['DISPLAY-1'],cameras:['Integrated Camera'],camera_error:null,busy:false,last:null,audit:baseAudit})
  await page.getByRole('button',{name:'核验已有录像',exact:true}).click()
  await page.getByText('本次录像：仅屏幕（旧录像）',{exact:true}).waitFor()
  ok(true,'旧 format1 audit 显示「本次录像：仅屏幕（旧录像）」')
  await page.getByText(/已核验 2 段/).first().waitFor()
  ok(await page.getByText('摄像头核验',{exact:false}).count()===0,'旧 audit 不显示摄像头核验段数')
  ok(await page.getByText('分段与封存明细',{exact:true}).count()===1,'保留「分段与封存明细」')
  await page.getByText(/从起点连续核验至 01:30:00\.000/).waitFor()
  ok(true,'保留旧核验时间行')
  await checkViewports('F')

  console.log('G 新 format2 核验')
  const cameraAudit={segments:2,verified:2,missing_seals:[],invalid_seals:[],unsealed:[],gaps:[],bytes:2048,end_us:5400000000,finalized:true,needs_review:false,warnings:[]}
  await open({screens:['DISPLAY-1'],cameras:['Integrated Camera'],camera_error:null,busy:false,last:null,audit:{...baseAudit,view:'screen+camera',parts:['screen','camera'],camera:cameraAudit}})
  await page.getByRole('button',{name:'核验已有录像',exact:true}).click()
  await page.getByText('本次录像：屏幕 + 摄像头',{exact:true}).waitFor()
  ok(true,'新 format2 audit 显示「本次录像：屏幕 + 摄像头」')
  await page.getByText(/摄像头核验.*已核验 2 \/ 2 段/).first().waitFor()
  ok(true,'显示摄像头核验段数 2 / 2')
  ok((await page.locator('.camera-audit').innerText()).includes('摄像头核验'),'摄像头核验摘要位于独立区块')
  await checkViewports('G')

  console.log('G2 摄像头核验失败警告')
  const camWarn='摄像头录制失败：摄像头录制中断'
  await open({screens:['DISPLAY-1'],cameras:['Integrated Camera'],camera_error:null,busy:false,last:null,audit:{...baseAudit,needs_review:true,finalized:false,warnings:['摄像头录制中断：屏幕录像已保留，本次标记为待复核'],view:'screen+camera',parts:['screen','camera'],camera:{...cameraAudit,verified:1,finalized:false,needs_review:true,warnings:[camWarn]}}})
  await page.getByRole('button',{name:'核验已有录像',exact:true}).click()
  await page.locator('.camera-audit').getByText(camWarn,{exact:true}).waitFor()
  ok(true,'显示摄像头核验失败警告')
  const camAuditText=await page.locator('.camera-audit').innerText()
  ok(camAuditText.includes('未完成封存')&&camAuditText.includes('需人工复核'),'摄像头摘要标识未完成封存/需人工复核')
  await checkViewports('G2')

  console.log('H 摄像头错误显示')
  const camErr='无法枚举摄像头设备：ffmpeg 执行失败'
  await open({screens:['DISPLAY-1'],cameras:[],camera_error:camErr,busy:false,last:null})
  await page.getByText(camErr,{exact:true}).waitFor()
  ok(true,'显示 camera_error')
  ok(await page.getByRole('button',{name:'开始录像（屏幕 + 前置摄像头）',exact:true}).isDisabled(),'摄像头错误时开始按钮禁用')
  ok(await page.getByText(/未检测到摄像头：请确认电脑前置摄像头已连接/).count()===0,'有 camera_error 时不显示重复的默认无设备提示')
  await checkViewports('H')

  console.log('I 调用参数与运行错误')
  ok(bad.length===0,'所有 recorder invoke 均携带 camera 参数'+(bad.length?'：'+bad.join(' | '):''))
  const filtered=errors.filter(e=>!/Failed to load resource|favicon/.test(e))
  ok(filtered.length===0,'无 pageerror/console error'+(filtered.length?'：'+filtered.join(' | '):''))
 }finally{
  await browser.close()
  server.close()
  try{fs.rmSync(tmp,{recursive:true,force:true,maxRetries:3})}catch{}
 }
 console.log(`\n录像双视角 UI 检查通过：${passed} 项`)
}
main().catch(e=>{console.error('\n录像双视角 UI 检查失败：',e&&e.stack||e);process.exit(1)})
