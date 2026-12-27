// 第 07 批 UI 验收：总览「AI 调度助手」（真实 archive-host / archive-cli + 构建后的 ui/dist + 本地 mock HTTP 子进程）。
// 覆盖：
// 1) 未连接中控台：总览助手卡显示说明与 [去连接模型]，隐私说明可见；
// 2) [去连接模型] 跳设置 → 模型与接口三张端卡 → 中控台经通用 API + mock 连接成功（保存到中控台设置，不读 .env）；
// 3) 总览显示模型/状态/可选问题/隐私说明 → 点 [分析当前赛况]（分析中…）→ mock JSONL 收到 POST /v1/chat/completions，
//    Authorization 带密钥，请求体含系统提示与本地赛况摘要（题目数/待复核）且不含明文 key、文件路径；
//    页面显示回复（保留换行）与「需人工确认」提示；
// 4) 401 认证失败：mock 对 Bearer 含 bad- 返回 401 → 页面显示中文错误与设置引导，且不回显密钥。
// 运行: NODE_PATH=<playwright-core 所在 node_modules> CCB_QA_BIN=target/release node tools/check_ai_assistant.cjs
const {chromium}=require(process.env.PW_CORE||'playwright'),fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),cp=require('node:child_process'),os=require('node:os')
const dist=path.resolve('ui/dist'),out=path.resolve('target/ui-qa/ai-assistant')
fs.mkdirSync(out,{recursive:true})
const bin=path.resolve(process.env.CCB_QA_BIN||'target/release')
const exeName=app=>'ccb-'+app+'.exe'
const NL=String.fromCharCode(10)
const squash=s=>String(s).replaceAll(NL,' ').replaceAll(String.fromCharCode(13),' ').replaceAll(String.fromCharCode(9),' ').replace(/ +/g,' ').trim()
const norm=p=>String(p).split(String.fromCharCode(92)).join('/')
async function test(){
 const browser=await chromium.launch({channel:'chrome',headless:true})
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-ai-assistant-'))
 // 临时安装布局：<tmp>/安装 根/02-Control/app/*.exe（data_root=02-Control，install_root=安装 根）。
 const install=path.join(tmp,'安装 根')
 const control=path.join(install,'02-Control')
 const appDir=path.join(control,'app')
 const dataRoot=control
 const ws=path.join(dataRoot,'workspace','default')
 const modelsFile=path.join(dataRoot,'settings','models.json')
 fs.mkdirSync(appDir,{recursive:true})
 fs.mkdirSync(ws,{recursive:true})
 for(const app of ['archive-host','archive-cli']){
  const src=path.join(bin,exeName(app))
  assert.ok(fs.existsSync(src),'缺少 release 程序：'+src+'（先构建 Rust 或用 CCB_QA_BIN 指定）')
  fs.copyFileSync(src,path.join(appDir,exeName(app)))
 }
 const hostExe=path.join(appDir,'ccb-archive-host.exe')
 const cliExe=path.join(appDir,'ccb-archive-cli.exe')
 const env={...process.env,CCB_DATA_ROOT:dataRoot,CCB_EXE_DIR:appDir,CCB_MODELS_SECRET_DIR:path.join(tmp,'models-secrets'),CCB_CREDENTIAL_DIR:path.join(tmp,'凭据'),LOCALAPPDATA:path.join(tmp,'本机应用数据')}
 let host=null,id='',mock=null
 const run=(file,args,opt={})=>cp.execFileSync(file,args,{encoding:'utf8',windowsHide:true,stdio:['pipe','pipe','pipe'],env,...opt})
 const local=(op,...args)=>JSON.parse(run(hostExe,['local-request',op],{input:JSON.stringify(args.map(String))}))
 const request=(op,...args)=>JSON.parse(run(hostExe,['request-stdin',id,op],{input:JSON.stringify(args.map(String)),env:{...env,CCB_EXPECT_ROOT:fs.realpathSync(ws)}}))
 const pingOk=()=>{try{request('ping');return true}catch{return false}}
 const init=JSON.parse(run(cliExe,['init',ws]))
 id=init.workspace_id
 host=cp.spawn(hostExe,['serve',ws,id],{windowsHide:true,stdio:'ignore',env})
 for(let n=0;n<120;n++){if(pingOk())break;await new Promise(r=>setTimeout(r,80))}
 assert.ok(pingOk(),'archive host did not start')
 try{
  // 夹具：赛事 + 3 题（1 待复核、1 缺材料、1 已复核）+ 1 路日志 watcher。
  const noteFile=path.join(tmp,'说明.txt');fs.writeFileSync(noteFile,'本地 AI 调度验收\n')
  const logFile=path.join(tmp,'watch-t2.log');fs.writeFileSync(logFile,'watch-line-1\n')
  request('contest','c-ai','AI 调度验收赛')
  for(const [task,cat,title] of [['t-1','web','待人工复核题'],['t-2','crypto','缺材料题'],['t-3','misc','已复核题']]){
   request('task','c-ai',task,cat,title)
  }
  request('import','c-ai','t-1','note',noteFile,'k-ai-1','0')
  request('review','c-ai','t-1','pending',noteFile,'k-ai-2','1')
  request('import','c-ai','t-3','attachment',noteFile,'k-ai-3','0')
  request('review','c-ai','t-3','done',noteFile,'k-ai-4','1')
  request('watch','c-ai','t-2','note','run-1',logFile)
  const snap0=request('snapshot')
  const t1=snap0.tasks.find(t=>t.task==='t-1')
  assert.ok(t1&&t1.review&&t1.review!=='done','夹具 t-1 应为待人工复核')
  assert.equal(snap0.tasks.filter(t=>t.contest==='c-ai').length,3,'夹具应有 3 题')

  // 本地 mock HTTP 独立子进程：GET /v1/models + POST /v1/chat/completions，请求记录 JSONL。
  // Bearer 含 bad- 时返回 401；正常 chat 延迟 300ms 以便观察「分析中…」。
  const mockKey='mock-key-ai-9x2'
  const logPath=path.join(tmp,'mock-requests.jsonl')
  const mockCode=`const http=require('node:http')
const fs=require('node:fs')
const key=process.argv[2]||''
const logPath=process.argv[3]||''
const send=(res,code,body)=>{res.writeHead(code,{'content-type':'application/json; charset=utf-8'});res.end(JSON.stringify(body))}
const s=http.createServer((req,res)=>{
 const chunks=[]
 req.on('data',c=>chunks.push(c))
 req.on('end',()=>{
  const u=new URL(req.url||'/','http://127.0.0.1')
  const raw=Buffer.concat(chunks).toString('utf8')
  const auth=req.headers['authorization']||''
  const isModels=req.method==='GET'&&u.pathname==='/v1/models'
  const isChat=req.method==='POST'&&u.pathname==='/v1/chat/completions'
  let status=404,response={error:{message:'not found'}}
  if(isModels){
   if(auth==='Bearer '+key){status=200;response={object:'list',data:[{id:'mock-pro',owned_by:'mock'},{id:'mock-lite',owned_by:'mock'}]}}
   else{status=401;response={error:{message:'invalid api key'}}}
  }else if(isChat){
   if(auth.includes('bad-')){status=401;response={error:{message:'invalid api key'}}}
   else if(auth==='Bearer '+key){status=200;response={choices:[{message:{role:'assistant',content:'1. 先处理待复核题目\\n2. 核对回执待核项\\n3. 补齐材料缺失项'}}]}}
   else{status=401;response={error:{message:'invalid api key'}}}
  }
  if(logPath)fs.appendFileSync(logPath,JSON.stringify({method:req.method,path:u.pathname,auth,content_type:req.headers['content-type']||'',body:raw,status})+'\\n')
  console.log('REC '+JSON.stringify({method:req.method,path:u.pathname,status}))
  const delay=isChat?300:0
  setTimeout(()=>send(res,status,response),delay)
 })
})
s.listen(0,'127.0.0.1',()=>console.log('PORT '+s.address().port))
`
  const mockFile=path.join(tmp,'mock-ai-server.cjs')
  fs.writeFileSync(mockFile,mockCode)
  mock=cp.spawn(process.execPath,[mockFile,mockKey,logPath],{stdio:['ignore','pipe','inherit'],windowsHide:true})
  let mockBuf=''
  const mockPort=await new Promise((resolve,reject)=>{
    const timer=setTimeout(()=>reject(new Error('mock server start timeout')),5000)
    mock.stdout.on('data',d=>{
      mockBuf+=d
      let i
      while((i=mockBuf.indexOf(NL))>=0){
        const line=mockBuf.slice(0,i).trim()
        mockBuf=mockBuf.slice(i+1)
        if(line.startsWith('PORT ')){clearTimeout(timer);resolve(Number(line.slice(5)))}
      }
    })
    mock.on('exit',c=>{clearTimeout(timer);reject(new Error('mock server exited '+c))})
  })
  const mockBase='http://127.0.0.1:'+mockPort+'/v1'
  const readJsonl=()=>fs.existsSync(logPath)?fs.readFileSync(logPath,'utf8').split(NL).map(s=>s.trim()).filter(Boolean).map(s=>JSON.parse(s)):[]

  const page=await browser.newPage({viewport:{width:1586,height:992}})
  page.setDefaultTimeout(12000)
  const errors=[];page.on('pageerror',e=>errors.push(e.message))
  await page.route('**/*',route=>{
    const u=new URL(route.request().url())
    if(u.hostname!=='ccb.local')return route.abort()
    if(u.pathname==='/favicon.ico')return route.fulfill({status:204})
    return route.fulfill({path:path.join(dist,u.pathname==='/'?'index.html':u.pathname)})
  })
  page.on('console',m=>{if(process.env.DBG&&m.type()==='error')console.log('CONSOLE',m.text().slice(0,300))})
  await page.exposeFunction('archiveBridge',async(cmd,payload)=>{
    try{
      if(cmd==='recording_panel')return {state:'idle'}
      if(cmd!=='archive')return {state:'idle'}
      const {op,args}=payload||{}
      if(process.env.DBG)console.log('BRIDGE',op,JSON.stringify(args||[]).slice(0,160))
      if(op==='boot')return {state:'error',reason:'test',message:'测试环境未启用自动打开'}
      if(op==='prefs-last-contest')return {ok:true}
      if(op==='open'||op==='reconnect')return request('ping')
      if(op==='shutdown'){const v=request('shutdown',...args);try{host&&host.kill()}catch{}return v}
      if(op==='storage-info'||op.startsWith('storage-')||op==='migrate-preview'||op==='cache-clean')return local(op,...args)
      if(op==='console-ai'){await new Promise(r=>setTimeout(r,500));return local(op,...args)}
      if(op.startsWith('models-'))return local(op,...args)
      return request(op,...args)
    }catch(e){if(process.env.DBG)console.log('BRIDGE-ERR',payload&&payload.op,String(e&&e.message||e).slice(0,300));throw e}
  })
  await page.addInitScript(()=>{window.isTauri=true;window.__TAURI_INTERNALS__={invoke:(cmd,args)=>window.archiveBridge(cmd,args)}})
  const click=name=>page.getByRole('button',{name,exact:true}).click()
  const tab=label=>page.locator('[data-testid=page-tabs] [role=tab]',{hasText:label}).first().click()
  const size=async()=>{
    const bad=await page.evaluate(()=>Array.from(document.querySelectorAll('main,.top,aside,body')).filter(el=>el.scrollWidth>el.clientWidth+1).map(e=>e.tagName))
    assert.deepEqual(bad,[],'页面出现横向溢出：'+JSON.stringify(bad))
  }

  await page.goto('https://ccb.local/')
  await page.getByText('打开比赛档案').waitFor()
  await click('打开工作区')
  await page.getByRole('heading',{name:'AI 调度验收赛'}).waitFor()
  await tab('AI 调度与值守')

  // 1. 未连接状态：助手卡说明 + [去连接模型] + 隐私说明
  const card=page.locator('section.ai-card')
  await card.waitFor()
  assert.ok(squash(await card.locator('.ai-card-title').innerText()).includes('AI 调度助手'),'总览应显示 AI 调度助手卡')
  await card.getByRole('button',{name:'去连接模型',exact:true}).waitFor()
  const unText=squash(await card.innerText())
  assert.ok(unText.includes('中控台尚未连接模型'),'未连接应说明中控台尚未连接模型：'+unText)
  assert.ok(unText.includes('只发送汇总后的本地赛况摘要'),'应显示隐私说明：'+unText)
  assert.ok(unText.includes('不发送文件内容、密钥或平台令牌'),'隐私说明应明确不发送内容/密钥/令牌：'+unText)
  assert.equal(await card.locator('textarea[name="ai_question"]').count(),0,'未连接不应显示问题输入框')
  await card.scrollIntoViewIfNeeded()
  await page.screenshot({path:path.join(out,'01-unconnected.png')})
  console.log('PASS 1 未连接状态：总览助手卡显示说明、[去连接模型] 与隐私说明')

  // 2. 去连接模型 → 设置页中控台经通用 API + mock 连接（模型中心 v2：添加 API 向导 + 中控台绑定）
  await card.getByRole('button',{name:'去连接模型',exact:true}).click()
  await page.getByRole('heading',{name:'模型与接口'}).waitFor()
  const section=page.locator('section.models-v2')
  await section.scrollIntoViewIfNeeded()
  assert.equal(await section.locator('.mc-ov-card').count(),3,'设置页应有三张端卡')
  assert.deepEqual(await section.locator('.mc-ov-card').evaluateAll(els=>els.map(e=>e.dataset.app)),['console','swarm','btfly'],'三张端卡应为中控台/蜂群/BTFLy')
  const consoleCard=section.locator('.mc-ov-card[data-app="console"]')
  assert.ok(squash(await consoleCard.innerText()).includes('中控台'),'应有中控台端卡')
  await section.locator('section[aria-labelledby="mc-api-title"] button',{hasText:'添加 API'}).click()
  const wiz=page.locator('dialog[open] .mc-wizard')
  await wiz.locator('[data-step="1"]').waitFor()
  await wiz.locator('select[name="preset"]').selectOption('generic')
  await wiz.locator('input[name="alias"]').fill('console-generic')
  await wiz.locator('input[name="base_url"]').fill(mockBase)
  await wiz.locator('[data-step="1"] footer button.primary').click()
  await wiz.locator('[data-step="2"]').waitFor()
  await wiz.locator('input[name="api_key"]').fill(mockKey)
  await wiz.locator('[data-step="2"] footer button.primary').click()
  await wiz.locator('[data-step="3"]').waitFor()
  const step3=squash(await wiz.locator('[data-step="3"]').innerText())
  assert.ok(step3.includes('选择模型')&&step3.includes('应用分配'),'模型向导第 3 步应选择模型并指向「应用分配」：'+step3)
  assert.ok(!step3.includes('写入 .env'),'模型向导不应出现「写入 .env」：'+step3)
  await wiz.locator('.mc-model-opt[data-model="mock-pro"] input[type="checkbox"]').check()
  // 本用例只验证中控台保存路径：关闭「保存并应用」三端勾选，避免顺带写入蜂群/BTFLy 的 .env。
  for(const app of ['console','swarm','btfly']){
    const cb=wiz.locator('input[data-apply-app="'+app+'"]')
    if(await cb.count()&&await cb.isChecked())await cb.uncheck()
  }
  await page.screenshot({path:path.join(out,'02-console-wizard.png')})
  await wiz.locator('[data-step="3"] footer button.primary').click()
  await page.locator('dialog[open]').waitFor({state:'detached'})
  const models1=JSON.parse(fs.readFileSync(modelsFile,'utf8'))
  const consoleIface=models1.interfaces.find(i=>i.alias==='console-generic')
  assert.ok(consoleIface&&consoleIface.id,'models.json 应记录 console-generic 接口')
  // 新保存接口会刷新 updated_ms，使测试连接结果过期；重新检查连接后经既有 models-apply(console) 绑定中控台。
  // 注：模型中心 v2 的「保存分配」要求蜂群/BTFLy 同时有有效配置（否则后端拒绝）并会写两侧 .env；中控台连接仍保持不写 .env 的语义。
  const checkRes=local('models-check',consoleIface.id)
  assert.equal(checkRes.ok,true,'console-generic 连接检查应通过')
  local('models-apply','console',consoleIface.id,'mock-pro')
  const models2=JSON.parse(fs.readFileSync(modelsFile,'utf8'))
  assert.equal(consoleIface.base_url,mockBase)
  assert.equal(models2.apps.console.interface,consoleIface.id)
  assert.equal(models2.apps.console.model,'mock-pro')
  assert.ok(models2.apps.console.last_check&&models2.apps.console.last_check.ok===true,'中控台保存应为已验证')
  assert.equal(local('models-info').apps.console.status.state,'verified','models-info 中 console 状态应为 verified')
  assert.ok(!fs.existsSync(path.join(install,'01-Swarm'))&&!fs.existsSync(path.join(install,'03-BTFly')),'连接中控台不应生成蜂群/BTFLy 的 .env 目录')
  const connectLog=readJsonl()
  const modelsGet=connectLog.find(r=>r.method==='GET'&&r.path==='/v1/models')
  assert.ok(modelsGet,'mock 应收到 GET /v1/models')
  assert.equal(modelsGet.auth,'Bearer '+mockKey,'GET /v1/models 应带正确 Bearer')
  await page.screenshot({path:path.join(out,'03-console-connected.png')})
  console.log('PASS 2 去连接模型跳设置：中控台经通用 API 连接成功，models.json apps.console 正确且无 .env 副作用')

  // 3. 回总览：已连接状态 + 问题输入 + 点分析
  await click('总览')
  await tab('AI 调度与值守')
  await page.getByRole('heading',{name:'AI 调度助手'}).waitFor()
  const card2=page.locator('section.ai-card')
  await card2.locator('.ai-status.state-verified').waitFor()
  const connText=squash(await card2.innerText())
  for(const want of ['AI 调度助手','已连接 · 已验证','mock-pro','console-generic','只发送汇总后的本地赛况摘要','不发送文件内容、密钥或平台令牌'])assert.ok(connText.includes(want),'已连接助手卡应显示「'+want+'」：'+connText)
  const q=card2.locator('textarea[name="ai_question"]')
  await q.waitFor()
  assert.equal(await q.getAttribute('placeholder'),'可选：想问的问题，例如先处理哪道题？','问题输入框 placeholder 应符合契约')
  await card2.getByRole('button',{name:'分析当前赛况',exact:true}).waitFor()
  await card2.scrollIntoViewIfNeeded()
  await page.screenshot({path:path.join(out,'04-overview-connected.png')})
  await q.fill('先处理哪道题？')
  const beforeChat=readJsonl().filter(r=>r.path==='/v1/chat/completions').length
  await card2.getByRole('button',{name:'分析当前赛况',exact:true}).click()
  await card2.getByRole('button',{name:'分析中…',exact:true}).waitFor({timeout:4000})
  await card2.locator('.ai-result').waitFor({timeout:9000})
  const chats=readJsonl().filter(r=>r.path==='/v1/chat/completions')
  assert.equal(chats.length,beforeChat+1,'点击分析应恰好发起一次 POST /v1/chat/completions')
  const req=chats.at(-1)
  assert.equal(req.method,'POST','应使用 POST')
  assert.equal(req.path,'/v1/chat/completions','请求路径应为 /v1/chat/completions')
  assert.equal(req.auth,'Bearer '+mockKey,'Authorization 应带中控台密钥')
  assert.match(req.content_type,/application\/json/i,'请求应为 application/json')
  assert.ok(!req.body.includes(mockKey),'请求体不得出现明文 API Key')
  const body=JSON.parse(req.body)
  assert.equal(body.model,'mock-pro','请求体应使用所选模型 mock-pro')
  assert.ok(Array.isArray(body.messages)&&body.messages.length>=2,'请求体应包含 system+user 消息')
  assert.equal(body.messages[0].role,'system','第 1 条消息应为 system')
  assert.ok(body.messages[0].content.includes('本地调度助手'),'系统提示应为本地调度助手：'+body.messages[0].content.slice(0,160))
  assert.ok(body.messages[0].content.includes('本地赛况摘要'),'系统提示应说明只依据本地赛况摘要')
  assert.equal(body.messages[1].role,'user','第 2 条消息应为 user')
  const user=String(body.messages[1].content)
  assert.ok(user.includes('本地赛况摘要'),'用户内容应包含本地赛况摘要：'+user.slice(0,200))
  assert.match(user,/"total"\s*:\s*3/,'context 应包含题目总数 total=3：'+user.slice(0,500))
  assert.match(user,/"todo_review"\s*:\s*1/,'context 应包含待复核数 todo_review=1：'+user.slice(0,500))
  assert.ok(/待人工复核|待复核/.test(user),'context 应包含待复核标记：'+user.slice(0,800))
  assert.ok(user.includes('先处理哪道题'),'用户内容应包含提问内容')
  assert.ok(!user.includes(tmp)&&!user.includes(norm(tmp)),'context 不应包含本地临时目录路径')
  assert.ok(!JSON.stringify(body).includes(mockKey),'整个请求体不得包含明文 key')
  const replyText=await card2.locator('.ai-result-text').evaluate(el=>el.textContent||'')
  assert.ok(replyText.includes('1. 先处理待复核题目'),'页面应显示模型回复第 1 行：'+replyText)
  assert.ok(replyText.includes(NL+'2. 核对回执待核项'),'页面应保留回复换行：'+JSON.stringify(replyText))
  const resultBox=squash(await card2.locator('.ai-result').innerText())
  assert.ok(resultBox.includes('mock-pro'),'结果区应显示模型名：'+resultBox)
  assert.ok(resultBox.includes('以上为模型建议，需人工确认后自行操作；中控台不会自动执行'),'结果区应显示人工确认提醒：'+resultBox)
  await page.screenshot({path:path.join(out,'05-suggestion.png')})
  console.log('PASS 3 分析当前赛况：mock 收到 POST /v1/chat/completions + Bearer，请求体含系统提示/赛况摘要且不含明文 key，页面显示回复与需人工确认提示')

  // 4. 401 认证失败：页面中文错误 + 设置引导，且不回显明文密钥
  local('models-set-secret',consoleIface.id,'bad-key-401')
  await card2.getByRole('button',{name:'分析当前赛况',exact:true}).click()
  const errBox=card2.locator('.ai-error[role="alert"]')
  await errBox.waitFor({timeout:9000})
  const errText=squash(await errBox.innerText())
  assert.ok(/认证失败|HTTP 401|401/.test(errText),'应显示中文认证失败错误：'+errText)
  assert.ok(errText.includes('请检查 设置 → 模型与接口'),'错误提示应引导检查设置 → 模型与接口：'+errText)
  assert.ok(!errText.includes('bad-key-401'),'错误提示不得回显明文 API Key：'+errText)
  assert.equal(await card2.locator('.ai-result').count(),0,'分析失败后不应残留上次结果')
  const badReq=readJsonl().filter(r=>r.path==='/v1/chat/completions').at(-1)
  assert.equal(badReq.auth,'Bearer bad-key-401','失败请求应携带失效后的 Bearer')
  assert.equal(badReq.status,401,'mock 应对 bad- 密钥返回 401')
  assert.ok(!badReq.body.includes('bad-key-401'),'失败请求体也不得包含明文 key')
  await card2.scrollIntoViewIfNeeded()
  await page.screenshot({path:path.join(out,'06-auth-error.png')})
  console.log('PASS 4 401 认证失败：页面显示中文错误与设置引导，不回显明文 key')

  await size()
  assert.deepEqual(errors,[],'页面出现 JS 错误：'+JSON.stringify(errors))
  await page.screenshot({path:path.join(out,'07-final.png')})
  console.log('PASS 5 无页面 JS 错误、无横向溢出')
  console.log('AI ASSISTANT UI CHECK PASSED')
  console.log('截图目录：'+out)
 }finally{
  try{mock&&mock.kill()}catch{}
  try{host&&host.kill()}catch{}
  await browser.close()
  try{fs.rmSync(tmp,{recursive:true,force:true})}catch{}
 }
}
test().catch(e=>{console.error('FAILED:',e&&e.message||e);process.exit(1)})
