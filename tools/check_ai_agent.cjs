// 第 08 批 UI 验收：总览「AI 调度助手」自动调度（AI 操控）模式（真实 archive-host / archive-cli + 构建后的 ui/dist + 本地 mock HTTP 子进程）。
// 覆盖：
// 1) 未连接中控台：自动调度区禁用、白名单说明与「比赛工具 → 困难题交接」配置提示可见；
// 2) 经设置页中控台端卡连接 mock 模型；
// 3) 自动调度第 1 段（3 轮）：mock 脚本依次返回 handoff_tick+rebuild → read_handoff+wp_make → done；
//    检查请求体含自定义系统提示（调度操控 Agent + 动作名）、轮次/目标/题号/上轮结果回传，且不含明文 key 与本地路径；
//    UI 日志出现 4 个成功动作与最终 say；结束后自动 reload，t1 的 WP 标签变为「有正式稿文件，待本人确认」，
//    磁盘 10-WP/WP正式版.md 含「中控台 AI 于」溯源头与正文；
// 4) 自动调度第 2 段（2 轮）：第 1 轮 run_shell+wp_make → 第 2 轮 done；
//    断言 run_shell 被白名单拒绝且无执行副作用，重复 wp_make 因正式稿已存在失败且原文件未被覆写。
// 运行: NODE_PATH=<playwright-core 所在 node_modules> CCB_QA_BIN=target/release node tools/check_ai_agent.cjs
const {chromium}=require(process.env.PW_CORE||'playwright'),fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),cp=require('node:child_process'),os=require('node:os')
const dist=path.resolve('ui/dist'),out=path.resolve('target/ui-qa/ai-agent')
fs.mkdirSync(out,{recursive:true})
const bin=path.resolve(process.env.CCB_QA_BIN||'target/release')
const exeName=app=>'ccb-'+app+'.exe'
const NL=String.fromCharCode(10)
const squash=s=>String(s).replaceAll(NL,' ').replaceAll(String.fromCharCode(13),' ').replaceAll(String.fromCharCode(9),' ').replace(/ +/g,' ').trim()
const norm=p=>String(p).split(String.fromCharCode(92)).join('/')
const walk=d=>fs.readdirSync(d,{withFileTypes:true}).flatMap(e=>e.isDirectory()?walk(path.join(d,e.name)):[path.join(d,e.name)])
async function test(){
 const browser=await chromium.launch({channel:'chrome',headless:true})
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-ai-agent-'))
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
  // 夹具：赛事 + 题 t1 + 交接配置（自动值守开启，交接目录在工作区之外）。
  const bridge=path.join(tmp,'bridge')
  fs.mkdirSync(bridge,{recursive:true})
  request('contest','c-agent','AI 操控验收赛')
  request('task','c-agent','t1','web','自动调度题一')
  const c0=request('snapshot').contests.find(c=>c.id==='c-agent')
  assert.ok(c0,'夹具应生成赛事 c-agent')
  request('handoff-config','c-agent',bridge,'https://ctf.example.com','true','k-agent-hc-1',String(c0.event_revision))
  const confView=request('handoff-view','c-agent','t1')
  assert.ok(confView.config&&confView.config.auto===true,'夹具交接配置应为自动值守开启')
  assert.equal(confView.has_token,false,'夹具未设置平台令牌')

  // 本地 mock HTTP 独立子进程：GET /v1/models + POST /v1/chat/completions，按轮返回脚本序列，请求记录 JSONL。
  const mockKey='mock-key-agent-7k3'
  const logPath=path.join(tmp,'mock-requests.jsonl')
  const mockCode=String.raw`const http=require('node:http')
const fs=require('node:fs')
const key=process.argv[2]||''
const logPath=process.argv[3]||''
const replies=[
 {say:'先自动值守一轮并重建索引',done:false,actions:[{type:'handoff_tick',args:{}},{type:'rebuild',args:{}}]},
 {say:'读取交接并整理 WP',done:false,actions:[{type:'read_handoff',args:{task:'t1'}},{type:'wp_make',args:{task:'t1',content:'# t1 WP\n\n## 思路\n本地档案整理。'}}]},
 {say:'已完成',done:true,actions:[]},
 {say:'x',done:false,actions:[{type:'run_shell',args:{cmd:'whoami'}},{type:'wp_make',args:{task:'t1',content:'# 第二次\n'}}]},
 {say:'完成收尾',done:true,actions:[]}
]
let count=0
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
  const isProbe=isChat&&(raw.includes('"tools"')||raw.includes('"reasoning_effort"'))
  let status=404,response={error:{message:'not found'}}
  if(isModels){
   if(auth==='Bearer '+key){status=200;response={object:'list',data:[{id:'mock-pro',owned_by:'mock'},{id:'mock-lite',owned_by:'mock'}]}}
   else{status=401;response={error:{message:'invalid api key'}}}
  }else if(isChat){
   if(auth!=='Bearer '+key){status=401;response={error:{message:'invalid api key'}}}
   else if(isProbe){
    status=200
    response={id:'chatcmpl-probe',object:'chat.completion',choices:[{index:0,message:{role:'assistant',content:'OK'},finish_reason:'stop'}]}
   }
   else{
    const reply=replies[Math.min(count,replies.length-1)]
    count++
    status=200
    response={id:'chatcmpl-mock',object:'chat.completion',choices:[{index:0,message:{role:'assistant',content:JSON.stringify(reply)},finish_reason:'stop'}]}
   }
  }
  if(logPath)fs.appendFileSync(logPath,JSON.stringify({method:req.method,path:u.pathname,auth,content_type:req.headers['content-type']||'',body:raw,status,probe:isProbe})+'\n')
  console.log('REC '+JSON.stringify({method:req.method,path:u.pathname,status}))
  const delay=isChat?350:0
  setTimeout(()=>send(res,status,response),delay)
 })
})
s.listen(0,'127.0.0.1',()=>console.log('PORT '+s.address().port))
`
  const mockFile=path.join(tmp,'mock-agent-server.cjs')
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
  const chatLog=()=>readJsonl().filter(r=>r.path==='/v1/chat/completions'&&!r.probe)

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
  const bridgeOps=[]
  await page.exposeFunction('archiveBridge',async(cmd,payload)=>{
    try{
      if(cmd==='recording_panel')return {state:'idle'}
      if(cmd!=='archive')return {state:'idle'}
      const {op,args}=payload||{}
      bridgeOps.push(op)
      if(process.env.DBG)console.log('BRIDGE',op,JSON.stringify(args||[]).slice(0,160))
      if(op==='boot')return {state:'error',reason:'test',message:'测试环境未启用自动打开'}
      if(op==='prefs-last-contest')return {ok:true}
      if(op==='open'||op==='reconnect')return request('ping')
      if(op==='shutdown'){const v=request('shutdown',...args);try{host&&host.kill()}catch{}return v}
      if(op==='storage-info'||op.startsWith('storage-')||op==='migrate-preview'||op==='cache-clean')return local(op,...args)
      if(op==='console-ai')return local(op,...args)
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
  const contextOf=req=>{
    const body=JSON.parse(req.body)
    assert.ok(Array.isArray(body.messages)&&body.messages.length>=2,'请求体应包含 system+user 消息')
    const sys=body.messages.find(m=>m.role==='system')
    const userMsg=body.messages.find(m=>m.role==='user')
    assert.ok(sys&&userMsg,'请求体应包含 system 与 user 消息')
    const user=String(userMsg.content)
    const prefix='本地赛况摘要（JSON）：',marker=NL+'问题：'
    const s=user.indexOf(prefix),e=user.lastIndexOf(marker)
    assert.ok(s===0&&e>0,'用户消息格式应符合本地赛况摘要格式：'+user.slice(0,160))
    return {body,system:String(sys.content),user,context:JSON.parse(user.slice(prefix.length,e))}
  }

  await page.goto('https://ccb.local/')
  await page.getByText('打开比赛档案').waitFor()
  await click('打开工作区')
  await page.getByRole('heading',{name:'AI 操控验收赛'}).waitFor()
  await tab('AI 调度与值守')

  // 1. 未连接状态：自动调度区禁用 + 引导
  const card=page.locator('section.ai-card')
  await card.waitFor()
  const offBtn=card.getByRole('button',{name:'自动调度（AI 操控）',exact:true})
  await offBtn.waitFor()
  assert.equal(await offBtn.isDisabled(),true,'未连接模型时自动调度按钮应禁用')
  assert.equal(await card.locator('textarea[name="ai_agent_goal"]').isDisabled(),true,'未连接模型时调度目标输入框应禁用')
  const unText=squash(await card.innerText())
  for(const want of ['自动调度（AI 操控）','中控台可在白名单内自动执行','自动值守','写 WP（仅当该题无正式稿）','重建索引','比赛工具 → 困难题交接','中控台尚未连接模型']){
    assert.ok(unText.includes(want),'未连接总览应显示「'+want+'」：'+unText)
  }
  await card.scrollIntoViewIfNeeded()
  await page.screenshot({path:path.join(out,'01-agent-disabled.png')})
  console.log('PASS 1 未连接中控台：自动调度区禁用并引导去连接，白名单说明与交接配置提示可见')

  // 2. 去连接模型 → 设置页中控台经通用 API + mock 连接（模型中心 v2：添加 API → 分配中控台 → 保存并应用）
  await card.getByRole('button',{name:'去连接模型',exact:true}).click()
  await page.getByRole('heading',{name:'模型与接口'}).waitFor()
  const section=page.locator('section.models-v2')
  await section.scrollIntoViewIfNeeded()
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
  await wiz.locator('.mc-model-opt[data-model="mock-pro"] input[type="checkbox"]').check()
  await wiz.locator('[data-step="3"] footer button.primary').click()
  await page.locator('dialog[open]').waitFor({state:'detached'})
  const consoleIface=JSON.parse(fs.readFileSync(modelsFile,'utf8')).interfaces.find(i=>i.alias==='console-generic')
  assert.ok(consoleIface&&consoleIface.id,'models.json 应记录 console-generic 接口')
  // 向导最终保存接口会刷新 updated_ms，导致测试连接结果过期；重新检查连接后经既有 models-apply(console) 绑定中控台。
  // 注：模型中心 v2 的「保存分配」会强制要求蜂群/BTFLy 也有有效配置（否则后端拒绝），且会写两侧 .env；此处沿用旧「保存并使用」等价的后端中控台绑定命令，保持「中控台连接不生成蜂群/BTFLy .env」语义。
  const checkRes=local('models-check',consoleIface.id)
  assert.equal(checkRes.ok,true,'console-generic 连接检查应通过')
  local('models-apply','console',consoleIface.id,'mock-pro')
  const models1=JSON.parse(fs.readFileSync(modelsFile,'utf8'))
  assert.equal(models1.apps.console.interface,consoleIface.id,'apps.console.interface 应为 console-generic 接口')
  assert.equal(models1.apps.console.model,'mock-pro')
  assert.ok(models1.apps.console.last_check&&models1.apps.console.last_check.ok===true,'中控台保存应为已验证')
  assert.equal(local('models-info').apps.console.status.state,'verified','models-info 中 console 状态应为 verified')
  console.log('PASS 2 设置页中控台连接 mock 模型成功（已验证，mock-pro）')

  // 3. 回总览：自动调度第 1 段（3 轮）
  await click('总览')
  await tab('AI 调度与值守')
  await page.getByRole('heading',{name:'AI 调度助手'}).waitFor()
  const card2=page.locator('section.ai-card')
  await card2.locator('.ai-status.state-verified').waitFor()
  const goalInput=card2.locator('textarea[name="ai_agent_goal"]')
  await goalInput.waitFor()
  assert.equal(await goalInput.inputValue(),'自动调度：根据当前赛况处理最该做的事','调度目标默认值应符合契约')
  const connText=squash(await card2.innerText())
  for(const want of [
    '自动调度（AI 操控）',
    '中控台可在白名单内自动执行：自动值守（建单→派发 BTFLy→收回传→自动提交）、指定题交接、写 WP（仅当该题无正式稿）、重建索引。',
    '自动值守与平台提交需要先在「比赛工具 → 困难题交接」配置交接目录与平台令牌。',
    '以上动作由中控台在本机按白名单自动执行；平台提交使用已保存令牌；可在日志核对每一步结果',
  ])assert.ok(connText.includes(want),'已连接自动调度区应显示「'+want+'」：'+connText)
  await card2.scrollIntoViewIfNeeded()
  await page.screenshot({path:path.join(out,'02-agent-ready.png')})
  const beforeSeg1=chatLog().length
  assert.equal(beforeSeg1,0,'连接阶段不应发起 chat 请求')
  await card2.getByRole('button',{name:'自动调度（AI 操控）',exact:true}).click()
  await card2.getByRole('button',{name:'自动调度中…',exact:true}).waitFor({timeout:4000})
  await card2.getByRole('button',{name:'停止',exact:true}).waitFor({timeout:4000})
  await card2.getByRole('button',{name:'自动调度（AI 操控）',exact:true}).waitFor({timeout:25000})
  await card2.locator('[data-ai-agent-final]').waitFor({timeout:25000})
  const steps1=await card2.locator('.ai-agent-step').evaluateAll(els=>els.map(el=>({cls:el.className,type:el.getAttribute('data-agent-type'),text:el.innerText})))
  assert.deepEqual(steps1.map(s=>s.type),['handoff_tick','rebuild','read_handoff','wp_make'],'第一段动作日志顺序应为 handoff_tick/rebuild/read_handoff/wp_make：'+JSON.stringify(steps1.map(s=>s.type)))
  for(const s of steps1){
    assert.ok(s.cls.includes('ok'),'动作 '+s.type+' 应标记成功：'+s.text)
    assert.ok(s.text.includes('成功'),'动作 '+s.type+' 日志应显示成功：'+s.text)
    assert.ok(s.text.length>s.type.length+4,'动作 '+s.type+' 日志应包含参数/结果摘要：'+s.text)
  }
  const logText1=squash(await card2.locator('[data-ai-agent-log]').innerText())
  for(const name of ['handoff_tick','rebuild','read_handoff','wp_make'])assert.ok(logText1.includes(name),'日志应出现动作 '+name)
  const final1=squash(await card2.locator('[data-ai-agent-final]').innerText())
  assert.ok(final1.includes('已完成'),'结束后应展示模型最终 say「已完成」：'+final1)
  const notePrivacy=squash(await card2.locator('.ai-agent').innerText())
  assert.ok(notePrivacy.includes('可在日志核对每一步结果'),'自动调度区应显示白名单执行说明')
  await page.screenshot({path:path.join(out,'03-agent-done.png')})

  // 请求体断言：3 次 console-ai，自定义系统提示 + 轮次/目标/状态/上轮结果，无明文 key 与本地路径。
  const chats1=chatLog()
  assert.equal(chats1.length,3,'第一段应恰好发起 3 次 POST /v1/chat/completions（3 轮）')
  const actionNames=['handoff_tick','handoff_create','handoff_dispatch','handoff_collect','handoff_submit','read_handoff','wp_make','rebuild']
  for(let i=0;i<chats1.length;i++){
    const req=chats1[i]
    assert.equal(req.method,'POST');assert.equal(req.path,'/v1/chat/completions')
    assert.equal(req.auth,'Bearer '+mockKey,'Authorization 应带中控台密钥')
    assert.match(req.content_type,/application\/json/i,'请求应为 application/json')
    assert.ok(!req.body.includes(mockKey),'请求体不得出现明文 API Key')
    const {body,system,user,context}=contextOf(req)
    assert.equal(body.model,'mock-pro','请求应使用 mock-pro')
    assert.ok(system.includes('调度操控 Agent'),'系统提示应为 AGENT_SYSTEM（含「调度操控 Agent」）：'+system.slice(0,120))
    for(const name of actionNames)assert.ok(system.includes(name),'系统提示白名单应包含动作 '+name)
    assert.ok(system.includes('"done":true')&&system.includes('"actions":[]'),'系统提示应说明 JSON 动作协议')
    assert.equal(context.step,i+1,'context.step 应对应第 '+(i+1)+' 轮')
    assert.equal(context.goal,'自动调度：根据当前赛况处理最该做的事','context.goal 应为调度目标')
    assert.equal(context.state.contest.id,'c-agent','state 应包含赛事 id')
    assert.equal(context.state.contest.handoff_configured,true,'state 应标记交接目录已配置')
    assert.ok(Array.isArray(context.state.tasks)&&context.state.tasks.length===1&&context.state.tasks[0].task==='t1','state.tasks 应包含 t1')
    assert.ok(typeof context.state.tasks[0].wp==='string'&&context.state.tasks[0].revision>=0,'state.tasks 应含 revision 与 WP 状态')
    assert.ok(JSON.stringify(context.state).length<=30000,'state 应保持紧凑（≤30KB）')
    assert.ok(user.includes('第 '+(i+1)+' 轮'),'user 消息应包含轮次提示')
    assert.ok(!user.includes(tmp)&&!user.includes(norm(tmp)),'context 不应包含本地临时目录路径')
    assert.ok(!user.includes(norm(bridge))&&!user.includes(bridge),'context 不应包含交接目录路径')
    assert.ok(!JSON.stringify(body).includes(mockKey),'整个请求体不得包含明文 key')
    if(i===0)assert.ok(Array.isArray(context.last_results)&&context.last_results.length===0,'第 1 轮 last_results 应为空')
    if(i===1){
      const last=JSON.stringify(context.last_results)
      assert.ok(last.includes('handoff_tick')&&last.includes('rebuild'),'第 2 轮应回传上轮 handoff_tick/rebuild 结果：'+last)
      assert.ok(/"ok":true/.test(last),'第 2 轮 last_results 应含成功结果：'+last)
    }
  }
  console.log('PASS 3 自动调度第 1 段：3 轮请求含调度操控 Agent 系统提示/动作名/状态与上轮结果且无明文 key，4 个动作成功、日志与最终 say 可见')

  // 刷新后：快照与 UI 的 t1 WP 标签 + 磁盘 WP正式版.md 溯源头与正文。
  const snap1=request('snapshot')
  const t1a=snap1.tasks.find(t=>t.task==='t1')
  assert.ok(t1a,'快照应包含 t1')
  assert.equal(t1a.wp,'有正式稿文件，待本人确认','刷新后 t1 WP 标签应变为「有正式稿文件，待本人确认」：'+t1a.wp)
  const wpFiles=walk(ws).filter(f=>path.basename(f)==='WP正式版.md'&&f.split(path.sep).some(part=>part.startsWith('t-t1-')))
  assert.equal(wpFiles.length,1,'工作区 t1 下应有唯一的 10-WP/WP正式版.md：'+wpFiles.join(','))
  const wpPath=wpFiles[0]
  assert.ok(norm(wpPath).endsWith('/10-WP/WP正式版.md'),'WP 正式版应位于 10-WP/WP正式版.md：'+wpPath)
  const wpText=fs.readFileSync(wpPath,'utf8')
  assert.ok(wpText.includes('中控台 AI 于'),'WP正式版.md 应含 AI 溯源头：'+wpText.slice(0,160))
  assert.ok(wpText.includes('# t1 WP')&&wpText.includes('## 思路')&&wpText.includes('本地档案整理。'),'WP正式版.md 应含模型正文：'+wpText)
  // UI：题目档案 → t1 详情 WP 行显示新标签。
  await click('题目档案')
  await page.getByRole('heading',{name:'题目档案'}).waitFor()
  const item=page.locator('button.item').filter({hasText:'t1'}).first()
  await item.waitFor()
  await item.click()
  const drawer=page.locator('article.drawer')
  await drawer.waitFor()
  const drawerRows=(await drawer.locator('.row').allInnerTexts()).map(squash)
  const wpRow=drawerRows.find(s=>s.startsWith('WP '))||''
  assert.ok(wpRow.includes('有正式稿文件，待本人确认'),'详情 WP 标签应显示「有正式稿文件，待本人确认」：'+JSON.stringify(drawerRows.slice(0,8)))
  await page.screenshot({path:path.join(out,'04-wp-label.png')})
  await page.getByRole('button',{name:'关闭详情',exact:true}).click()
  await drawer.waitFor({state:'detached'})
  console.log('PASS 4 结束后刷新：t1 快照与界面 WP 标签为「有正式稿文件，待本人确认」，磁盘 WP正式版.md 含溯源头与正文')

  // 4. 自动调度第 2 段：run_shell 被拒 + 重复 wp_make 失败，原稿不被覆写。
  await click('总览')
  await tab('AI 调度与值守')
  await page.getByRole('heading',{name:'AI 调度助手'}).waitFor()
  const card3=page.locator('section.ai-card')
  await card3.locator('.ai-status.state-verified').waitFor()
  const opsBeforeSeg2=bridgeOps.length
  const chatsBeforeSeg2=chatLog().length
  await card3.getByRole('button',{name:'自动调度（AI 操控）',exact:true}).click()
  await card3.getByRole('button',{name:'自动调度中…',exact:true}).waitFor({timeout:4000})
  await card3.getByRole('button',{name:'自动调度（AI 操控）',exact:true}).waitFor({timeout:25000})
  await card3.locator('[data-ai-agent-final]').waitFor({timeout:25000})
  const steps2=await card3.locator('.ai-agent-step').evaluateAll(els=>els.map(el=>({cls:el.className,type:el.getAttribute('data-agent-type'),text:el.innerText})))
  assert.deepEqual(steps2.map(s=>s.type),['run_shell','wp_make'],'第二段动作日志应为 run_shell 与 wp_make：'+JSON.stringify(steps2.map(s=>s.type)))
  assert.ok(steps2[0].cls.includes('fail'),'run_shell 应标记失败：'+steps2[0].text)
  assert.ok(steps2[0].text.includes('动作不在白名单'),'run_shell 应被白名单拒绝且提示动作不在白名单：'+steps2[0].text)
  assert.ok(steps2[1].cls.includes('fail'),'重复 wp_make 应标记失败：'+steps2[1].text)
  assert.ok(/已存在 WP正式版\.md|AI 不覆盖正式稿/.test(steps2[1].text),'重复 wp_make 应因正式稿已存在而失败：'+steps2[1].text)
  const final2=squash(await card3.locator('[data-ai-agent-final]').innerText())
  assert.ok(final2.includes('完成收尾'),'第二段结束应展示模型最终 say「完成收尾」：'+final2)
  const chats2=chatLog().slice(chatsBeforeSeg2)
  assert.equal(chats2.length,2,'第二段应恰好发起 2 次 console-ai 请求（2 轮）')
  const ctx2a=contextOf(chats2[0])
  assert.equal(ctx2a.context.step,1,'第二段第 1 轮 step 应为 1')
  assert.ok(ctx2a.system.includes('调度操控 Agent'),'第二段仍应使用 AGENT_SYSTEM')
  const ctx2b=contextOf(chats2[1])
  assert.equal(ctx2b.context.step,2,'第二段第 2 轮 step 应为 2')
  const last2=JSON.stringify(ctx2b.context.last_results)
  assert.ok(last2.includes('run_shell')&&last2.includes('动作不在白名单'),'run_shell 拒绝结果应回传模型：'+last2)
  assert.ok(last2.includes('wp_make')&&/已存在 WP正式版\.md|AI 不覆盖正式稿/.test(last2),'wp_make 失败错误应回传模型：'+last2)
  const wpTextAfter=fs.readFileSync(wpPath,'utf8')
  assert.equal(wpTextAfter,wpText,'重复 wp_make 失败后原 WP正式版.md 不得被覆写')
  assert.ok(!wpTextAfter.includes('# 第二次'),'WP正式版.md 不得包含第二次内容')
  const seg2Ops=bridgeOps.slice(opsBeforeSeg2)
  assert.ok(!seg2Ops.some(op=>/shell|exec|cmd|whoami|pwsh|powershell/i.test(op)),'run_shell 不应产生任何本机 op 调用：'+JSON.stringify(seg2Ops))
  assert.ok(seg2Ops.includes('wp-ai'),'重复 wp_make 应实际调用 wp-ai 并由服务端拒绝：'+JSON.stringify(seg2Ops))
  assert.ok(!seg2Ops.includes('handoff-tick')&&!seg2Ops.includes('rebuild'),'第二段不应触发未声明的本地动作：'+JSON.stringify(seg2Ops))
  await card3.scrollIntoViewIfNeeded()
  await page.screenshot({path:path.join(out,'05-agent-rejected.png')})
  console.log('PASS 5 第二段：run_shell 被白名单拒绝且无副作用，重复 wp_make 失败且原稿未被覆写')

  await size()
  assert.deepEqual(errors,[],'页面出现 JS 错误：'+JSON.stringify(errors))
  await page.screenshot({path:path.join(out,'06-final.png')})
  console.log('PASS 6 无页面 JS 错误、无横向溢出')
  console.log('AI AGENT UI CHECK PASSED')
  console.log('截图目录：'+out)
 }finally{
  try{mock&&mock.kill()}catch{}
  try{host&&host.kill()}catch{}
  await browser.close()
  try{fs.rmSync(tmp,{recursive:true,force:true})}catch{}
 }
}
test().catch(e=>{console.error('FAILED:',e&&e.message||e);process.exit(1)})
