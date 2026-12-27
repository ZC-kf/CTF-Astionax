// V-P0-04 自动交接闭环 UI 回归：真实 ui/dist 产物 + 注入 window.__TAURI_INTERNALS__ mock，不依赖真实后端。
// 用法：node tools/check_handoff_panel.cjs （可设 PW_CORE / NODE_PATH 指向 playwright-core）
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

function mockApp(){
 // 通知中心按 20s 轮询 automation-status；测试中仅把这个轮询加速到 600ms，便于验证恢复后自动解除。
 const realSetInterval=window.setInterval.bind(window)
 window.setInterval=(fn,ms,...rest)=>realSetInterval(fn,ms===20000?600:ms,...rest)
 const now=Date.now()
 const session={instance:'inst-handoff',root:'C:\\Mock 工作区',workspace_id:'W-MOCK',pid:4242}
 const cfg={bridge:'D:\\CCB-BTFLy-交接',platform:'https://old-platform.example.com',auto:true,auto_start_btfly:false,timeout_minutes:0,retry_max:2,retry_backoff_seconds:60,event_revision:5}
 const contest={id:'C1',name:'2026 自动交接验收',created_ms:now-7200000,event_revision:5,started_ms:now-3600000,equipment:[],wallets:[],handoff_config:{...cfg}}
 const task={handoff:null,tool_report_count:0,evidence_revision:null,receipt_conflict:false,origins:{attachment:1},runs:0,usage_revision:null,contest:'C1',task:'t1',title:'自动交接题',category:'Web',revision:1,head:'h1',review:null,review_label:'待复核',receipt_label:'未登记',needs_receipt_review:false,wp:'WP-t1',source:'attachment',last_ms:now-60000,path:'C:\\Mock 工作区\\t1',unregistered:[]}
 const state={
  cfg,calls:[],readyArgs:[],handoffCalls:[],readyCalls:0,handoffViewCalls:0,automationCalls:0,
  btflyReachable:false,tokenSource:'platform',autoState:'blocked',modelsSynced:false,
 }
 window.__mock=state
 const snap=()=>({timeline:{first_hash:null,items:[],revision:0,head:'h1'},watchers:[],contests:[contest],tasks:[task],workspace_id:'W-MOCK',as_of_ms:Date.now()})
 const ready=()=>({
  ok:true,contest:'C1',configured:!!state.cfg,enabled:!!state.cfg&&state.cfg.auto!==false,
  ready:false,state:'blocked',
  missing:['BTFLy 守护进程未启动','未保存平台令牌（可复用平台配置令牌）'],
  last_error:'上一轮巡检失败：BTFLy 连接被拒绝',
  actions_count:3,
  last_auto:{at_ms:now-60000,actions_count:2,error:'BTFLy 连接被拒绝'},
  config:state.cfg?{...state.cfg}:null,
  has_token:true,token_source:state.tokenSource,
  counts:{total:4,unresolved:1,active:1,returned_unsolved:1,timeout_candidates:0},
  retries:{returned_unsolved:1,retry_max:state.cfg?.retry_max??0,retry_backoff_seconds:state.cfg?.retry_backoff_seconds??0,total_handoffs:2},
  btfly:{reachable:state.btflyReachable,token_present:true,error:state.btflyReachable?null:'connect refused'},
  platform:{configured:true,base_url:'https://ctf.example.com',has_token:true},
 })
 const automationStatus=()=>({ok:true,at_ms:Date.now(),tick_seconds:20,rules:[{
  id:'auto_handoff_btfly',label:'自动交接 BTFLy',enabled:true,state:state.autoState,ready:state.autoState==='ok',
  missing:state.autoState==='blocked'?['未配置交接目录','BTFLy 守护进程未启动']:[],
  error:state.autoState==='error'?'巡检失败':null,
  detail:state.autoState==='ok'?'自动交接正常运行':'自动交接尚未就绪，请检查配置与 BTFLy。',
  actions_count:0,last_ms:now-60000,
 }]})
 async function handleArchive(op,args){
  args=args||[]
  state.calls.push({op,args:args.slice()})
  switch(op){
   case 'boot':return {state:'opened',session,workspace:session.root,created:false,external:false,last_contest:'C1',notices:[]}
   case 'snapshot':return snap()
   case 'timeline':return {first_hash:null,items:[],revision:0,head:'h1'}
   case 'ping':case 'reconnect':return session
   case 'prefs-last-contest':return {ok:true}
   case 'watch-status':return []
   case 'blood-list':return {entries:{},unknown:[]}
   case 'storage-info':return {data_root:'C:\\Mock',install_root:'C:\\Mock',base_root:'C:\\Mock',redirected:false,default_workspace:'C:\\Mock 工作区',workspace:session.root,workspace_id:'W-MOCK',free_bytes:10*1073741824,recordings_dir:'C:\\Mock\\recordings',exports_dir:'C:\\Mock\\exports',backups_dir:'C:\\Mock\\backups',custom:{recordings:false,exports:false,backups:false},backups:[],cache_bytes:0,cache_files:0,migration:null}
   case 'recovery-summary':return {computed_ms:now,workspace_id:'W-MOCK',index_ok:true,last_record_ms:now-60000,last_record_task:'t1',pending_staging:0,inbox_pending:0,tasks_total:1,tasks_without_material:0,verify_bad:0}
   case 'control-status':return {ok:true,at_ms:now,systems:{console:{running:true,pid:4242,workspace:session.root},platform:{configured:true,auto_sync:true,last_sync_ms:now-30000,last_error:null,swarm_direct:false},swarm:{running:true,processes:[{pid:9001,name:'swarm-worker'}],state:'running'},btfly:{daemon:state.btflyReachable,desktop:false,running:false,tasks:{total:1,running:0,paused:0,done:0},state:'idle'}},actions:[],notes:[]}
   case 'platform-info':return {ok:true,config:null,last_run:null,tasks:[],counts:{challenges:0,solved:0,files:0,bytes:0},has_token:true,sync_running:false}
   case 'models-info':{const app=()=>({interface:null,model:null,saved_ms:null,last_check:null,last_backup:null,status:{state:'unconfigured',label:'未配置'}});const env=ok=>({path:ok?'C:\\Mock\\.env':'',exists:ok,has_model_config:ok,placeholder:false});return {schema:'models-v2',interfaces:[],apps:{swarm:app(),btfly:app(),console:app()},files:{swarm_env:env(!!state.modelsSynced),btfly_env:env(!!state.modelsSynced)},assignments:null}}
   case 'harness-status':return {ok:true,model:{configured:true,interface:'mock',model:'mock-model',verified:true},sessions:0,skills:0,experiences:0,automation:null}
   case 'automation-get':return {ok:true,automation:{auto_handoff_btfly:false,tick_seconds:20,max_steps:6,swarm_msg_port:9400,updated_ms:now}}
   case 'automation-status':state.automationCalls+=1;return automationStatus()
   case 'settings-list':return {ok:true,settings:{groups:[]}}
   case 'usage-summary':return {contest:'C1',budgets:[],breakdown:[],tasks:{},conflicts:[],requests:0,tokens:null,actual_micros:{},estimated_micros:{},unknown_cost:0,unstructured:0,rates:[]}
   case 'handoff-view':state.handoffViewCalls+=1;return {handoffs:[],prompt:'',config:state.cfg?{...state.cfg}:null,has_token:true,token_source:state.tokenSource}
   case 'handoff-ready':state.readyCalls+=1;state.readyArgs.push(args[0]);return ready()
   case 'handoff-btfly-start':state.btflyReachable=true;return {ok:true,started:true,already:false,summary:'已启动 BTFLy 守护进程。',btfly:{reachable:true,token_present:true,error:null}}
   case 'handoff-token':return {ok:true}
   case 'handoff-config':{
    const a=args.map(String)
    state.handoffCalls.push(a)
    if(a.length<6)throw new Error('handoff-config 参数不足')
    const [c,bridge,platform,auto,key,expected,extra]=a
    let opt={}
    if(a.length>=7){try{opt=JSON.parse(extra)}catch{throw new Error('handoff-config extra_json 不是有效 JSON')}}
    const rev=Number(expected)
    state.cfg={...state.cfg,bridge,platform,auto:auto==='true',event_revision:Number.isFinite(rev)?rev:state.cfg.event_revision,
     ...(a.length>=7?{auto_start_btfly:opt.auto_start_btfly===true,timeout_minutes:Number(opt.timeout_minutes??0),retry_max:Number(opt.retry_max??0),retry_backoff_seconds:Number(opt.retry_backoff_seconds??0)}:{})}
    state.cfg.event_revision=(Number.isFinite(rev)?rev:state.cfg.event_revision)+1
    contest.handoff_config={...state.cfg}
    contest.event_revision=state.cfg.event_revision
    return {ok:true,event_revision:state.cfg.event_revision}
   }
   default:return {ok:true}
  }
 }
 window.__TAURI_INTERNALS__={
  invoke:async(cmd,payload)=>{
   if(cmd==='archive')return handleArchive(payload.op,payload.args||[])
   if(cmd==='recording_panel')return {state:'idle'}
   if(cmd==='recorder')return {busy:false,screens:[],cameras:[],last:null}
   if(cmd==='plugin:event|listen')return 1
   if(cmd==='plugin:event|unlisten')return null
   return null
  },
  transformCallback:()=>1,
  unregisterCallback:()=>{},
  metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}},
 }
 window.isTauri=true
}

