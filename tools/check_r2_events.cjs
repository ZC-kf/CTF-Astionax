// R2 事件推送验收：真实 ui/dist + 注入 window.__TAURI_INTERNALS__ 模拟层。
// 断言：1) 不靠 1 秒轮询（初始后 1.5s 内不再自动请求 platform-status）；
// 2) 桌面转发 ccb-core-event 后立即触发 platform-status + platform-blood 刷新；
// 3) 事件监听确已通过 plugin:event|listen 注册。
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
  const session={instance:'inst-r2',root:'C:\\\\Mock 工作区',workspace_id:'W-R2',pid:4242};
  const contest={id:'C1',name:'2026 R2 事件测试',created_ms:now-7200000,event_revision:1,started_ms:now-3600000,equipment:[],wallets:[],handoff_config:{bridge:'',platform:'',auto:false,event_revision:0}};
  const snap=()=>({timeline:{first_hash:null,items:[],revision:0,head:'h'},watchers:[],contests:[contest],tasks:[],workspace_id:'W-R2',as_of_ms:Date.now()});
  const mock={ops:[],platformCalls:0,bloodCalls:0,revision:0,listeners:[]};
  window.__mock=mock;
  const callbacks={}; let nextCb=1;
  window.__TAURI_INTERNALS__={
    invoke:async(cmd,payload)=>{
      if(cmd==='plugin:event|listen'){
        const {event,handler}=payload||{};
        mock.listeners.push(event);
        callbacks['listen_'+event]=handler;
        return 1;
      }
      if(cmd==='plugin:event|unlisten')return null;
      if(cmd==='archive'){
        const op=payload.op,args=payload.args||[];
        mock.ops.push(op);
        switch(op){
          case 'boot':return {state:'opened',session,workspace:session.root,created:false,external:false,last_contest:'C1',notices:[]};
          case 'snapshot':return snap();
          case 'ping':return session;
          case 'usage-summary':return {contest:'C1',budgets:[],breakdown:[],tasks:{},conflicts:[],requests:0,tokens:0,actual_micros:{},estimated_micros:{},unknown_cost:0,unstructured:0,rates:[]};
          case 'control-status':return {ok:true,at_ms:Date.now(),systems:{console:{running:true,pid:4242,workspace:session.root},platform:{configured:true,auto_sync:true,last_sync_ms:now,last_error:null,swarm_direct:false},swarm:{running:false,processes:[],state:'stopped'},btfly:{daemon:false,desktop:false,running:false,tasks:{total:0,running:0,paused:0,done:0},state:'idle'}},actions:[],notes:[]};
          case 'platform-status':
            mock.platformCalls++;
            return {ok:true,contest:'C1',configured:true,auto_sync:true,revision:mock.revision,kind_mode:'ctfd',token_state:'saved',sync_interval_ms:2000,gate:{status:'ok',ok:true,checked_ms:now,missing:[]},health:{last_ok_ms:now,last_error:null,error_kind:null,consecutive_failures:0}};
          case 'platform-blood':
            mock.bloodCalls++;
            return {ok:true,contest:'C1',checked_ms:now,entries:{},counts:{total:0,first:0,second:0,third:0,solved_no_blood:0,unsolved:0,unavailable:0,unchecked:0}};
          default:return {ok:true};
        }
      }
      if(cmd==='recording_panel')return {state:'idle'};
      return null;
    },
    transformCallback:(cb,once)=>{const id=nextCb++;callbacks['cb_'+id]=cb;return id},
    unregisterCallback:()=>{},
    metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}},
  };
  window.__emitTauriEvent=(name,payload)=>{
    const handler=callbacks['listen_'+name];
    const cb=handler?callbacks['cb_'+handler]:null;
    if(cb)cb({event:name,id:1,payload});
    return !!cb;
  };
  window.isTauri=true;
}
(async()=>{
  assert.ok(fs.existsSync(path.join(dist,'index.html')),'缺少 ui/dist/index.html');
  const {chromium}=loadPlaywright();
  const {server,url}=await startServer();
  const browser=await chromium.launch({headless:true,executablePath:chromePath(),args:['--force-device-scale-factor=1']});
  try{
    const context=await browser.newContext({viewport:{width:1440,height:900}});
    await context.addInitScript(mockTauri);
    const page=await context.newPage();
    page.on('pageerror',e=>console.log('PAGEERROR',String(e).slice(0,300)));
    await page.goto(url,{waitUntil:'domcontentloaded'});
    await page.locator('main h1',{hasText:'总览'}).waitFor({timeout:15000});
    await page.waitForFunction(()=>window.__mock.platformCalls>=1,null,{timeout:12000});
    const listeners=await page.evaluate(()=>window.__mock.listeners.slice());
    assert.ok(listeners.includes('ccb-core-event'),'应调用 plugin:event|listen 订阅 ccb-core-event：'+JSON.stringify(listeners));
    await page.waitForTimeout(600);
    const base=await page.evaluate(()=>({p:window.__mock.platformCalls,b:window.__mock.bloodCalls}));
    // 慢速兜底为 3s；1.6s 内不应自动轮询（证明不再是 1 秒高频）。
    await page.waitForTimeout(1600);
    const idle=await page.evaluate(()=>({p:window.__mock.platformCalls,b:window.__mock.bloodCalls}));
    assert.equal(idle.p,base.p,'1 秒轮询应已移除（1.6s 内不应自动请求 platform-status）');
    const delivered=await page.evaluate(()=>{
      window.__mock.revision=7;
      return window.__emitTauriEvent('ccb-core-event',{topic:'ticker',data:{rev:1}});
    });
    assert.equal(delivered,true,'ccb-core-event 监听回调应已注册');
    await page.waitForFunction(n=>window.__mock.platformCalls>n,base.p,{timeout:3000});
    await page.waitForFunction(()=>window.__mock.bloodCalls>=1,null,{timeout:3000});
    const after=await page.evaluate(()=>({p:window.__mock.platformCalls,b:window.__mock.bloodCalls,rev:window.__mock.revision}));
    assert.ok(after.p>base.p||after.p>=base.p+1,'收到事件后应立即刷新 platform-status');
    assert.ok(after.b>=1,'revision 变化后应刷新 platform-blood');
    console.log('PASS R2 事件推送：plugin:event|listen 已订阅 ccb-core-event；初始请求',base.p,'次，1.6s 空闲保持',idle.p,'次；事件后 platform-status',after.p,'次、platform-blood',after.b,'次');
  }finally{
    await browser.close();
    server.close();
  }
})().catch(e=>{console.error('FAILED:',e&&e.stack||e);process.exit(1)});
