// 批次 0 E2E：真实 ui/dist + 真实 archive-host + 本机 CTFd mock。
// 覆盖按赛事绑定/凭据只写不回显、门禁自检（含错场与 401）、自动血位、近实时刷新、429 Retry-After 退避、春秋仅绑定不联网。
// 用法：CCB_QA_BIN=target/portable/release node tools/check_platform_batch0.cjs
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),cp=require('node:child_process'),os=require('node:os'),http=require('node:http')
const {chromium}=require(process.env.PW_CORE||'playwright')
const bin=path.resolve(process.env.CCB_QA_BIN||'target/debug')
const dist=path.resolve('ui/dist'),out=path.resolve('target/ui-qa')
fs.mkdirSync(out,{recursive:true})
const wait=ms=>new Promise(r=>setTimeout(r,ms))
const TOKEN='ctfd-batch0-token-7f3a'
const CHUNQIU_TOKEN='login:match_fake-batch0-not-real'
const CONTEST_NAME='批次0平台验收'

async function test(){
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-batch0-e2e-'))
 const install=path.join(tmp,'安装 根'),control=path.join(install,'02-Control'),appDir=path.join(control,'app')
 const dataRoot=control,ws=path.join(dataRoot,'workspace','default')
 fs.mkdirSync(appDir,{recursive:true});fs.mkdirSync(ws,{recursive:true})
 for(const app of ['archive-host','archive-cli']){
  const src=path.join(bin,'ccb-'+app+'.exe')
  assert.ok(fs.existsSync(src),'缺少程序：'+src)
  fs.copyFileSync(src,path.join(appDir,'ccb-'+app+'.exe'))
 }
 const hostExe=path.join(appDir,'ccb-archive-host.exe'),cliExe=path.join(appDir,'ccb-archive-cli.exe')
 const cred=path.join(tmp,'凭据'),models=path.join(tmp,'models-secrets')
 const env={...process.env,CCB_DATA_ROOT:dataRoot,CCB_EXE_DIR:appDir,CCB_MODELS_SECRET_DIR:models,CCB_CREDENTIAL_DIR:cred,LOCALAPPDATA:path.join(tmp,'本机应用数据')}
 const run=(file,args,opt={})=>cp.execFileSync(file,args,{encoding:'utf8',windowsHide:true,stdio:['pipe','pipe','pipe'],env,...opt})
 const local=(op,...args)=>{const r=run(hostExe,['local-request',op],{input:JSON.stringify(args.map(String)),maxBuffer:16*1024*1024});try{return JSON.parse(r)}catch(e){throw new Error('local '+op+' 返回非 JSON: '+r.slice(0,300))}}
 const localAsync=(op,...args)=>new Promise((resolve,reject)=>{
  const child=cp.execFile(hostExe,['local-request',op],{encoding:'utf8',windowsHide:true,env,maxBuffer:16*1024*1024},(err,stdout,stderr)=>{
   if(err)return reject(new Error('local '+op+' failed: '+String(stderr||err.message).slice(-300)))
   try{resolve(JSON.parse(stdout))}catch(e){reject(new Error('local '+op+' 返回非 JSON: '+stdout.slice(0,300)))}
  })
  child.stdin.end(JSON.stringify(args.map(String)))
 })
 let id=''
 const request=(op,...args)=>JSON.parse(run(hostExe,['request-stdin',id,op],{input:JSON.stringify(args.map(String)),env:{...env,CCB_EXPECT_ROOT:fs.realpathSync(ws)},maxBuffer:16*1024*1024}))
 const pingOk=()=>{try{request('ping');return true}catch{return false}}

 // ---- 本机 CTFd mock ----
 const state={hits:[],attemptBodies:[],ctfName:CONTEST_NAME,unauthorized:false,fail429:false,
  tasks:[
   {id:1,name:'批次0签到题',category:'web',value:100,solves:4,solved:true,rows:[
    {team_id:1,team:{id:1,name:'甲队'},date:'2026-12-26T01:00:01+00:00'},
    {team_id:2,team:{id:2,name:'乙队'},date:'2026-12-26T01:00:02+00:00'},
    {team_id:42,team:{id:42,name:'本队'},date:'2026-12-26T01:00:03+00:00'},
    {team_id:3,team:{id:3,name:'丁队'},date:'2026-12-26T01:00:04+00:00'}]},
   {id:2,name:'批次0进阶题',category:'misc',value:200,solves:0,solved:false,rows:[]}
  ]}
 const srv=http.createServer((req,res)=>{
  const u=new URL(req.url||'/','http://127.0.0.1')
  let body='';req.on('data',d=>body+=d);req.on('end',()=>{
   state.hits.push(req.method+' '+u.pathname+u.search)
   const send=(code,obj,headers={})=>{res.writeHead(code,{'content-type':'application/json; charset=utf-8',...headers});res.end(JSON.stringify(obj))}
   if(u.pathname==='/'){res.writeHead(200,{'content-type':'text/html; charset=utf-8'});return res.end('<html><body>CTFd local mock</body></html>')}
   if(u.pathname==='/api/v1/challenges/attempt'){
    state.attemptBodies.push(body)
    return send(400,{success:false,errors:{}})
   }
   const auth=String(req.headers.authorization||'')
   if(!auth.startsWith('Token '))return send(401,{success:false,errors:['unauthorized']})
   if(state.unauthorized&&u.pathname==='/api/v1/users/me')return send(401,{success:false,errors:['expired']})
   if(u.pathname==='/api/v1/users/me')return send(200,{success:true,data:{id:7,name:'测试队员',team_id:42,team:{id:42,name:'本队'}}})
   if(u.pathname==='/api/v1/users/me/solves')return send(200,{success:true,data:state.tasks.filter(t=>t.solved).map(t=>({challenge_id:t.id,date:'2026-12-26T01:00:03+00:00'}))})
   if(u.pathname==='/api/v1/challenges'){
    if(state.fail429)return send(429,{success:false,errors:['too many requests']},{'Retry-After':'2'})
    return send(200,{success:true,data:state.tasks.map(t=>({id:t.id,name:t.name,category:t.category,value:t.value,type:'standard',solves:t.solves,solved_by_me:t.solved}))})
   }
   const mDetail=u.pathname.match(/^\/api\/v1\/challenges\/(\d+)$/)
   if(mDetail){const t=state.tasks.find(x=>String(x.id)===mDetail[1]);if(!t)return send(404,{success:false});
    return send(200,{success:true,data:{id:t.id,name:t.name,category:t.category,value:t.value,type:'standard',description:'<p>'+t.name+' 题干</p>',connection_info:'',files:[]}})}
   const mSolves=u.pathname.match(/^\/api\/v1\/challenges\/(\d+)\/solves$/)
   if(mSolves){const t=state.tasks.find(x=>String(x.id)===mSolves[1]);if(!t)return send(404,{success:false});
    return send(200,{success:true,data:t.rows})}
   if(u.pathname==='/api/v1/configs')return send(200,{success:true,data:{ctf_name:state.ctfName}})
   return send(200,{success:true,data:[]})
  })
 })
 await new Promise(r=>srv.listen(0,'127.0.0.1',r))
 const platform='http://127.0.0.1:'+srv.address().port

 let host,instance=''
 let loginFail=''
 const loginCalls=[]
 const browser=await chromium.launch({channel:'chrome',headless:true})
 let passed=0
 const ok=cond=>{assert.ok(cond);passed+=1}
 try{
  id=JSON.parse(run(cliExe,['init',ws])).workspace_id
  host=cp.spawn(hostExe,['serve',ws,id],{windowsHide:true,stdio:'ignore',env})
  for(let n=0;n<120;n++){if(pingOk())break;await wait(80)}
  assert.ok(pingOk(),'archive host did not start')
  request('contest','c1',CONTEST_NAME)
  request('contest','c2','春秋待验证')
  const ping=request('ping');instance=ping.instance
  const root=fs.realpathSync(ws)
  const session={instance,root,workspace_id:id,pid:ping.pid}
  const page=await browser.newPage({viewport:{width:1440,height:960}})
  page.setDefaultTimeout(15000)
  const errors=[]
  page.on('pageerror',e=>{errors.push(e.message);console.error('PAGEERROR',e.message)})
  page.on('console',msg=>{if(msg.type()==='error'){errors.push(msg.text());console.error('CONSOLEERR',msg.text())}})
  await page.route('**/*',route=>{const u=new URL(route.request().url());if(u.hostname!=='ccb.local')return route.abort();if(u.pathname==='/favicon.ico')return route.fulfill({status:204});return route.fulfill({path:path.join(dist,u.pathname==='/'?'index.html':u.pathname)})})
  await page.exposeFunction('archiveBridge',async(cmd,payload)=>{
   if(cmd==='connector_login_open'){
    loginCalls.push(String(payload&&payload.url||''))
    if(loginFail)throw loginFail
    return null
   }
   let {op,args}=payload||{}
   assert.equal(cmd,'archive')
   args=args||[]
   if(op==='boot')return {state:'opened',session,workspace:root,created:false,external:false,last_contest:'c1',notices:[]}
   if(op==='prefs-last-contest')return {ok:true}
   if(op==='storage-info')return {data_root:dataRoot,install_root:install,base_root:install,redirected:false,default_workspace:root,workspace:root,workspace_id:id,free_bytes:null,recordings_dir:path.join(root,'recordings'),exports_dir:path.join(root,'exports'),backups_dir:path.join(root,'backups'),custom:{recordings:false,exports:false,backups:false},backups:[],cache_bytes:0,cache_files:0,migration:null}
   if(op==='open'||op==='reconnect')return ping
   if(op.startsWith('platform-'))return localAsync(op,root,id,String(args[0]??'{}'))
   if(op==='snapshot'||op==='timeline'||op==='watch-status'||op==='blood-list')return request(op,...args)
   if(op==='automation-status')return {ok:true,at_ms:Date.now(),tick_seconds:20,rules:[]}
   if(op==='models-info'){const app=()=>({interface:null,model:null,saved_ms:null,last_check:null,last_backup:null,status:{state:'unconfigured',label:'未配置'}});return {schema:'models-v2',interfaces:[],apps:{swarm:app(),btfly:app(),console:app()},files:{swarm_env:{path:'',exists:false,has_model_config:false,placeholder:false},btfly_env:{path:'',exists:false,has_model_config:false,placeholder:false}},assignments:null}}
   if(op==='harness-status')return {ok:true,model:{configured:true,interface:'mock',model:'mock-model',verified:true},sessions:0,skills:0,experiences:0,automation:null}
   if(op==='settings-list')return {ok:true,settings:{groups:[]}}
   if(op==='usage-summary')return {contest:'c1',budgets:[],breakdown:[],tasks:{},conflicts:[],requests:0,tokens:null,actual_micros:{},estimated_micros:{},unknown_cost:0,unstructured:0,rates:[]}
   if(op==='control-status')return {ok:true,at_ms:Date.now(),systems:{console:{running:true,pid:ping.pid,workspace:root},platform:{configured:false,auto_sync:false,last_sync_ms:null,last_error:null,swarm_direct:false},swarm:{running:false,processes:[],state:'idle'},btfly:{daemon:false,desktop:false,running:false,tasks:{total:0,running:0,paused:0,done:0},state:'idle'}},actions:[],notes:[]}
   return {ok:true}
  })
  await page.addInitScript(()=>{window.isTauri=true;window.__TAURI_INTERNALS__={invoke:(cmd,payload)=>window.archiveBridge(cmd,payload),transformCallback:()=>1,unregisterCallback:()=>{},metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}}}})
  await page.goto('https://ccb.local/',{waitUntil:'domcontentloaded'})
  await page.getByLabel('当前赛事').waitFor()
  await page.locator('aside nav button',{hasText:'比赛工具'}).first().click()
  await page.locator('[data-testid=page-tabs] [role=tab]',{hasText:'平台与派发'}).first().click()
  const panel=page.locator('.plat-panel')
  await panel.waitFor()
  await panel.locator('.plat-kv').waitFor()
  const kindOpts=await page.locator('#plat-kind option').allTextContents()
  ok(kindOpts.some(x=>x.includes('CTFd'))&&kindOpts.some(x=>x.includes('春秋网页（待实机验证，不可用）'))&&kindOpts.some(x=>x.includes('自动识别')),'平台类型三选 + 春秋标注不可用')
  ok((await panel.innerText()).includes('连接后自动启用蜂群直读'),'连接器文案明确：连接后自动启用蜂群直读')
  ok((await page.getByRole('button',{name:'保存并启用蜂群直读',exact:true}).count())===0,'不再有单独「保存并启用蜂群直读」按钮')
  ok((await page.getByRole('button',{name:'使用本地桥',exact:true}).count())===0,'不再有单独「使用本地桥」按钮')
  ok((await panel.locator('details.plat-adv').count())===1&&!(await panel.locator('details.plat-adv').evaluate(el=>el.open)),'高级选项默认折叠在平台连接器卡片内')

  // 0) 第 3 条：内嵌登录入口在所有登录模式可见可点；URL 规范化 https；失败不吞、给出手动 Token 兜底
  const loginBtn=panel.locator('.plat-login-open')
  ok(await loginBtn.count()===1,'平台连接器提供内嵌登录按钮')
  for(const mode of ['本机浏览器检测','手动会话 Token','账号密码','手动 Cookie 兜底']){
   await page.getByRole('button',{name:mode,exact:true}).click()
   ok(await loginBtn.isVisible()&&await loginBtn.isEnabled(),'内嵌登录按钮在「'+mode+'」模式可见可点')
  }
  await page.getByRole('button',{name:'手动会话 Token',exact:true}).click()
  await loginBtn.click()
  await panel.locator('.plat-msg.warn',{hasText:'请先填写平台网址'}).waitFor()
  ok(loginCalls.length===0,'未填平台网址时点内嵌登录不调用 connector_login_open，只给明确提示')
  await page.locator('#bridge-race-url').fill('ctf.example.com/contest/1')
  await panel.locator('.plat-login-actions .plat-field-hint',{hasText:'https://ctf.example.com/contest/1'}).waitFor()
  ok(true,'裸域名规范化为 https：https://ctf.example.com/contest/1')
  await loginBtn.click()
  await page.waitForFunction(()=>{const el=document.querySelector('.plat-login .plat-msg.ok');return !!(el&&el.textContent&&el.textContent.includes('已打开内嵌登录窗口'))})
  ok(loginCalls.length===1&&loginCalls[0]==='https://ctf.example.com/contest/1','connector_login_open 收到规范化 https URL：'+loginCalls[0])
  ok((await loginBtn.innerText()).includes('再次打开登录窗'),'打开成功后按钮变为「再次打开登录窗」')
  ok((await panel.locator('.plat-msg.ok').filter({hasText:'无需复制 Cookie 到聊天'}).count())>0,'成功后提示在内嵌窗完成验证后点检测/连接，无需复制 Cookie')
  loginFail='unknown command connector_login_open not found'
  await loginBtn.click()
  await panel.locator('.plat-msg.fail',{hasText:'内嵌登录打开失败'}).waitFor()
  const loginFailText=await panel.locator('.plat-msg.fail').filter({hasText:'内嵌登录打开失败'}).first().innerText()
  ok(loginFailText.includes('未提供内嵌登录命令')&&loginFailText.includes('手动会话 Token'),'命令缺失失败不吞：显示失败原因与手动 Token 兜底')
  loginFail=''
  await page.locator('#bridge-race-url').fill('')

  // 1) CTFd 通过统一连接器：平台网址 + 手动会话 Token + 自动同步 → 连接并同步 → 自动自检 → 门禁通过
  await page.locator('#bridge-race-url').fill(platform)
  await page.getByRole('button',{name:'手动会话 Token',exact:true}).click()
  await page.locator('#bridge-session').fill(TOKEN)
  if(!(await page.locator('#plat-auto-sync').isChecked()))await page.locator('#plat-auto-sync').check()
  await page.locator('#plat-sync-interval').fill('2')
  await page.getByRole('button',{name:'连接并同步',exact:true}).click()
  await page.locator('.plat-gate-badge.ok').waitFor()
  ok((await page.locator('.plat-gate-badge').innerText()).includes('已连通 · 自动同步可用'),'门禁通过徽标：已连通 · 自动同步可用')
  await page.getByText('平台地址可达',{exact:false}).first().waitFor()
  const checksText=await page.locator('.plat-gate-checks').innerText()
  for(const label of ['平台地址可达','平台类型识别','登录凭据格式','鉴权与账号/队伍身份','拉取题单','我方已解状态','解出榜/血位能力','提交权限探测','赛事/赛季匹配'])
   ok(checksText.includes(label),'自检项可见：'+label)
  ok((await page.locator('.plat-gate-check.fail').count())===0,'自检全部通过无 fail 项')
  ok(state.attemptBodies.length>=1&&state.attemptBodies.every(b=>b==='{}'),'提交权限探测只发空对象，未发送 flag')
  ok(state.hits.some(h=>h.includes('/api/v1/challenges/1/solves?per_page=')),'自检探测了解出榜接口')
  ok((await page.locator('#bridge-session').inputValue())==='','保存后令牌输入框清空不回显')
  ok(!(await panel.innerText()).includes(TOKEN),'界面不回显明文令牌')
  const swarmRow=await panel.locator('.plat-conn-status > div',{hasText:'蜂群直读（随连接自动启用）'}).innerText()
  ok(swarmRow.includes('已写入'),'状态区显示：蜂群直读（随连接自动启用）: 已写入（实际：'+swarmRow.replace(/\s+/g,' ')+'）')
  const info1=local('platform-info',root,id,JSON.stringify({contest:'c1'}))
  ok(info1.ok===true&&info1.config.has_token===true&&info1.config.token_state==='saved','platform-info：has_token=true token_state=saved')
  ok(!JSON.stringify(info1).includes(TOKEN),'platform-info 不回显明文 token')
  const status1=local('platform-status',root,id,JSON.stringify({contest:'c1'}))
  ok(status1.ok===true&&status1.connected===true&&status1.gate&&status1.gate.status==='ok','platform-status 已连通且 gate ok')
  ok(status1.sync_interval_ms===2000&&status1.auto_sync===true,'同步间隔 2000ms、自动同步开启')
  ok(status1.token_state==='saved'&&status1.blood_capability==='ok','token_state=saved、解出榜能力 ok')

  // 凭据落盘：工作区/凭据目录/绑定 JSON 无明文；蜂群直读 .env 在安装目录内
  const walk=d=>fs.readdirSync(d,{withFileTypes:true}).flatMap(e=>e.isDirectory()?walk(path.join(d,e.name)):[path.join(d,e.name)])
  for(const f of walk(ws)){let b;try{b=fs.readFileSync(f)}catch(e){if(['EBUSY','EPERM','EACCES','ENOENT'].includes(e.code))continue;throw e}assert.ok(!b.includes(TOKEN),'工作区不得含明文 token：'+f)}
  const secretFiles=fs.existsSync(models)?walk(models):[]
  ok(secretFiles.length>0,'凭据以密文保存于本机密钥目录')
  for(const f of secretFiles){assert.ok(!fs.readFileSync(f,'utf8').includes(TOKEN),'凭据目录密文不得含明文 token：'+f)}
  const bindings=path.join(dataRoot,'settings','platform','bindings.json')
  ok(fs.existsSync(bindings)&&!fs.readFileSync(bindings,'utf8').includes(TOKEN),'按赛事绑定 json 不含明文 token')
  const swarmEnv=path.join(install,'01-Swarm','extension','.env')
  ok(fs.existsSync(swarmEnv)&&fs.readFileSync(swarmEnv,'utf8').includes(TOKEN),'蜂群直读环境写入安装目录 01-Swarm/extension/.env')

  // 2) 错场校验 + 401 过期 → 失败暂停 → 重试恢复
  state.ctfName='别的杯赛'
  await page.getByRole('button',{name:'重试自检',exact:true}).click()
  await page.locator('.plat-gate-badge.bad',{hasText:'未连通 · 已暂停'}).waitFor()
  ok((await page.locator('.plat-gate-badge').innerText()).includes('未连通 · 已暂停'),'错场门禁失败显示已暂停')
  const mismatch=await page.locator('.plat-gate-checks').innerText()
  ok(mismatch.includes('赛事/赛季匹配')&&mismatch.includes('不一致'),'错场校验提示平台赛名与当前赛事不一致')
  ok((await page.locator('.plat-gate-check.fail').count())>=1,'错场存在 fail 自检项')
  state.ctfName=CONTEST_NAME
  await page.getByRole('button',{name:'重试自检',exact:true}).click()
  await page.locator('.plat-gate-badge.ok').waitFor()
  state.unauthorized=true
  await page.getByRole('button',{name:'重试自检',exact:true}).click()
  await page.locator('.plat-gate-badge.bad').waitFor()
  const infoExpired=local('platform-info',root,id,JSON.stringify({contest:'c1'}))
  ok(infoExpired.config.token_state==='expired'&&infoExpired.config.has_token===true,'401 后 token_state=expired 且仍有密文')
  ok(infoExpired.config.gate&&infoExpired.config.gate.status==='failed'&&infoExpired.config.gate.error_kind==='auth_expired','401 门禁失败 error_kind=auth_expired')
  state.unauthorized=false
  await page.getByRole('button',{name:'重试自检',exact:true}).click()
  await page.locator('.plat-gate-badge.ok').waitFor()
  ok(true,'平台恢复后可重新自检通过')

  // 3) 自动血位：解出榜前 3 支不同队伍；本队第 3 → 三血
  let tick=await localAsync('status-sync-tick',root,id,JSON.stringify({force:true}))
  ok(tick.ok===true&&Array.isArray(tick.results),'status-sync-tick 返回结果列表')
  let snap=request('snapshot'),tasks=snap.tasks.filter(t=>t.contest==='c1')
  for(let n=0;n<80&&tasks.length<2;n++){await wait(120);snap=request('snapshot');tasks=snap.tasks.filter(t=>t.contest==='c1')}
  ok(tasks.length===2,'自动同步入档 2 题')
  let blood1=local('platform-blood',root,id,JSON.stringify({contest:'c1'}))
  for(let n=0;n<50;n++){
   const es=Object.values(blood1.entries||{})
   if(blood1.ok===true&&es.some(e=>e.status==='third')&&es.some(e=>e.status==='unsolved')&&blood1.counts&&blood1.counts.third===1)break
   await wait(100);blood1=local('platform-blood',root,id,JSON.stringify({contest:'c1'}))
  }
  ok(blood1.ok===true,'platform-blood 返回 ok')
  const entries1=Object.values(blood1.entries||{})
  const third=entries1.find(e=>e.status==='third')
  ok(!!third&&third.label==='三血'&&third.our_rank===3&&third.our_team==='本队'&&third.solves_count===4,'本队第 3 解出 → 三血（ours_rank=3, solves_count=4）')
  ok(Array.isArray(third.top)&&third.top.length===3&&third.top.map(x=>x.team).join(',')==='甲队,乙队,本队','血位前三队伍按解出时间取前 3 支不同队伍：'+JSON.stringify(third.top))
  ok(entries1.some(e=>e.status==='unsolved')&&blood1.counts&&blood1.counts.third===1,'另一题未解出；计数三血 1')
  await page.locator('aside nav button',{hasText:'屏幕墙'}).first().click()
  await page.locator('.bloodstrip').waitFor()
  await page.waitForFunction(()=>{const el=document.querySelector('.bloodstrip');return el&&/三血\s*1/.test(el.textContent||'')},{timeout:5000})
  ok(true,'屏幕墙小栏自动刷新我方血位：三血 1（约 1–2 秒状态轮询）')

  // 4) 榜单变化 → 本队掉出前 3 → 已解出·无血位；界面近实时更新
  state.tasks[0].solves=5
  state.tasks[0].rows.unshift({team_id:4,team:{id:4,name:'戊队'},date:'2026-12-26T00:59:00+00:00'})
  await localAsync('status-sync-tick',root,id,JSON.stringify({force:true}))
  const blood2=local('platform-blood',root,id,JSON.stringify({contest:'c1'}))
  const noBlood=Object.values(blood2.entries||{}).find(e=>e.task===third.task||e.status==='solved_no_blood')
  const solvedNo=Object.values(blood2.entries||{}).find(e=>e.status==='solved_no_blood')
  ok(!!solvedNo&&solvedNo.label==='已解出 · 无血位'&&solvedNo.our_rank===4,'榜单新增更快队伍后本队第 4 → 已解出·无血位')
  ok(blood2.counts&&blood2.counts.third===0&&blood2.counts.solved_no_blood===1,'血位计数更新为三血 0 / 无血位 1')
  await page.waitForFunction(()=>{const el=document.querySelector('.bloodstrip');return el&&/三血\s*0/.test(el.textContent||'')},{timeout:5000})
  ok(await page.locator('.bloodstats').count()===0,'旧血位统计块已移除；仅保留屏幕墙/总览小栏我方血位（三血 0，不显示无血位）')

  // 5) 429 + Retry-After 退避与恢复
  state.fail429=true
  const tick429=await localAsync('status-sync-tick',root,id,JSON.stringify({force:true}))
  const r429=(tick429.results||[]).find(x=>x.contest==='c1')
  ok(!!r429&&r429.ok===false&&r429.error_kind==='rate_limited','429 退避结果 error_kind=rate_limited')
  const st429=local('platform-status',root,id,JSON.stringify({contest:'c1'}))
  ok(st429.health&&st429.health.retry_after_ms===2000,'解析 Retry-After: 2 → retry_after_ms=2000')
  ok(st429.health&&st429.health.consecutive_failures>=1&&st429.health.next_attempt_ms-st429.health.last_attempt_ms>=1500&&st429.health.next_attempt_ms-st429.health.last_attempt_ms<=2500,'退避下一次尝试约 2 秒后')
  ok(String(st429.health.last_error||'').includes('HTTP 429'),'最后错误包含 HTTP 429')
  state.fail429=false
  await localAsync('status-sync-tick',root,id,JSON.stringify({force:true}))
  const stRec=local('platform-status',root,id,JSON.stringify({contest:'c1'}))
  ok(stRec.health&&stRec.health.consecutive_failures===0&&!stRec.health.last_error,'429 恢复后连续失败清零、错误清空')

  // 6) 春秋：仅保存绑定 + 凭据，不发起网络；界面标待验证不可用
  await page.locator('aside nav button',{hasText:'比赛工具'}).first().click()
  await page.locator('[data-testid=page-tabs] [role=tab]',{hasText:'平台与派发'}).first().click()
  await panel.locator('.plat-kv').waitFor()
  await page.getByLabel('当前赛事').selectOption('c2')
  await panel.getByText('当前赛事：春秋待验证').waitFor()
  await page.waitForFunction(()=>{const el=document.querySelector('#plat-base');return el&&el.value===''})
  await panel.locator('details.plat-adv > summary').click()
  await page.locator('#plat-kind:not([disabled])').waitFor()
  await page.locator('#plat-kind').selectOption('chunqiu')
  ok((await page.locator('#plat-kind option:checked').innerText()).includes('待实机验证，不可用'),'春秋类型选项标注待实机验证不可用')
  await page.locator('#plat-contest-link').fill('https://match.ichunqiu.com/index?k=batch0key')
  await page.locator('#plat-token').fill(CHUNQIU_TOKEN)
  await page.getByRole('button',{name:'保存绑定',exact:true}).click()
  await page.locator('.plat-gate-badge.muted',{hasText:'待验证不可用'}).waitFor()
  let infoC2=null
  for(let n=0;n<100;n++){infoC2=local('platform-info',root,id,JSON.stringify({contest:'c2'}));if(infoC2.ok===true&&infoC2.config&&infoC2.config.gate&&infoC2.config.gate.status==='unverified')break;await wait(100)}
  await panel.getByText('春秋适配尚未实机验证').first().waitFor()
  const chunqiuText=await panel.innerText()
  ok(chunqiuText.includes('待实机验证')&&chunqiuText.includes('不发起真实同步'),'春秋保存后醒目提示待实机验证、不发起真实同步')
  ok(infoC2.ok===true&&infoC2.config.kind==='chunqiu','c2 绑定类型为 chunqiu')
  ok(infoC2.config.contest_key==='batch0key'&&infoC2.config.base_url==='https://match.ichunqiu.com/index?k=batch0key','解析保存比赛 k 并规范化为春秋比赛链接')
  ok(infoC2.config.has_token===true&&infoC2.config.token_state==='saved'&&infoC2.config.unverified===true&&infoC2.config.supported===false,'春秋凭据已保存且标记 unverified/supported=false')
  ok(infoC2.config.gate&&infoC2.config.gate.status==='unverified','春秋门禁状态 unverified')
  ok(!JSON.stringify(infoC2).includes(CHUNQIU_TOKEN),'春秋凭据不回显')
  const stC2=local('platform-status',root,id,JSON.stringify({contest:'c2'}))
  ok(stC2.ok===true&&stC2.paused===true&&stC2.sync_available===false&&stC2.status==='unverified','春秋状态：暂停同步、专属 unverified 文案')
  const tickC2=await localAsync('status-sync-tick',root,id,JSON.stringify({force:true,contest:'c2'}))
  ok(tickC2.ok===true&&(tickC2.results||[]).length===0,'春秋不进入后台同步循环（tick 无动作）')

  await page.screenshot({path:path.join(out,'batch0-platform.png')})
  assert.deepEqual(errors,[],'页面不应有 console/page 错误')
  console.log('PLATFORM BATCH0 E2E PASS ('+passed+' checks) hits='+state.hits.length)
 }finally{
  try{request('shutdown')}catch(e){}
  try{host&&host.kill()}catch(e){}
  srv.close();await browser.close();await wait(150)
  try{fs.rmSync(tmp,{recursive:true,force:true})}catch(e){}
 }
}
test().catch(e=>{console.error('FAILED',e&&e.stack||e);process.exit(1)})