async function main(){
 assert.ok(fs.existsSync(path.join(dist,'index.html')),'缺少 ui/dist/index.html，请先在 ui/ 运行 npm run build')
 const {chromium}=loadPlaywright()
 const {server,url}=await startServer()
 const browser=await chromium.launch({headless:true,executablePath:chromePath(),args:['--force-device-scale-factor=1']})
 const context=await browser.newContext({viewport:{width:1440,height:960}})
 const page=await context.newPage()
 page.setDefaultTimeout(12000)
 const errors=[]
 page.on('pageerror',e=>errors.push('pageerror: '+e.message))
 page.on('console',m=>{if(m.type()==='error')errors.push('console: '+m.text())})
 await page.addInitScript(mockApp)
 let passed=0
 const ok=(cond,msg)=>{assert.ok(cond,msg);passed+=1;console.log('PASS: '+msg)}
 const uuid=/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i
 const mockState=()=>page.evaluate(()=>JSON.parse(JSON.stringify({cfg:window.__mock.cfg,calls:window.__mock.calls,readyArgs:window.__mock.readyArgs,handoffCalls:window.__mock.handoffCalls,readyCalls:window.__mock.readyCalls,handoffViewCalls:window.__mock.handoffViewCalls,automationCalls:window.__mock.automationCalls,btflyReachable:window.__mock.btflyReachable})))
 try{
  await page.goto(url,{waitUntil:'domcontentloaded'})
  await page.locator('main h1').waitFor({timeout:15000})
  await page.waitForFunction(()=>document.querySelectorAll('aside nav button').length===9)
  await page.locator('aside nav button',{hasText:'比赛工具'}).first().click()
  await page.locator('main h1',{hasText:'比赛工具'}).waitFor()
  await page.locator('[data-testid=page-tabs] [role=tab]',{hasText:'交接与提交网关'}).first().click()
  await page.locator('main button',{hasText:'打开当前题详情（交接区块）'}).click()
  const pane=page.locator('.drawer .handoff')
  await pane.waitFor()
  const card=pane.locator('[data-testid=handoff-ready]')
  await card.waitFor()
  await card.locator('.handoff-ready-missing li').first().waitFor()

  console.log('1. 未就绪卡片：黄色徽标 + 缺项 + 统计')
  const badge=card.locator('.handoff-ready-badge')
  ok((await badge.textContent()).trim()==='未就绪','未就绪卡片徽标显示「未就绪」')
  const badgeClass=await badge.getAttribute('class')
  ok(/\bwarn\b/.test(badgeClass)&&/\bblocked\b/.test(badgeClass),'未就绪徽标 class 含 warn/blocked：'+badgeClass)
  ok(!/(^|\s)ok(\s|$)/.test(badgeClass),'未就绪徽标不含绿色 ok class')
  const badgeColor=await badge.evaluate(el=>getComputedStyle(el).color)
  ok(badgeColor!=='rgb(64, 201, 119)','未就绪徽标计算颜色非绿色（'+badgeColor+'）')
  ok((await card.getAttribute('data-state'))==='blocked','卡片 data-state=blocked')
  const cardText=await card.textContent()
  const missingItems=await card.locator('.handoff-ready-missing li').allTextContents()
  ok(missingItems.length===2&&missingItems.includes('BTFLy 守护进程未启动')&&missingItems.includes('未保存平台令牌（可复用平台配置令牌）'),'缺项列表显示 missing：'+missingItems.join(' / '))
  ok(cardText.includes('上一轮巡检失败：BTFLy 连接被拒绝'),'卡片显示 last_error')
  ok(cardText.includes('最近巡检')&&cardText.includes('累计动作 3'),'卡片显示最近巡检与累计动作数')
  ok(cardText.includes('未解回传 1 / 重试上限 2 / 重试间隔 60 秒'),'卡片显示重试统计')
  ok(await card.getByRole('button',{name:'设置本交接专用令牌（可选）',exact:true}).count()===1,'令牌来源为平台时按钮显示「设置本交接专用令牌（可选）」')
  const st0=await mockState()
  ok(st0.readyCalls>=1&&st0.readyArgs[0]==='{"contest":"C1"}','handoff-ready 以单字符串 payload {"contest":"C1"} 调用')

  console.log('1b. 第 15 条：就绪卡显示模型配置真实同步状态（不伪造已连接）')
  const modelBox=card.locator('[data-testid=handoff-ready-models]')
  await modelBox.waitFor()
  ok((await modelBox.getAttribute('data-synced'))==='false','模型环境未写入时 data-synced=false（不伪造已连接）')
  const modelText=await modelBox.innerText()
  ok(modelText.includes('未同步')&&modelText.includes('BTFLy 模型配置')&&modelText.includes('蜂群模型配置')&&modelText.includes('模型配置尚未写入'),'模型配置卡显示真实未同步状态：'+modelText.replace(/\s+/g,' ').slice(0,120))
  ok((await modelBox.getByRole('button',{name:'去模型中心',exact:true}).count())===1,'就绪卡提供「去模型中心」入口')
  await page.evaluate(()=>{window.__mock.modelsSynced=true})
  await page.getByRole('button',{name:'关闭详情',exact:true}).click()
  await page.locator('.drawer').waitFor({state:'detached'})
  await page.locator('main button',{hasText:'打开当前题详情（交接区块）'}).click()
  await pane.waitFor()
  await card.locator('[data-testid=handoff-ready-models][data-synced=true]').waitFor()
  const modelText2=await card.locator('[data-testid=handoff-ready-models]').innerText()
  ok(modelText2.includes('已同步')&&modelText2.includes('已写入模型配置'),'环境文件已写入模型配置时显示已同步（真实字段）：'+modelText2.replace(/\s+/g,' ').slice(0,120))

  console.log('2. 启动 BTFLy 调用 handoff-btfly-start')
  const beforeReady=st0.readyCalls
  await card.getByRole('button',{name:'启动 BTFLy',exact:true}).click()
  await page.waitForFunction(n=>window.__mock.calls.some(c=>c.op==='handoff-btfly-start')&&window.__mock.readyCalls>n,beforeReady)
  const st1=await mockState()
  const startCall=st1.calls.find(c=>c.op==='handoff-btfly-start')
  ok(!!startCall&&startCall.args.length===1&&startCall.args[0]==='{}','启动 BTFLy 调用 handoff-btfly-start，payload={}')
  ok(st1.btflyReachable===true,'启动 BTFLy 后 ready 刷新且按钮因 reachable=true 隐藏')
  await card.getByRole('button',{name:'启动 BTFLy',exact:true}).waitFor({state:'detached'})

  console.log('3. 复用平台配置：7 参 handoff-config')
  const prevRevision=st1.cfg.event_revision
  const beforeConfig=st1.handoffCalls.length
  await card.getByRole('button',{name:'复用平台配置',exact:true}).click()
  await page.waitForFunction(({n,calls})=>window.__mock.handoffCalls.length>n&&window.__mock.readyCalls>calls.ready&&window.__mock.handoffViewCalls>calls.view,{n:beforeConfig,calls:{ready:st1.readyCalls,view:st1.handoffViewCalls}})
  const st2=await mockState()
  const reuseCall=st2.handoffCalls[beforeConfig]
  ok(reuseCall.length===7,'复用平台配置发出 7 参 handoff-config')
  ok(reuseCall[0]==='C1'&&reuseCall[1]==='D:\\CCB-BTFLy-交接','复用调用保留 contest 与 config.bridge')
  ok(reuseCall[2]==='https://ctf.example.com','复用调用 platform=platform.base_url.trim()')
  ok(reuseCall[3]==='true','复用调用保留 config.auto')
  ok(uuid.test(reuseCall[4]),'复用调用第 5 参为 UUID 操作键')
  ok(reuseCall[5]===String(prevRevision),'复用调用 expected=config.event_revision（'+prevRevision+'）')
  let extra={}
  try{extra=JSON.parse(reuseCall[6])}catch{}
  ok(JSON.stringify(extra)===JSON.stringify({auto_start_btfly:false,timeout_minutes:0,retry_max:2,retry_backoff_seconds:60}),'复用调用第 7 参 extra JSON 为当前选项：'+reuseCall[6])

  console.log('4. auto_start_btfly checkbox 即时保存')
  const prevAuto=st2.cfg.event_revision
  const beforeAuto=st2.handoffCalls.length
  const autoCheck=card.locator('.handoff-ready-check input[type=checkbox]')
  ok(await autoCheck.isChecked()===false,'卡片 auto_start_btfly 初始未勾选')
  await autoCheck.check()
  await page.waitForFunction(({n,calls})=>window.__mock.handoffCalls.length>n&&window.__mock.readyCalls>calls.ready&&window.__mock.handoffViewCalls>calls.view,{n:beforeAuto,calls:{ready:st2.readyCalls,view:st2.handoffViewCalls}})
  const st3=await mockState()
  const autoCall=st3.handoffCalls[beforeAuto]
  let autoExtra={}
  try{autoExtra=JSON.parse(autoCall[6])}catch{}
  ok(autoCall.length===7,'auto_start_btfly 即时保存发出 7 参 handoff-config')
  ok(autoCall[1]==='D:\\CCB-BTFLy-交接'&&autoCall[2]==='https://ctf.example.com'&&autoCall[3]==='true','即时保存保留当前 bridge/platform/auto')
  ok(autoCall[5]===String(prevAuto),'即时保存 expected=config.event_revision（'+prevAuto+'）')
  ok(JSON.stringify(autoExtra)===JSON.stringify({auto_start_btfly:true,timeout_minutes:0,retry_max:2,retry_backoff_seconds:60}),'即时保存 extra JSON 切换 auto_start_btfly=true：'+autoCall[6])
  await page.waitForFunction(()=>document.querySelector('[data-testid=handoff-ready] .handoff-ready-check input')?.checked===true)
  ok(await autoCheck.isChecked()===true,'即时保存后 checkbox 保持勾选')
  ok(await page.locator('dialog[open]').count()===0,'即时保存不打开设置弹窗')

  console.log('4b. 第 9 条：旧配置 auto 缺省（undefined）按开启处理')
  const beforeOmit={v:st3.handoffViewCalls,r:st3.readyCalls}
  await page.evaluate(()=>{delete window.__mock.cfg.auto})
  await card.getByRole('button',{name:'刷新状态',exact:true}).click()
  await page.waitForFunction(({v,r})=>window.__mock.handoffViewCalls>v&&window.__mock.readyCalls>r,beforeOmit)
  await page.waitForFunction(()=>/自动值守已开启/.test(document.querySelector('.drawer .handoff')?.textContent||''))
  ok(true,'旧配置缺少 auto 字段时详情显示「自动值守已开启」（auto===undefined 按 true 处理）')
  ok((await card.locator('.handoff-ready-meta').innerText()).includes('自动值守已开启'),'就绪卡元信息显示自动值守已开启')

  console.log('5. 设置弹窗新字段保存参数')
  await pane.getByRole('button',{name:'交接设置',exact:true}).click()
  const dialog=page.locator('dialog[open]')
  await dialog.waitFor()
  const timeoutInput=dialog.locator('input[name=timeout_minutes]')
  const retryInput=dialog.locator('input[name=retry_max]')
  const backoffInput=dialog.locator('input[name=retry_backoff_seconds]')
  const modalAuto=dialog.locator('input[name=auto_start_btfly]')
  ok(await timeoutInput.count()===1&&await retryInput.count()===1&&await backoffInput.count()===1&&await modalAuto.count()===1,'设置弹窗包含 timeout_minutes / retry_max / retry_backoff_seconds / auto_start_btfly')
  ok(await timeoutInput.inputValue()==='0'&&await retryInput.inputValue()==='2'&&await backoffInput.inputValue()==='60','编辑已有配置时使用 config 当前值（0/2/60）')
  ok(await modalAuto.isChecked()===true,'设置弹窗 auto_start_btfly 回显已保存值')
  ok(await dialog.locator('input[name=auto]').isChecked()===true,'交接设置默认开启自动值守：旧配置 auto 缺省时弹窗默认勾选')
  const beforeInvalid=st3.handoffCalls.length
  await timeoutInput.fill('1500')
  await dialog.getByRole('button',{name:'保存设置',exact:true}).click()
  await dialog.locator('.handoff-form-error').waitFor()
  ok(/超时未解分钟数须为 0–1440/.test(await dialog.locator('.handoff-form-error').textContent()),'非法 timeout_minutes 给错误提示')
  ok((await mockState()).handoffCalls.length===beforeInvalid,'非法输入不发出 handoff-config 请求')
  await timeoutInput.fill('45')
  await retryInput.fill('4')
  await backoffInput.fill('120')
  if(!(await modalAuto.isChecked()))await modalAuto.check()
  const prevModal=st3.cfg.event_revision
  const beforeModal=st3.handoffCalls.length
  await dialog.getByRole('button',{name:'保存设置',exact:true}).click()
  await page.waitForFunction(n=>window.__mock.handoffCalls.length>n,beforeModal)
  await dialog.waitFor({state:'detached'})
  const st4=await mockState()
  const modalCall=st4.handoffCalls[beforeModal]
  let modalExtra={}
  try{modalExtra=JSON.parse(modalCall[6])}catch{}
  ok(modalCall.length===7,'设置弹窗保存发出 7 参 handoff-config')
  ok(modalCall[0]==='C1'&&modalCall[1]==='D:\\CCB-BTFLy-交接'&&modalCall[2]==='https://ctf.example.com'&&modalCall[3]==='true','设置弹窗保存 bridge/platform/auto 正确')
  ok(uuid.test(modalCall[4]),'设置弹窗保存第 5 参为 UUID')
  ok(modalCall[5]===String(prevModal),'设置弹窗保存 expected=config.event_revision（'+prevModal+'）')
  ok(JSON.stringify(modalExtra)===JSON.stringify({auto_start_btfly:true,timeout_minutes:45,retry_max:4,retry_backoff_seconds:120}),'设置弹窗 extra JSON 字段与数值正确：'+modalCall[6])
  await page.waitForFunction(()=>{const t=document.querySelector('[data-testid=handoff-ready]')?.textContent||'';return t.includes('重试上限 4')&&t.includes('重试间隔 120 秒')})
  ok(true,'保存后 ready 刷新，卡片显示新重试上限与间隔')

  console.log('6. 通知中心：自动交接告警出现与恢复解除')
  await page.getByRole('button',{name:'关闭详情',exact:true}).click()
  await page.locator('.drawer').waitFor({state:'detached'})
  await page.waitForFunction(()=>document.querySelector('.notify-btn.has-alerts'))
  await page.locator('.notify-btn').click()
  const pop=page.locator('.notify-pop')
  await pop.waitFor()
  const item=pop.locator('[data-key="automation-handoff"]')
  await item.waitFor()
  ok((await item.getAttribute('data-severity'))==='review','通知中心 automation-handoff severity=review')
  ok((await item.getAttribute('data-resolved'))==='false','automation-status blocked 时通知持续中')
  const itemText=await item.textContent()
  ok(itemText.includes('自动交接未就绪'),'blocked 时标题为「自动交接未就绪」')
  ok(itemText.includes('未配置交接目录；BTFLy 守护进程未启动'),'通知 detail 包含 missing 文本：'+itemText)
  await item.click()
  await pop.waitFor({state:'detached'})
  await page.locator('main h1',{hasText:'设置'}).waitFor()
  ok(true,'点击通知跳转设置页且不报错')
  const automationBefore=(await mockState()).automationCalls
  await page.evaluate(()=>{window.__mock.autoState='ok'})
  await page.waitForFunction(n=>window.__mock.automationCalls>n,automationBefore)
  await page.waitForFunction(()=>!document.querySelector('.notify-btn.has-alerts'))
  ok(await page.locator('.notify-btn.has-alerts').count()===0,'规则恢复 ok 后通知徽标不再 active')
  await page.locator('.notify-btn').click()
  const pop2=page.locator('.notify-pop')
  await pop2.waitFor()
  const resolvedItem=pop2.locator('[data-key="automation-handoff"]')
  await resolvedItem.waitFor()
  ok((await resolvedItem.getAttribute('data-resolved'))==='true','规则恢复 ok 后该条目自动标记已解除')
  ok((await resolvedItem.getAttribute('class')).includes('resolved')&&(await resolvedItem.textContent()).includes('已解除'),'已解除条目显示 resolved 样式与「已解除」时间')
  fs.mkdirSync(path.join(root,'target','ui-qa'),{recursive:true})
  await page.screenshot({path:path.join(root,'target','ui-qa','handoff-panel.png')})
  assert.deepEqual(errors,[]) 
  console.log('HANDOFF_PANEL_PASS ('+passed+' checks)')
 } finally {
  await browser.close()
  await new Promise(r=>server.close(r))
 }
}
main().catch(e=>{console.error(e);process.exit(1)})
