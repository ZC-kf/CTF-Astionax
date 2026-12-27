// OBS 面板 UI E2E（V-P0-10/11）：真实 ui/dist + Tauri mock。
// 断言：屏幕墙→录像与截图渲染 OBS 录像统一入口、标题随赛事 <赛事名>-录像、诊断按钮调用 obs_op diagnose、
// 本地规则问题卡片（严重/建议）与不上传画面隐私提示正确展示；无 pageerror。
const fs=require('node:fs'),path=require('node:path'),http=require('node:http'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..'),dist=path.join(root,'ui','dist');
function loadPlaywright(){
  const tries=[];
  for(const m of ['playwright-core','playwright']){try{return require(m)}catch(e){tries.push(m)}}
  if(process.env.PW_CORE){try{return require(process.env.PW_CORE)}catch(e){tries.push(process.env.PW_CORE)}}
  throw new Error('未找到 playwright-core（尝试：'+tries.join(', ')+'）');
}
function chromePath(){
  if(process.env.CHROME_PATH&&fs.existsSync(process.env.CHROME_PATH))return process.env.CHROME_PATH;
  const base=path.join(process.env.LOCALAPPDATA||'','ms-playwright');
  if(fs.existsSync(base)){
    const dirs=fs.readdirSync(base).filter(d=>/^chromium-\d+$/.test(d)).sort().reverse();
    for(const d of dirs){const exe=path.join(base,d,'chrome-win64','chrome.exe');if(fs.existsSync(exe))return exe}
  }
  return undefined;
}
const MIME={'.html':'text/html; charset=utf-8','.js':'text/javascript; charset=utf-8','.css':'text/css; charset=utf-8','.svg':'image/svg+xml','.png':'image/png','.json':'application/json','.woff2':'font/woff2'};
function startServer(){
  return new Promise(resolve=>{
    const server=http.createServer((req,res)=>{
      const u=new URL(req.url,'http://127.0.0.1');
      if(u.pathname==='/favicon.ico'){res.writeHead(204);return res.end()}
      const rel=u.pathname==='/'?'index.html':u.pathname.replace(/^\/+/,'');
      const file=path.join(dist,rel);
      if(!file.startsWith(dist)||!fs.existsSync(file)){res.writeHead(404);return res.end('not found')}
      res.writeHead(200,{'content-type':MIME[path.extname(file)]||'application/octet-stream'});
      fs.createReadStream(file).pipe(res);
    });
    server.listen(0,'127.0.0.1',()=>resolve({server,url:`http://127.0.0.1:${server.address().port}/`}));
  });
}
function mockTauri(){
  const now=Date.now();
  const session={instance:'inst-obs',root:'C:\\\\Mock 工作区',workspace_id:'W-O',pid:4242};
  const contest={id:'C1',name:'2026-OBS测试赛',created_ms:now-7200000,event_revision:1,started_ms:now-3600000,equipment:[],wallets:[],handoff_config:{bridge:'',platform:'',auto:false,event_revision:0}};
  const nowMs=Date.now();
  const snapshot=()=>({
    title:'2026-OBS测试赛-录像',
    obs:{installed:true,version:'31.0.0',path:'C:\\\\Program Files\\\\obs-studio\\\\bin\\\\64bit\\\\obs64.exe',source:'registry',running:true,state:'connected',state_text:'OBS 已就绪 · OBS 31.0.0 · WebSocket 5.5.0',ready:true,connected:true,compatible:true,version_ok:true,split_supported:true,websocket:{enabled:true,port:4455,auth_required:true,reachable:true},download_url:'https://obsproject.com/download',releases_url:'https://github.com/obsproject/obs-studio/releases',error:null,notes:['OBS 为强制录制引擎，不回退旧内置 FFmpeg。']},
    monitors:[{id:'MON-1',name:'\\\\\\\\.\\\\DISPLAY1',label:'主屏 · 1920×1080',device_name:'DISPLAY1',width:1920,height:1080,x:0,y:0,primary:true,index:0},{id:'MON-2',name:'\\\\\\\\.\\\\DISPLAY2',label:'副屏 · 2560×1440',device_name:'DISPLAY2',width:2560,height:1440,x:1920,y:0,primary:false,index:1}],
    cameras:[{id:'CAM-1',name:'内置摄像头',built_in:true},{id:'CAM-2',name:'USB 摄像头',built_in:false},{id:'CAM-3',name:'外接采集卡',built_in:false}],
    devices_error:null,camera_error:null,
    config:{contest_id:'C1',contest_name:'2026-OBS测试赛',label:'2026-OBS测试赛',label_custom:false,duration_min:60,segment_min:60,monitor_id:'MON-1',camera_id:'CAM-1',camera_name:'内置摄像头',updated_ms:nowMs},
    config_path:'C:\\\\Mock 工作区\\\\contests\\\\C1\\\\recording-obs.json',config_error:null,
    paths:{recordings_root:'C:\\\\Mock\\\\recordings',session_dir:'C:\\\\Mock\\\\recordings\\\\C1',test_dir:'C:\\\\Mock\\\\recordings\\\\C1\\\\测试',exists:true,writable:true,writable_error:null,probing_dir:'C:\\\\Mock\\\\recordings\\\\C1',free_bytes:100000000000,required_bytes:1000000000,free_ok:true},
    session:{phase:'idle',session_id:'',contest_id:'C1',contest_name:'2026-OBS测试赛',label:'2026-OBS测试赛',title:'2026-OBS测试赛-录像',session_dir:'C:\\\\Mock\\\\recordings\\\\C1',test_dir:'C:\\\\Mock\\\\recordings\\\\C1\\\\测试',duration_min:60,segment_min:60,monitor_id:'MON-1',monitor_label:'主屏 · 1920×1080',camera_id:'CAM-1',camera_name:'内置摄像头',started_ms:null,ended_ms:null,elapsed_ms:0,remaining_ms:3600000,segment_index:0,segment_started_ms:null,segment_elapsed_ms:0,next_split_ms:3600000,segments:[],test_clip:null,warnings:[],error:null,manifest_path:null,obs_version:'31.0.0',obs_websocket_version:'5.5.0',split_supported:true,last_saved:[],preview_source:'CCB 录制',write_bytes:null,write_bytes_per_sec:null,capacity_seconds:null,earliest_exhaust_ms:null},
    checked_ms:nowMs,
  });
  const mock={calls:[]};
  window.__mock=mock;
  window.__TAURI_INTERNALS__={
    invoke:async(cmd,payload)=>{
      if(cmd==='plugin:event|listen')return 1;
      if(cmd==='plugin:event|unlisten')return null;
      if(cmd==='obs_op'){
        mock.calls.push({op:payload.op,args:payload.args});
        if(payload.op==='status'||payload.op==='refresh')return snapshot();
        if(payload.op==='diagnose')return {ok:false,checked_ms:nowMs,summary:'严重 1 · 警告 1 · 建议 0',items:[{severity:'error',code:'obs_websocket_disabled',title:'OBS 本机 WebSocket 未启用',detail:'OBS 正在运行但 WebSocket 关闭，中枢无法控制录制',suggestion:'退出 OBS 后由中枢用专属配置重启，或在 OBS 设置→WebSocket 中仅开启 127.0.0.1'},{severity:'warning',code:'obs_no_split_record_file',title:'当前 OBS 不支持分段请求',detail:'WebSocket 版本低于 5.5，缺少 SplitRecordFile',suggestion:'升级 OBS 到 31+，或把分段间隔设为大于等于总时长'}],privacy:'本地规则诊断，仅使用本机结构化状态/指标；不上传预览帧、测试视频或云端画面。'};
        throw new Error('unsupported obs op '+payload.op);
      }
      if(cmd==='archive'){
        const op=payload.op,args=payload.args||[];
        switch(op){
          case 'boot':return {state:'opened',session,workspace:session.root,created:false,external:false,last_contest:'C1',notices:[]};
          case 'snapshot':return {timeline:{first_hash:null,items:[],revision:0,head:'h'},watchers:[],contests:[contest],tasks:[],workspace_id:'W-O',as_of_ms:Date.now()};
          case 'ping':return session;
          case 'control-status':return {ok:true,at_ms:Date.now(),systems:{console:{running:true,pid:4242,workspace:session.root},platform:{configured:false,auto_sync:false,last_sync_ms:null,last_error:null,swarm_direct:false},swarm:{running:false,processes:[],state:'stopped'},btfly:{daemon:false,desktop:false,running:false,tasks:{total:0,running:0,paused:0,done:0},state:'idle'}},actions:[],notes:[]};
          case 'usage-summary':return {contest:'C1',budgets:[],breakdown:[],tasks:{},conflicts:[],requests:0,tokens:0,actual_micros:{},estimated_micros:{},unknown_cost:0,unstructured:0,rates:[]};
          case 'platform-status':return {ok:true,contest:'C1',configured:false,auto_sync:false,gate:{status:'unchecked'}};
          case 'recording-panel':return {state:'idle'};
          default:return {ok:true};
        }
      }
      if(cmd==='recording_panel')return {state:'idle'};
      if(cmd==='recorder')return {busy:false,screens:[],last:null};
      return null;
    },
    transformCallback:()=>1,
    unregisterCallback:()=>{},
    metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}},
  };
  window.isTauri=true;
}
(async()=>{
  assert.ok(fs.existsSync(path.join(dist,'index.html')),'缺少 ui/dist/index.html');
  const {chromium}=loadPlaywright();
  const {server,url}=await startServer();
  const browser=await chromium.launch({headless:true,executablePath:chromePath(),args:['--force-device-scale-factor=1']});
  try{
    const context=await browser.newContext({viewport:{width:1440,height:950}});
    await context.addInitScript(mockTauri);
    const page=await context.newPage();
    const errors=[];
    page.on('pageerror',e=>errors.push(String(e)));
    await page.goto(url,{waitUntil:'domcontentloaded'});
    await page.locator('main h1',{hasText:'总览'}).waitFor({timeout:15000});
    await page.locator('aside nav button',{hasText:'屏幕墙'}).click();
    await page.locator('[data-testid=page-tabs] [role=tab]',{hasText:'录像与截图'}).click();
    await page.locator('section h2',{hasText:'OBS 录像'}).waitFor();
    await page.locator('.obs-head h2',{hasText:'2026-OBS测试赛-录像'}).waitFor();
    assert.ok((await page.locator('.obs-head').innerText()).includes('2026-OBS测试赛-录像'),'OBS 面板标题随赛事：<赛事名>-录像');
    const card=await page.locator('.obs-obs-card').innerText();
    assert.ok(card.includes('OBS 已就绪')&&card.includes('31.0.0'),'OBS 状态卡显示已就绪与版本');
    assert.ok((await page.locator('.obs-flow-card').innerText()).includes('开始实时预览 → 测试短片回放确认 → 正式开始录制'),'三步录制流程入口可见');
    // C29：设备核对列出全部显示器与摄像头（多设备不截断）
    const devicesText=await page.locator('.obs-devices-card').innerText();
    assert.ok(devicesText.includes('设备核对')&&devicesText.includes('显示器 2 台')&&devicesText.includes('摄像头 3 个'),'设备核对摘要显示数量：'+devicesText.slice(0,160));
    for(const label of ['主屏 · 1920×1080','副屏 · 2560×1440','内置摄像头','USB 摄像头','外接采集卡']){
      assert.ok(devicesText.includes(label),'设备核对列出全部设备：'+label);
    }
    assert.ok(devicesText.includes('已列出全部设备，未截断'),'设备核对声明未截断');
    // C30：无容量数据时如实显示“未知”
    const spaceIdle=await page.locator('.obs-space-card').innerText();
    assert.ok(spaceIdle.includes('空间与最早耗尽')&&spaceIdle.includes('磁盘剩余')&&spaceIdle.includes('预计可用')&&spaceIdle.includes('最早耗尽'),'空间卡字段齐全');
    assert.ok(spaceIdle.includes('未知')&&spaceIdle.includes('不做估算'),'无容量/写入速度数据时如实显示未知：'+spaceIdle.slice(0,200));
    await page.locator('.obs-obs-card button',{hasText:'诊断问题'}).click();
    await page.locator('.obs-diag-card').waitFor({timeout:5000});
    const diagText=await page.locator('.obs-diag-card').innerText();
    assert.ok(diagText.includes('问题检测与 AI 修复建议')&&diagText.includes('严重 1 · 警告 1 · 建议 0'),'诊断卡标题与汇总');
    assert.ok(diagText.includes('OBS 本机 WebSocket 未启用')&&diagText.includes('修复建议：退出 OBS 后由中枢用专属配置重启'),'严重项与可执行修复建议');
    assert.ok(diagText.includes('当前 OBS 不支持分段请求')&&diagText.includes('升级 OBS 到 31+'),'警告项与建议');
    assert.ok(diagText.includes('不上传预览帧'),'显示不上传画面隐私边界');
    const calls=await page.evaluate(()=>window.__mock.calls.filter(c=>c.op==='diagnose'));
    assert.equal(calls.length,1,'诊断按钮调用 obs_op diagnose 一次');
    assert.equal(calls[0].args.contest_id,'C1','diagnose 传入当前赛事 contest_id');
    assert.equal(calls[0].args.contest_name,'2026-OBS测试赛','diagnose 传入当前赛事名称');
    assert.equal(errors.length,0,'无 pageerror：'+errors.join('|'));
    console.log('PASS OBS 面板 UI 诊断：标题随赛事、统一入口、三步流程、设备核对(多设备不截断)、空间未知兜底、diagnose 调用与严重/警告修复建议卡片、隐私边界；无 pageerror');
  }finally{
    await browser.close();
    server.close();
  }
})().catch(e=>{console.error('FAILED:',e&&e.stack||e);process.exit(1)});
