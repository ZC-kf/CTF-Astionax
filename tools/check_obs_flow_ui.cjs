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
  const mock={calls:[]};
  window.__mock=mock;
  let phase='idle';
  let failPreviewOnce=true;
  let clip=null;
  let segments=[];
  let lastSaved=[];
  let startedMs=null;
  let endedMs=null;
  const nowMs=Date.now();
  const contest={id:'C1',name:'2026-OBS测试赛',created_ms:nowMs-7200000,event_revision:1,started_ms:nowMs-3600000,equipment:[],wallets:[],handoff_config:{bridge:'',platform:'',auto:false,event_revision:0}};
  const session=()=>{
    const elapsed=phase==='recording'?1500:(phase==='tested'||phase==='stopped'?5000:0);
    const capacity=(phase==='recording'||phase==='stopping')
      ?{write_bytes:3000000,write_bytes_per_sec:2000000,capacity_seconds:7200,earliest_exhaust_ms:Date.now()+7200000}
      :{write_bytes:null,write_bytes_per_sec:null,capacity_seconds:null,earliest_exhaust_ms:null};
    return {phase,session_id:phase==='idle'?'':'sess-obs-1',contest_id:'C1',contest_name:'2026-OBS测试赛',label:'2026-OBS测试赛',title:'2026-OBS测试赛-录像',session_dir:'C:/Mock/recordings/C1',test_dir:'C:/Mock/recordings/C1/测试',duration_min:60,segment_min:60,monitor_id:'MON-1',monitor_label:'主屏 · 1920×1080',camera_id:'CAM-1',camera_name:'内置摄像头',started_ms:startedMs,ended_ms:endedMs,elapsed_ms:elapsed,remaining_ms:3600000-elapsed,segment_index:segments.length,segment_started_ms:startedMs,segment_elapsed_ms:phase==='recording'?1500:0,next_split_ms:3600000,segments,test_clip:clip,warnings:[],error:null,manifest_path:phase==='stopped'?'C:/Mock/recordings/C1/recording-session.json':null,obs_version:'31.0.0',obs_websocket_version:'5.5.0',split_supported:true,last_saved:lastSaved,preview_source:'CCB 录制',...capacity};
  };
  const snapshot=()=>({
    title:'2026-OBS测试赛-录像',
    obs:{installed:true,version:'31.0.0',path:'C:/Program Files/obs-studio/bin/64bit/obs64.exe',source:'registry',running:true,state:'connected',state_text:'OBS 已就绪 · OBS 31.0.0 · WebSocket 5.5.0',ready:true,connected:true,compatible:true,version_ok:true,split_supported:true,websocket:{enabled:true,port:4455,auth_required:false,reachable:true},download_url:'https://obsproject.com/download',releases_url:'https://github.com/obsproject/obs-studio/releases',error:null,notes:['OBS 为强制录制引擎，不回退旧内置 FFmpeg。']},
    monitors:[{id:'MON-1',name:'\\\\.\\DISPLAY1',label:'主屏 · 1920×1080',device_name:'DISPLAY1',width:1920,height:1080,x:0,y:0,primary:true,index:0}],
    cameras:[{id:'CAM-1',name:'内置摄像头',built_in:true}],
    devices_error:null,camera_error:null,
    config:{contest_id:'C1',contest_name:'2026-OBS测试赛',label:'2026-OBS测试赛',label_custom:false,duration_min:60,segment_min:60,monitor_id:'MON-1',camera_id:'CAM-1',camera_name:'内置摄像头',updated_ms:nowMs},
    config_path:'C:/Mock/recordings/C1/recording-obs.json',config_error:null,
    paths:{recordings_root:'C:/Mock/recordings',session_dir:'C:/Mock/recordings/C1',test_dir:'C:/Mock/recordings/C1/测试',exists:true,writable:true,writable_error:null,probing_dir:'C:/Mock/recordings/C1',free_bytes:100000000000,required_bytes:1000000000,free_ok:true},
    session:session(),
    checked_ms:Date.now(),
  });
  const must=(cond,msg)=>{if(!cond)throw new Error(msg)};
  window.__TAURI_INTERNALS__={
    invoke:async(cmd,payload)=>{
      if(cmd==='plugin:event|listen')return 1;
      if(cmd==='plugin:event|unlisten')return null;
      if(cmd==='obs_op'){
        const op=payload.op;
        mock.calls.push({op,args:payload.args});
        if(op==='status'||op==='refresh'||op==='save_config')return snapshot();
        if(op==='preview_start'){
          if(failPreviewOnce){failPreviewOnce=false;throw new Error('OBS 拒绝了请求：GetVersion 失败（代码 207）：OBS is not ready to perform the request.');}
          must(phase==='idle','mock: preview_start 必须在待机状态调用');phase='preview';return snapshot();
        }
        if(op==='preview_frame'){must(phase==='preview','mock: preview_frame 必须在预览状态调用');return {frame:'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==',at_ms:Date.now()};}
        if(op==='preview_stop')return snapshot();
        if(op==='test_start'){must(phase==='preview','mock: test_start 必须先完成预览');phase='tested';clip={path:'C:/Mock/recordings/C1/测试/2026-OBS测试赛-测试.mp4',file_name:'2026-OBS测试赛-测试.mp4',bytes:123456,duration_ms:5000,created_ms:Date.now()};lastSaved=['2026-OBS测试赛-测试.mp4'];return snapshot();}
        if(op==='test_clip'){must(phase==='tested'&&clip,'mock: test_clip 必须有测试短片');return {data_url:'data:video/mp4;base64,AAAA',file_name:clip.file_name,bytes:clip.bytes};}
        if(op==='record_start'){must(phase==='tested'&&clip,'mock: record_start 必须先完成 5 秒测试片');phase='recording';startedMs=Date.now();segments=[];return snapshot();}
        if(op==='record_stop'){must(phase==='recording','mock: record_stop 必须在录制中调用');phase='stopped';endedMs=Date.now();segments=[{index:0,file_name:'2026-OBS测试赛-001.mp4',path:'C:/Mock/recordings/C1/2026-OBS测试赛-001.mp4',bytes:654321,duration_ms:Math.max(1000,endedMs-startedMs),started_ms:startedMs,ended_ms:endedMs,status:'ok',size_ok:true}];lastSaved=['2026-OBS测试赛-001.mp4'];return snapshot();}
        if(op==='reset'){phase='idle';clip=null;segments=[];lastSaved=[];startedMs=null;endedMs=null;return snapshot();}
        if(op==='diagnose')return {ok:true,checked_ms:Date.now(),summary:'未发现问题',items:[],privacy:'本地规则诊断，不上传预览帧或测试视频画面。'};
        if(op==='open_path')return {ok:true};
        throw new Error('unsupported obs op '+op);
      }
      if(cmd==='archive'){
        const op=payload.op;
        switch(op){
          case 'boot':return {state:'opened',session:{instance:'inst-obs',root:'C:\\\\Mock 工作区',workspace_id:'W-O',pid:4242},workspace:'C:\\\\Mock 工作区',created:false,external:false,last_contest:'C1',notices:[]};
          case 'snapshot':return {timeline:{first_hash:null,items:[],revision:0,head:'h'},watchers:[],contests:[contest],tasks:[],workspace_id:'W-O',as_of_ms:Date.now()};
          case 'ping':return {instance:'inst-obs',root:'C:\\\\Mock 工作区',workspace_id:'W-O',pid:4242};
          case 'control-status':return {ok:true,at_ms:Date.now(),systems:{console:{running:true,pid:4242,workspace:'C:\\\\Mock 工作区'},platform:{configured:false,auto_sync:false,last_sync_ms:null,last_error:null,swarm_direct:false}}};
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
    await page.locator('.obs-head h2',{hasText:'2026-OBS测试赛-录像'}).waitFor();
    assert.ok((await page.locator('.obs-phase').first().innerText()).includes('待机'),'初始状态待机');
    const idleSpace=await page.locator('.obs-space-card').innerText();
    assert.ok(idleSpace.includes('预计可用')&&idleSpace.includes('未知')&&idleSpace.includes('不做估算'),'待机无容量数据时如实显示未知：'+idleSpace.slice(0,200));
    // 首次开始预览模拟 OBS 尚未就绪（207）：提示“OBS 正在启动，稍候重试”，保留重试检测按钮
    await page.locator('.obs-actions button',{hasText:'开始实时预览'}).click();
    await page.locator('.obs-flow-card [role=alert]').filter({hasText:'OBS 正在启动，稍候重试'}).first().waitFor({timeout:5000});
    const notReadyText=await page.locator('.obs-flow-card').innerText();
    assert.ok(notReadyText.includes('OBS 正在启动，稍候重试')&&notReadyText.includes('代码 207')&&notReadyText.includes('not ready to perform the request'),'not ready 提示并保留原始错误：'+notReadyText.slice(0,400));
    assert.ok(await page.locator('.obs-obs-card button',{hasText:'重试检测'}).isEnabled(),'not ready 时保留可用重试按钮');
    assert.ok((await page.locator('.obs-phase').first().innerText()).includes('待机'),'预览失败后仍保持待机');
    await page.locator('.obs-actions button',{hasText:'开始实时预览'}).click();
    await page.locator('.obs-phase',{hasText:'实时预览中'}).first().waitFor({timeout:5000});
    await page.locator('img[alt="OBS 实时预览画面"]').waitFor({timeout:5000});
    assert.ok((await page.locator('.obs-flow-card').innerText()).includes('此时尚未开始录制'),'预览阶段不写正式文件提示');
    await page.locator('.obs-actions button',{hasText:'预览没问题，开始测试'}).click();
    await page.locator('.obs-confirm').waitFor({timeout:3000});
    const confirmText=await page.locator('.obs-confirm').innerText();
    assert.ok(confirmText.includes('即将录制约 5 秒测试视频')&&confirmText.includes('_测试')&&confirmText.includes('C:/Mock/recordings/C1/测试'),'测试确认框显示 5 秒、_测试命名与测试目录：'+confirmText);
    await page.locator('.obs-confirm button',{hasText:'开始录制测试片'}).click();
    await page.locator('.obs-phase',{hasText:'测试短片待确认'}).first().waitFor({timeout:5000});
    const resultText=await page.locator('.obs-test-result').innerText();
    assert.ok(resultText.includes('测试短片已生成 — 请回放确认')&&resultText.includes('2026-OBS测试赛-测试.mp4'),'测试短片回放区与文件名：'+resultText);
    await page.locator('.obs-test-result video').waitFor({timeout:5000});
    assert.equal(await page.locator('button',{hasText:'正式开始录制'}).count(),0,'未点“测试无误”前不出现正式录制按钮');
    await page.locator('.obs-actions button',{hasText:'测试无误'}).click();
    await page.locator('.obs-final').waitFor({timeout:3000});
    const finalText=await page.locator('.obs-final').innerText();
    assert.ok(finalText.includes('即将正式开始录制：2026-OBS测试赛-录像')&&finalText.includes('每 60 分钟分段'),'正式录制确认卡标题与分段信息：'+finalText);
    await page.locator('.obs-final button',{hasText:'正式开始录制'}).click();
    await page.locator('.obs-phase',{hasText:'录制中'}).first().waitFor({timeout:5000});
    const recSpace=await page.locator('.obs-space-card').innerText();
    assert.ok(recSpace.includes('按实测速度估算')&&recSpace.includes('1.9 MiB/s')&&recSpace.includes('约 2 小时 0 分钟'),'录制中按实测写入速度与剩余空间估算可用时长：'+recSpace.slice(0,260));
    assert.ok(recSpace.includes('最早耗尽')&&!recSpace.includes('最早耗尽时刻未知'),'录制中给出最早耗尽时刻');
    await page.locator('.obs-actions button',{hasText:'结束录制'}).waitFor({timeout:3000});
    await page.locator('.obs-actions button',{hasText:'结束录制'}).click();
    await page.locator('.obs-phase',{hasText:'已保存'}).first().waitFor({timeout:5000});
    const stageText=await page.locator('.obs-stage').innerText().catch(()=>page.locator('.obs-panel').innerText());
    assert.ok(stageText.includes('2026-OBS测试赛-001.mp4'),'保存后列出正式分段文件：'+stageText.slice(0,500));
    const ops=await page.evaluate(()=>window.__mock.calls.map(c=>c.op));
    const seq=['preview_start','test_start','record_start','record_stop'];
    const filtered=ops.filter(o=>seq.includes(o)||o==='preview_frame'||o==='test_clip');
    let idx=-1; for(const want of seq){const at=filtered.indexOf(want,idx+1); assert.ok(at>idx,'mock 调用顺序包含 '+want+'，实际 '+filtered.join(',')); idx=at;}
    assert.ok(filtered.includes('preview_frame')&&filtered.includes('test_clip'),'预览帧与测试片回放均有取数调用');
    assert.equal(await page.locator('.obs-head h2').first().innerText(),'2026-OBS测试赛-录像','全程标题保持 <赛事名>-录像');
    assert.equal(errors.length,0,'无 pageerror：'+errors.join('|'));
    console.log('PASS OBS 录像流程 mock E2E：待机→实时预览(取帧)→5秒测试片(回放/_测试命名)→测试无误→正式录制→结束保存(分段文件)，状态机严格、标题随赛事、无 pageerror');
  }finally{
    await browser.close();
    server.close();
  }
})().catch(e=>{console.error('FAILED:',e&&e.stack||e);process.exit(1)});
