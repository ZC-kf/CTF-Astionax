// 模型中心真实后端回归（保留旧夹具；新界面 v2 为主，新 mock 测试见 tools/check_model_center_v2.cjs）。
// A v2 三张接入总览卡（中控台/蜂群/BTFLy 未配置）+ 旧接口档案保留 + 旧版高级区/重复提示已移除；
// B 添加 API 向导：预设下拉覆盖原 9 卡断言（8 预设+自定义）与 Base URL、协议、无外部请求；
// C1 通用 API + 错误密钥 → 中文原因、停留第 2 步、draft 测试不落盘；
// C2 通用 API 完整流（mock HTTP 独立子进程）：测试返回模型 → 搜索/手填/多选保存 → 保存并应用三端 → models.json/.env 正确、真实同步结果展示；
// D API 卡片「测试连接」走 draft 不落盘（复用已保存密钥）；
// F 同地址多 Key：保存第二个接口 swarm-generic（不同 Key）并仅应用到蜂群，两接口并存/可分配/无合并警告；
// G 协调器 claude_code（Claude Code + 国产模型）：默认 deepseek-flash、思考深度保留、保存 payload 与真实后端落盘；
// H 刷新后 claude_code 往返保持、同地址接口保留、旧版精细设置/适配矩阵界面不存在、.env 不串改。
// 夹具：临时安装布局复制 release exe，临时 CCB_DATA_ROOT/CCB_CREDENTIAL_DIR/LOCALAPPDATA，
// Playwright route ccb.local + exposeFunction archiveBridge；models-* 走 archive-host local-request。
// 运行: NODE_PATH=<playwright node_modules> CCB_QA_BIN=target/release node tools/check_model_center.cjs
const {chromium}=require(process.env.PW_CORE||'playwright'),fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),cp=require('node:child_process'),os=require('node:os')
const dist=path.resolve('ui/dist'),out=path.resolve('target/ui-qa/models-simplified')
fs.mkdirSync(out,{recursive:true})
const bin=path.resolve(process.env.CCB_QA_BIN||'target/release')
const exeName=app=>'ccb-'+app+'.exe'
const NL=String.fromCharCode(10)
const squash=s=>String(s).replaceAll(NL,' ').replaceAll(String.fromCharCode(13),' ').replaceAll(String.fromCharCode(9),' ').replace(/ +/g,' ').trim()
const norm=p=>String(p).split(String.fromCharCode(92)).join('/')
async function test(){
 const browser=await chromium.launch({channel:'chrome',headless:true})
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-models-ui-'))
 // 临时安装布局：<tmp>/安装 根/02-Control/app/{ccb-archive-host,ccb-archive-cli,ccb-desktop}.exe
 // 按 ccb-domain::layout：exe 位于 .../02-Control/app 时 base_root=02-Control，install_root=安装 根。
 const install=path.join(tmp,'安装 根')
 const control=path.join(install,'02-Control')
 const appDir=path.join(control,'app')
 const dataRoot=control
 const ws=path.join(dataRoot,'workspace','default')
 const swarmDir=path.join(install,'01-Swarm','extension')
 const btflyDir=path.join(install,'03-BTFly','config')
 const swarmEnv=path.join(swarmDir,'.env')
 const swarmExample=path.join(swarmDir,'.env.example')
 const btflyEnv=path.join(btflyDir,'.env')
 const btflyExample=path.join(btflyDir,'.env.example')
 const modelsFile=path.join(dataRoot,'settings','models.json')
 const cred=path.join(tmp,'凭据')
 fs.mkdirSync(appDir,{recursive:true})
 fs.mkdirSync(ws,{recursive:true})
 for(const app of ['archive-host','archive-cli','desktop']){
   const src=path.join(bin,exeName(app))
   assert.ok(fs.existsSync(src),'缺少 release 程序：'+src+'（先构建 Rust 或用 CCB_QA_BIN 指定）')
   fs.copyFileSync(src,path.join(appDir,exeName(app)))
 }
 const hostExe=path.join(appDir,'ccb-archive-host.exe')
 const cliExe=path.join(appDir,'ccb-archive-cli.exe')
 // 预放 .env.example（供首次保存生成 .env）；BTFLy 另预放带注释/未知键的 .env，验证覆盖保留。
 fs.mkdirSync(swarmDir,{recursive:true})
 fs.mkdirSync(btflyDir,{recursive:true})
 const swarmExampleText=[
   '# 蜂群 (VeriaLabs ctf-agent) 环境变量示例',
   '# 首次保存时从本文件生成 .env，仅覆盖模型中心管理的键',
   'ANTHROPIC_API_KEY=replace-with-your-key',
   'OPENAI_API_KEY=replace-with-your-key',
   'GEMINI_API_KEY=replace-with-your-key',
   'AZURE_OPENAI_ENDPOINT=https://replace-with-your-azure.openai.azure.com/',
   'AZURE_OPENAI_API_KEY=replace-with-your-key',
   'OPENCODE_ZEN_API_KEY=replace-with-your-key',
   'AWS_BEARER_TOKEN=replace-with-your-key',
   'AWS_REGION=us-east-1',
   '# CTFd 平台凭据（模型中心不改写）',
   'CTFD_URL=http://127.0.0.1:8000',
   'CTFD_TOKEN=ctfd_your_token_here',
   ''
 ].join(NL)
 fs.writeFileSync(swarmExample,swarmExampleText)
 const btflyExampleText=[
   '# CLF-BTFly 1.3.1 环境变量示例（启动脚本用 CTF_AGENT_ENV_FILE 指向 .env）',
   'CTF_UPSTREAM_MODEL_BASE_URL=https://replace-with-your-endpoint/v1',
   'CTF_UPSTREAM_MODEL_API_KEY=replace-with-your-key',
   'CTF_MODEL_ID=replace-with-model-id',
   'CTF_MODEL_INCLUDE_STREAM_USAGE=false',
   'CTF_MODEL_SUPPORTS_IMAGES=false',
   '# 多模型块（CTF_MODELS 等）存在时覆盖单模型，模型中心原样保留',
   'CTF_AGENT_NAME=btfly',
   ''
 ].join(NL)
 fs.writeFileSync(btflyExample,btflyExampleText)
 const btflyOriginal=[
   '# BTFLy 本地配置（既有注释必须保留）',
   'CTF_UPSTREAM_MODEL_BASE_URL=https://old.example.invalid/v1',
   'CTF_UPSTREAM_MODEL_API_KEY=old-placeholder-key',
   'CTF_MODEL_ID=old-model',
   'CTF_MODEL_INCLUDE_STREAM_USAGE=false',
   'CTF_AGENT_NAME=btfly',
   '# 用户自定义附加项（未知键必须保留）',
   'CUSTOM_FLAG=keep-me',
   ''
 ].join(NL)
 fs.writeFileSync(btflyEnv,btflyOriginal)
 // 旧数据（schema ccb-models/1，无 preset 字段）：验证新界面兼容保留，不会被清空或改写。
 const legacyModels={
   schema:'ccb-models/1',
   interfaces:[{
     id:'int-legacy01',alias:'legacy-deepseek',vendor:'deepseek',protocol:'openai-chat',
     base_url:'https://api.deepseek.com/v1',account:'旧档案账户',group:'默认',enabled:true,
     models:[{id:'deepseek-chat',label:'DeepSeek Chat',tags:['chat'],favorite:true}],
     notes:'旧版接口档案（回归数据）',updated_ms:1700000000000
   }],
   apps:{
     swarm:{interface:null,model:null,saved_ms:null,last_check:null},
     btfly:{interface:null,model:null,saved_ms:null,last_check:null}
   },
   checks:{}
 }
 fs.mkdirSync(path.dirname(modelsFile),{recursive:true})
 fs.writeFileSync(modelsFile,JSON.stringify(legacyModels,null,2)+NL)
 const env={...process.env,CCB_DATA_ROOT:dataRoot,CCB_EXE_DIR:appDir,CCB_CREDENTIAL_DIR:cred,LOCALAPPDATA:path.join(tmp,'本机应用数据')}
 let host=null,id='',mock=null
 const run=(file,args,opt={})=>cp.execFileSync(file,args,{encoding:'utf8',windowsHide:true,stdio:['pipe','pipe','pipe'],env,...opt})
 const local=(op,...args)=>JSON.parse(run(hostExe,['local-request',op],{input:JSON.stringify(args.map(String))}))
 const request=(op,...args)=>JSON.parse(run(hostExe,['request-stdin',id,op],{input:JSON.stringify(args.map(String))}))
 const init=JSON.parse(run(cliExe,['init',ws]))
 id=init.workspace_id
 host=cp.spawn(hostExe,['serve',ws,id],{windowsHide:true,stdio:'ignore',env})
 for(let n=0;n<120;n++){try{request('ping');break}catch{await new Promise(r=>setTimeout(r,80))}}
 try{
  // 本地 mock HTTP 独立子进程（bridge 同步调用 host，同进程 server 会死锁）。
  const mockKey='sk-mock-test-key-0001'
  const mockKey2='sk-mock-second-account-key'
  const mockCode=`const http=require('node:http')
const keys=[process.argv[2],process.argv[3]].filter(Boolean)
const s=http.createServer((req,res)=>{
 const chunks=[]
 req.on('data',c=>chunks.push(c))
 req.on('end',()=>{
  const u=new URL(req.url||'/','http://127.0.0.1')
  console.log('REC '+JSON.stringify({method:req.method,path:u.pathname,auth:req.headers['authorization']||'',bytes:Buffer.concat(chunks).length}))
  const send=(code,body)=>{res.writeHead(code,{'content-type':'application/json; charset=utf-8'});res.end(JSON.stringify(body))}
  if(req.method!=='GET')return send(405,{error:{message:'method not allowed'}})
  if(req.method==='POST'&&u.pathname.endsWith('/chat/completions'))return send(200,{choices:[{index:0,message:{role:'assistant',content:'OK'},finish_reason:'stop'}]})
  if(u.pathname.endsWith('/models')){
   if(keys.includes((req.headers['authorization']||'').replace(/^Bearer /,''))){
    return send(200,{object:'list',data:[{id:'mock-mini',owned_by:'mock'},{id:'mock-pro',owned_by:'mock'},{id:'mock-vision',owned_by:'mock'}]})
   }
   return send(401,{error:{message:'invalid api key'}})
  }
  return send(404,{error:{message:'not found'}})
 })
})
s.listen(0,'127.0.0.1',()=>console.log('PORT '+s.address().port))
`
  const mockFile=path.join(tmp,'mock-models-server.cjs')
  fs.writeFileSync(mockFile,mockCode)
  mock=cp.spawn(process.execPath,[mockFile,mockKey,mockKey2],{stdio:['ignore','pipe','inherit'],windowsHide:true})
  let mockBuf=''
  const mockLog=[]
  const mockPort=await new Promise((resolve,reject)=>{
    const onData=d=>{
      mockBuf+=d
      let i
      while((i=mockBuf.indexOf(NL))>=0){
        const line=mockBuf.slice(0,i).trim()
        mockBuf=mockBuf.slice(i+1)
        if(line.startsWith('PORT '))resolve(Number(line.slice(5)))
        else if(line.startsWith('REC '))mockLog.push(JSON.parse(line.slice(4)))
      }
    }
    mock.stdout.on('data',onData)
    mock.on('exit',c=>reject(new Error('mock server exited '+c)))
    setTimeout(()=>reject(new Error('mock server start timeout')),5000)
  })
  const waitRec=async(pred,ms=5000)=>{const t0=Date.now();while(!mockLog.some(pred)&&Date.now()-t0<ms)await new Promise(r=>setTimeout(r,40))}
  const mockBase='http://127.0.0.1:'+mockPort+'/v1'

  const page=await browser.newPage({viewport:{width:1586,height:992}})
  page.setDefaultTimeout(10000)
  const errors=[];page.on('pageerror',e=>errors.push(e.message))
  await page.route('**/*',route=>{
    const u=new URL(route.request().url())
    if(u.hostname!=='ccb.local')return route.abort()
    if(u.pathname==='/favicon.ico')return route.fulfill({status:204})
    return route.fulfill({path:path.join(dist,u.pathname==='/'?'index.html':u.pathname)})
  })
  page.on('console',m=>{if(process.env.DBG&&m.type()==='error')console.log('CONSOLE',m.text().slice(0,300))})
  await page.exposeFunction('archiveBridge',async(cmd,{op,args})=>{
    try{
      if(cmd!=='archive')return {state:'idle'}
      if(process.env.DBG)console.log('BRIDGE',op,JSON.stringify(args)?.slice(0,160))
      if(op==='boot')return {state:'error',reason:'test',message:'测试环境未启用自动打开'}
      if(op==='prefs-last-contest')return {ok:true}
      if(op==='storage-info')return {data_root:dataRoot,install_root:install,base_root:dataRoot,redirected:false,default_workspace:ws,workspace:ws,workspace_id:id,free_bytes:null,recordings_dir:path.join(dataRoot,'recordings'),exports_dir:path.join(dataRoot,'exports'),backups_dir:path.join(dataRoot,'backups'),custom:{recordings:false,exports:false,backups:false},backups:[],cache_bytes:0,cache_files:0,migration:null}
      if(op==='open'||op==='reconnect')return request('ping')
      if(op.startsWith('models-')||op.startsWith('adapters-'))return local(op,...args)
      return request(op,...args)
    }catch(e){if(process.env.DBG)console.log('BRIDGE-ERR',op,e.message.slice(0,300));throw e}
  })
  await page.addInitScript(()=>{window.isTauri=true;window.__TAURI_INTERNALS__={invoke:(cmd,args)=>window.archiveBridge(cmd,args)}})
  const click=name=>page.getByRole('button',{name,exact:true}).click()
  const waitFor=async(fn,msg,ms=6000)=>{
    const t0=Date.now()
    while(Date.now()-t0<ms){
      try{if(await fn())return}catch{}
      await page.waitForTimeout(80)
    }
    throw new Error('等待超时：'+msg)
  }
  const size=async()=>{
    const bad=await page.evaluate(()=>Array.from(document.querySelectorAll('main,.top,aside,body')).filter(el=>el.scrollWidth>el.clientWidth+1).map(e=>e.tagName))
    assert.deepEqual(bad,[],'页面出现横向溢出：'+JSON.stringify(bad))
  }
  const gotoModels=async()=>{
    await page.goto('https://ccb.local/')
    await page.getByText('打开比赛档案').waitFor()
    await click('打开工作区')
    await page.locator('main h1').waitFor()
    await page.waitForFunction(()=>document.querySelectorAll('aside nav button').length===9)
    await click('设置')
    await page.getByRole('heading',{name:'设置'}).waitFor()
    await page.locator('[data-testid=page-tabs] [role=tab]',{hasText:'模型中心'}).first().click()
    await page.locator('section.models-v2 h2',{hasText:'模型与接口'}).waitFor()
    await page.locator('.mc-overview').waitFor()
    const section=page.locator('section.models-v2')
    await section.scrollIntoViewIfNeeded()
    return section
  }
  const card=app=>page.locator('.mc-ov-card[data-app="'+app+'"]')
  const wizard=()=>page.locator('dialog[open] .mc-wizard')
  const readModels=()=>JSON.parse(fs.readFileSync(modelsFile,'utf8'))
  const openAddApi=async section=>{
    await section.locator('section[aria-labelledby="mc-api-title"] button',{hasText:'添加 API'}).click()
    const wiz=wizard()
    await wiz.locator('[data-step="1"]').waitFor()
    return wiz
  }
  const cardPill=async c=>squash(await c.locator('.mc-ov-head .mc-pill').innerText())

  let section=await gotoModels()
  const btflyCard=card('btfly')
  const swarmCard=card('swarm')
  const consoleCard=card('console')

  // A. v2 接入总览（旧三端卡片断言映射到 v2 三张总览卡）+ 高级折叠区默认收起
  assert.equal(await page.locator('.mc-ov-card').count(),3,'应显示三张接入总览卡')
  const endpointOrder=await page.locator('.mc-ov-card').evaluateAll(els=>els.map(e=>e.getAttribute('data-app')))
  assert.deepEqual(endpointOrder,['console','swarm','btfly'],'总览卡顺序应为中控台、蜂群、BTFLy')
  for(const [c,name] of [[consoleCard,'中控台'],[swarmCard,'蜂群'],[btflyCard,'BTFLy']]){
    const text=squash(await c.innerText())
    assert.ok(text.includes(name),'端卡应显示名称 '+name+'：'+text)
    assert.equal(await cardPill(c),'未配置','初始应为未配置')
    assert.ok(text.includes('未配置'),'端卡应显示未配置说明：'+text)
    await c.getByRole('button',{name:'修改',exact:true}).waitFor()
    assert.equal(await c.getByRole('button',{name:'新增模型',exact:true}).count(),0,'v2 不再提供旧「新增模型」按钮')
  }
  const consoleInitText=squash(await consoleCard.innerText())
  assert.ok(consoleInitText.includes('Agent · AI 调度建议 · AI 自动值守'),'中控台卡片应显示用途说明：'+consoleInitText)
  const legacyApiCard=page.locator('.mc-api-card').filter({hasText:'legacy-deepseek'})
  await legacyApiCard.waitFor()
  assert.ok(squash(await legacyApiCard.innerText()).includes('deepseek-chat'),'旧接口档案应在 API 列表中保留：'+squash(await legacyApiCard.innerText()))
  assert.equal(await section.locator('details.models-advanced').count(),0,'旧版「高级：接口档案与适配矩阵」应已移除')
  assert.equal(await section.locator('.mc-dups').count(),0,'同地址重复接口提示应已移除')
  const initSectionText=squash(await section.innerText())
  assert.ok(!initSectionText.includes('适配矩阵')&&!initSectionText.includes('按端精细设置')&&!initSectionText.includes('同地址接口'),'初始页面不应出现旧界面/重复合并文案：'+initSectionText.slice(0,120))
  await size()
  await page.screenshot({path:path.join(out,'01-initial-unconnected.png')})
  console.log('PASS A v2 三张接入总览卡（中控台/蜂群/BTFLy 未配置），旧接口档案 legacy-deepseek 保留，旧版高级区/重复提示已移除')

  // B. 添加 API 向导：预设厂商下拉覆盖旧 9 卡断言意图（8 预设+自定义），Base URL 自动带出，无外部请求
  const presetExpect={
    deepseek:['DeepSeek','https://api.deepseek.com/v1','deepseek'],
    glm:['智谱 GLM','https://open.bigmodel.cn/api/paas/v4','glm'],
    kimi:['Kimi（月之暗面）','https://api.moonshot.cn/v1','kimi'],
    qwen:['通义千问（阿里云百炼）','https://dashscope.aliyuncs.com/compatible-mode/v1','qwen'],
    openai:['OpenAI','https://api.openai.com/v1','openai'],
    anthropic:['Anthropic','https://api.anthropic.com/v1','anthropic'],
    google:['Google Gemini','https://generativelanguage.googleapis.com/v1beta','gemini'],
    generic:['自定义 OpenAI 兼容','','custom-api']
  }
  let wiz=await openAddApi(section)
  const presetOpts=await wiz.locator('select[name="preset"] option').evaluateAll(els=>els.map(e=>({v:e.value,t:(e.textContent||'').trim()})))
  assert.deepEqual(presetOpts.filter(o=>o.v).map(o=>o.v),Object.keys(presetExpect),'预设列表应覆盖全部服务商')
  for(const [key,[name,url,alias]] of Object.entries(presetExpect)){
    const opt=presetOpts.find(o=>o.v===key)
    assert.ok(opt&&opt.t.includes(name),'预设应显示名称 '+name+'：'+JSON.stringify(opt))
    await wiz.locator('select[name="preset"]').selectOption(key)
    assert.equal(await wiz.locator('input[name="base_url"]').inputValue(),url,'预设应自动填入 Base URL：'+key)
    assert.equal(await wiz.locator('input[name="alias"]').inputValue(),alias,'预设应自动填入别名：'+key)
  }
  assert.equal(mockLog.length,0,'展示/选择预设不应发起外部请求')
  const advFields=wiz.locator('details.mc-adv-fields')
  assert.equal(await advFields.evaluate(el=>el.open),false,'向导高级选项默认收起')
  await advFields.locator(':scope > summary').click()
  assert.equal(await wiz.locator('select[name="protocol"]').inputValue(),'openai-chat','通用 API 协议默认 OpenAI 兼容')
  const protoOpts=await wiz.locator('select[name="protocol"] option').evaluateAll(els=>els.map(e=>e.value))
  for(const p of ['openai-chat','anthropic-messages','google'])assert.ok(protoOpts.includes(p),'协议应可选 '+p+'：'+JSON.stringify(protoOpts))
  await wiz.locator('select[name="preset"]').selectOption('generic')
  assert.equal(await wiz.locator('input[name="base_url"]').inputValue(),'','通用预设 Base URL 可自填')
  assert.equal(await wiz.locator('input[name="base_url"]').evaluate(el=>el.readOnly),false,'通用 API Base URL 应可编辑')
  await page.screenshot({path:path.join(out,'02-wizard-presets.png')})
  await wiz.getByRole('button',{name:'取消',exact:true}).click()
  await page.locator('dialog[open]').waitFor({state:'detached'})
  assert.deepEqual(local('models-info').interfaces.map(i=>i.alias),['legacy-deepseek'],'未测试即取消不应留下新接口')
  console.log('PASS B 添加 API 向导：8 个预设+自定义均带出正确别名与 Base URL（无外部请求）；协议可选，通用 Base URL 可编辑；取消不留接口')

  // C1. 通用 API + 错误密钥 → 中文原因；取消清理临时接口
  wiz=await openAddApi(section)
  await wiz.locator('select[name="preset"]').selectOption('generic')
  await wiz.locator('input[name="alias"]').fill('btfly-generic')
  await wiz.locator('input[name="base_url"]').fill(mockBase)
  await wiz.locator('[data-step="1"] footer button.primary').click()
  await wiz.locator('[data-step="2"]').waitFor()
  await wiz.locator('input[name="api_key"]').fill('wrong-key-123')
  await wiz.locator('[data-step="2"] footer button.primary').click()
  const wrongErr=wiz.locator('.wizard-error[role="alert"]')
  await wrongErr.waitFor()
  const wrongText=squash(await wrongErr.innerText())
  assert.ok(wrongText.includes('连接失败'),'错误密钥应显示「连接失败」：'+wrongText)
  assert.ok(/认证失败|401|密钥/.test(wrongText),'错误密钥应显示中文认证原因：'+wrongText)
  await waitRec(r=>r.path==='/v1/models'&&r.auth==='Bearer wrong-key-123')
  assert.ok(await wiz.locator('[data-step="2"]').count()===1,'测试失败应停留在第 2 步可重试')
  const afterWrong=local('models-info')
  assert.ok(!afterWrong.interfaces.some(i=>i.alias==='btfly-generic'),'草稿测试失败不得落盘创建接口（models-check-draft）')
  const wrongIface=afterWrong.interfaces.find(i=>i.alias==='btfly-generic')
  assert.equal(wrongIface,undefined,'测试不落盘：models.json 不出现 btfly-generic')
  await page.screenshot({path:path.join(out,'03-wrong-key.png')})
  await wiz.getByRole('button',{name:'取消',exact:true}).click()
  await page.locator('dialog[open]').waitFor({state:'detached'})
  const afterCancelC=local('models-info')
  assert.deepEqual(afterCancelC.interfaces.map(i=>i.alias),['legacy-deepseek'],'取消后仅保留旧接口档案（无临时接口可清理）')
  console.log('PASS C1 错误密钥显示中文原因（'+wrongText.slice(0,80)+'）并停留第 2 步；测试不落盘、取消后无临时接口')

  // C2. 通用 API 完整流：测试 → 模型列表 → 搜索/手填 → 多选保存 → 旧 BTFLy 弹窗预览并写入 .env
  wiz=await openAddApi(section)
  await wiz.locator('select[name="preset"]').selectOption('generic')
  await wiz.locator('input[name="alias"]').fill('btfly-generic')
  await wiz.locator('input[name="base_url"]').fill(mockBase)
  await wiz.locator('[data-step="1"] footer button.primary').click()
  await wiz.locator('[data-step="2"]').waitFor()
  await wiz.locator('input[name="api_key"]').fill(mockKey)
  const logBeforeOk=mockLog.length
  await wiz.locator('[data-step="2"] footer button.primary').click()
  await wiz.locator('[data-step="3"]').waitFor()
  const okReq=mockLog.slice(logBeforeOk).find(r=>r.path==='/v1/models'&&r.auth==='Bearer '+mockKey)
  assert.ok(okReq,'mock 应收到带正确 Bearer 的 GET /v1/models')
  assert.equal(okReq.method,'GET','测试连接必须是 GET')
  assert.equal(okReq.bytes,0,'测试连接不应发送请求体')
  assert.ok(mockLog.every(r=>r.path.endsWith('/models')||r.path.endsWith('/chat/completions')),'测试连接只应请求该 API 的 /models 与能力探测 /chat/completions')
  const listed=await wiz.locator('.mc-model-opt').evaluateAll(els=>els.map(e=>e.getAttribute('data-model')))
  assert.deepEqual(listed,['mock-mini','mock-pro','mock-vision'],'第 3 步应列出测试返回的模型列表')
  await wiz.locator('input[name="model_search"]').fill('pro')
  assert.equal(await wiz.locator('.mc-model-opt').count(),1,'模型搜索应过滤列表')
  await wiz.locator('input[name="model_search"]').fill('')
  await wiz.locator('input[name="model_manual"]').fill('mock-manual')
  await wiz.getByRole('button',{name:'添加并勾选',exact:true}).click()
  await wiz.locator('.mc-selected .mc-chip').filter({hasText:'mock-manual'}).waitFor()
  assert.ok(await wiz.locator('input[type=checkbox]').count()>=4,'手填模型应加入候选并可勾选')
  await wiz.getByRole('button',{name:'移除已选模型 mock-manual',exact:true}).click()
  assert.equal(await wiz.locator('.mc-selected .mc-chip').filter({hasText:'mock-manual'}).count(),0,'移除后手填模型不应在已选列表')
  await wiz.locator('.mc-model-opt[data-model="mock-pro"] input[type=checkbox]').check()
  await wiz.locator('.mc-model-opt[data-model="mock-vision"] input[type=checkbox]').check()
  assert.equal(await wiz.locator('.mc-model-opt.selected').count(),2,'多选两个模型高亮计 2')
  assert.ok(await page.evaluate(k=>!document.documentElement.innerHTML.includes(k),mockKey),'页面 DOM 不含明文 Key')
  await page.screenshot({path:path.join(out,'04-model-picker.png')})
  // 初始未配置三端：保存并应用默认勾选全部三端
  assert.equal(await wiz.locator('input[data-apply-app]:checked').count(),3,'初始未配置时保存并应用默认勾选三端')
  await wiz.locator('[data-step="3"] footer button.primary').click()
  await page.locator('dialog[open]').waitFor({state:'detached'})
  const models1=readModels()
  const btflyIface=models1.interfaces.find(i=>i.alias==='btfly-generic')
  assert.ok(btflyIface&&btflyIface.id.startsWith('int-'),'models.json 应记录接口 btfly-generic')
  assert.equal(btflyIface.vendor,'custom')
  assert.equal(btflyIface.protocol,'openai-chat')
  assert.equal(btflyIface.base_url,mockBase)
  assert.deepEqual([...btflyIface.enabled_models].sort(),['mock-pro','mock-vision'],'enabled_models 应为 mock-pro / mock-vision')
  assert.deepEqual((btflyIface.models||[]).map(m=>m.id).sort(),['mock-pro','mock-vision'],'models 数组应含所选模型')
  assert.equal(models1.checks[btflyIface.id].ok,true,'checks 应记录连接检查 ok=true')
  assert.ok(!JSON.stringify(models1).includes(mockKey),'models.json 不得包含明文密钥')
  assert.ok(models1.interfaces.some(i=>i.alias==='legacy-deepseek'),'旧数据接口档案应保留')
  assert.equal(models1.assignments.console.agent.interface,btflyIface.id,'保存并应用写入中控台 Agent 接口')
  assert.equal(models1.assignments.console.agent.model,'mock-pro','保存并应用写入中控台 Agent 模型')
  assert.equal(models1.assignments.swarm.models[0].interface,btflyIface.id,'保存并应用写入蜂群模型行接口')
  assert.equal(models1.assignments.swarm.models[0].model,'mock-pro','保存并应用写入蜂群模型行模型')
  assert.equal(models1.assignments.swarm.coordinator.backend,'api','默认协调器为 API 模型')
  assert.equal(models1.assignments.swarm.coordinator.interface,btflyIface.id)
  assert.equal(models1.assignments.btfly.profiles[0].interface,btflyIface.id)
  assert.equal(models1.assignments.btfly.profiles[0].model,'mock-pro')
  // 蜂群 .env / ccb_models.json
  assert.ok(fs.existsSync(swarmEnv),'保存并应用应从 .env.example 生成蜂群 .env')
  const swarmEnvText=fs.readFileSync(swarmEnv,'utf8')
  assert.ok(swarmEnvText.includes('# 蜂群 (VeriaLabs ctf-agent) 环境变量示例'),'蜂群 .env 应保留示例注释')
  assert.ok(swarmEnvText.includes('OPENAI_API_KEY='+mockKey),'custom 应写入蜂群 OPENAI_API_KEY：'+swarmEnvText.slice(0,220))
  assert.ok(swarmEnvText.includes('SWARM_MODELS='),'蜂群 .env 应写入 SWARM_MODELS')
  assert.ok(swarmEnvText.includes('CTFD_TOKEN=ctfd_your_token_here'),'未管理键应保留')
  assert.ok(!swarmEnvText.includes('CTF_UPSTREAM_MODEL_BASE_URL'),'蜂群 .env 不应写入 BTFLy 键')
  assert.ok(fs.existsSync(path.join(swarmDir,'ccb_models.json')),'应生成蜂群 ccb_models.json')
  const ccb1=JSON.parse(fs.readFileSync(path.join(swarmDir,'ccb_models.json'),'utf8'))
  assert.equal(ccb1.coordinator.backend,'api','ccb_models.json 协调器为 API 模型')
  assert.equal(ccb1.coordinator.model,'mock-pro')
  // BTFLy .env
  const btflyAfter=fs.readFileSync(btflyEnv,'utf8')
  assert.ok(btflyAfter.includes('CTF_UPSTREAM_MODEL_BASE_URL='+mockBase),'BTFLy .env 应写入 base_url')
  assert.ok(btflyAfter.includes('CTF_UPSTREAM_MODEL_API_KEY='+mockKey),'BTFLy .env 应写入密钥')
  assert.ok(btflyAfter.includes('CTF_MODEL_ID=mock-pro'),'BTFLy .env 应写入模型')
  assert.ok(btflyAfter.includes('# BTFLy 本地配置（既有注释必须保留）'),'BTFLy 既有注释应保留')
  assert.ok(btflyAfter.includes('CUSTOM_FLAG=keep-me'),'BTFLy 未知键应保留')
  await page.locator('.mc-report').waitFor()
  const repC2=squash(await page.locator('.mc-report').innerText())
  assert.ok(repC2.includes('已保存并应用')&&repC2.includes('中控台：已应用（立即生效）'),'保存后报告显示中控台已应用：'+repC2.slice(0,160))
  assert.ok(repC2.includes('蜂群：已更新（运行中需重启生效）'),'保存后报告显示蜂群已更新：'+repC2.slice(0,160))
  assert.ok(repC2.includes('BTFLy 1.3.1：已更新（运行中需重启生效）'),'保存后报告显示 BTFLy 已更新：'+repC2.slice(0,160))
  await waitFor(async()=>squash(await card('btfly').innerText()).includes('mock-pro'),'BTFLy 卡应刷新显示 mock-pro')
  assert.ok(squash(await card('swarm').innerText()).includes('mock-pro'),'蜂群卡应显示 mock-pro')
  await page.screenshot({path:path.join(out,'05-saved-applied.png')})
  console.log('PASS C2 通用 API 完整流（v2 向导测试/搜索/手填/多选保存并应用三端）：models.json/.env/ccb_models.json 正确，同步结果真实展示')

  // D. API 卡片「测试连接」走草稿检查，不落盘（复用已保存密钥）
  const savedCard=page.locator('.mc-api-card[data-interface="'+btflyIface.id+'"]')
  await savedCard.locator('button[data-test-api="'+btflyIface.id+'"]').click()
  await savedCard.locator('.mc-api-test-result').waitFor()
  const apiTestText=squash(await savedCard.locator('.mc-api-test-result').innerText())
  assert.ok(apiTestText.includes('模型列表：可用')&&apiTestText.includes('3 个模型'),'API 卡片测试连接应显示模型列表可用（3 个模型）：'+apiTestText)
  assert.deepEqual(readModels().interfaces.map(i=>i.alias).sort(),['btfly-generic','legacy-deepseek'],'测试连接不应新增/改动接口档案')
  await page.screenshot({path:path.join(out,'06-api-test-draft.png')})
  console.log('PASS D API 卡片测试连接（draft 不落盘、复用已保存密钥）：'+apiTestText.slice(0,80))

  // F. 同地址多 Key：保存第二个接口 swarm-generic（不同 Key）并仅应用到蜂群
  section=await gotoModels()
  wiz=await openAddApi(section)
  await wiz.locator('select[name="preset"]').selectOption('generic')
  await wiz.locator('input[name="alias"]').fill('swarm-generic')
  await wiz.locator('input[name="base_url"]').fill(mockBase)
  await wiz.locator('[data-step="1"] footer button.primary').click()
  await wiz.locator('[data-step="2"]').waitFor()
  await wiz.locator('input[name="api_key"]').fill(mockKey2)
  await wiz.locator('[data-step="2"] footer button.primary').click()
  await wiz.locator('[data-step="3"]').waitFor()
  await wiz.locator('.mc-model-opt[data-model="mock-mini"] input[type=checkbox]').check()
  for(const app of ['console','swarm','btfly']){
    const cb=wiz.locator('input[data-apply-app="'+app+'"]')
    assert.equal(await cb.isChecked(),false,'已有分配时 '+app+' 默认不勾选')
  }
  await wiz.locator('input[data-apply-app="swarm"]').check()
  await wiz.locator('[data-step="3"] footer button.primary').click()
  await page.locator('dialog[open]').waitFor({state:'detached'})
  const models2=readModels()
  const swarmIface=models2.interfaces.find(i=>i.alias==='swarm-generic')
  assert.ok(swarmIface&&swarmIface.id,'models.json 应记录接口 swarm-generic')
  assert.deepEqual(swarmIface.enabled_models,['mock-mini'],'swarm-generic 应启用 mock-mini')
  assert.equal(models2.checks[swarmIface.id].ok,true,'swarm-generic 检查应 ok')
  const sameAddr=models2.interfaces.filter(i=>i.base_url===mockBase)
  assert.equal(sameAddr.length,2,'同一地址保留两把 Key 的独立接口档案')
  assert.notEqual(swarmIface.id,btflyIface.id,'同地址接口 id 不同')
  assert.equal(models2.assignments.swarm.models[0].interface,swarmIface.id,'蜂群模型行切换到新接口')
  assert.equal(models2.assignments.swarm.models[0].model,'mock-mini')
  assert.equal(models2.assignments.swarm.coordinator.interface,swarmIface.id,'蜂群协调器 API 切换到新接口')
  assert.equal(models2.assignments.console.agent.interface,btflyIface.id,'未勾选中控台时保持原接口')
  assert.equal(models2.assignments.btfly.profiles[0].interface,btflyIface.id,'未勾选 BTFLy 时保持原接口')
  const swarmEnvText2=fs.readFileSync(swarmEnv,'utf8')
  assert.ok(swarmEnvText2.includes('CCB_MODEL_KEY_M1='+mockKey2),'蜂群 .env 应写入第二把 Key：'+swarmEnvText2.slice(0,260))
  assert.ok(!JSON.stringify(models2).includes(mockKey2),'models.json 不得包含第二把明文密钥')
  await page.locator('.mc-report').waitFor()
  const repF=squash(await page.locator('.mc-report').innerText())
  assert.ok(repF.includes('蜂群：已更新（运行中需重启生效）'),'仅应用蜂群后报告显示蜂群已更新：'+repF)
  assert.equal(await page.locator('.mc-dups').count(),0,'同地址不同 Key 不出现合并警告')
  await page.locator('.mc-tabs [role=tab]',{hasText:'蜂群'}).click()
  await page.locator('#mc-panel-swarm').waitFor()
  const coordIfaceOpts=await page.locator('select[aria-label="蜂群协调器接口"] option').evaluateAll(els=>els.map(e=>e.value))
  assert.ok(coordIfaceOpts.includes(btflyIface.id)&&coordIfaceOpts.includes(swarmIface.id),'分配下拉同时可选同地址两个接口：'+coordIfaceOpts.join(','))
  await page.screenshot({path:path.join(out,'07-same-address-two-keys.png')})
  console.log('PASS F 同地址多 Key：两接口并存、独立密钥、可分配、蜂群 .env 写入第二把 Key、无合并警告')

  // G. 协调器 claude_code（Claude Code + 国产模型）：可选、默认 deepseek-flash、思考深度保留、真实后端保存
  await page.locator('select[aria-label="蜂群协调器后端"]').selectOption('claude_code')
  const ccModel=page.locator('input[aria-label="蜂群协调器模型"]')
  assert.equal(await page.locator('select[aria-label="蜂群协调器后端"]').inputValue(),'claude_code','真实界面可选择 claude_code 协调器')
  assert.equal(await ccModel.inputValue(),'deepseek-flash','claude_code 默认模型 deepseek-flash')
  assert.equal(await page.locator('select[aria-label="蜂群协调器思考深度"]').inputValue(),'high','切换 claude_code 保留思考深度 高')
  await page.locator('select[aria-label="蜂群协调器思考深度"]').selectOption('max')
  assert.equal(await page.locator('.mc-problems').count(),0,'claude_code 协调器无校验问题')
  await page.locator('.mc-savebar button.primary',{hasText:'保存分配'}).click()
  const cdlg=page.locator('dialog[open]'); await cdlg.waitFor()
  const cdlgText=squash(await cdlg.innerText())
  assert.ok(cdlgText.includes('Claude Code + 国产模型')&&cdlgText.includes('deepseek-flash')&&cdlgText.includes('思考深度 最高'),'保存确认摘要显示 claude_code 协调器：'+cdlgText.slice(0,200))
  await page.screenshot({path:path.join(out,'08-claude-code-confirm.png')})
  await cdlg.locator('footer button.primary',{hasText:'确认保存并应用'}).click()
  await page.locator('dialog[open]').waitFor({state:'detached'})
  await page.locator('.mc-report').waitFor()
  const models3=readModels()
  assert.deepEqual(models3.assignments.swarm.coordinator,{backend:'claude_code',model:'deepseek-flash',reasoning:'max'},'真实后端 models.json 保存 claude_code 协调器')
  const ccb3=JSON.parse(fs.readFileSync(path.join(swarmDir,'ccb_models.json'),'utf8'))
  assert.deepEqual(ccb3.coordinator,{backend:'claude_code',model:'deepseek-flash',reasoning:'max'},'ccb_models.json 写入 claude_code 协调器')
  const repG=squash(await page.locator('.mc-report').innerText())
  assert.ok(repG.includes('蜂群：已更新（运行中需重启生效）'),'真实后端保存后报告显示蜂群已更新：'+repG)
  assert.equal(await page.locator('select[aria-label="蜂群协调器后端"]').inputValue(),'claude_code','保存后界面仍为 claude_code（coordinatorOf 往返）')
  await page.screenshot({path:path.join(out,'09-claude-code-saved.png')})
  console.log('PASS G 协调器 claude_code：默认 deepseek-flash、思考深度保留、真实后端保存 models.json/ccb_models.json 正确')

  // H. 刷新后往返保持；旧界面与重复合并提示不存在
  section=await gotoModels()
  const swarmCardReload=card('swarm')
  await waitFor(async()=>squash(await swarmCardReload.innerText()).includes('Claude Code + 国产模型'),'刷新后蜂群总览显示 Claude Code + 国产模型')
  const swarmCardText=squash(await swarmCardReload.innerText())
  assert.ok(swarmCardText.includes('deepseek-flash')&&swarmCardText.includes('思考深度 最高'),'总览显示 claude_code 模型与思考深度：'+swarmCardText.slice(0,160))
  assert.ok(!swarmCardText.includes('需本机登录'),'claude_code 不误标需本机登录')
  await page.locator('.mc-tabs [role=tab]',{hasText:'蜂群'}).click()
  await page.locator('#mc-panel-swarm').waitFor()
  assert.equal(await page.locator('select[aria-label="蜂群协调器后端"]').inputValue(),'claude_code','刷新后协调器后端仍为 claude_code')
  assert.equal(await page.locator('input[aria-label="蜂群协调器模型"]').inputValue(),'deepseek-flash','刷新后模型仍为 deepseek-flash')
  assert.equal(await page.locator('select[aria-label="蜂群协调器思考深度"]').inputValue(),'max','刷新后思考深度仍为最高')
  assert.equal(await page.locator('.mc-api-card').count(),3,'刷新后 API 列表保留 3 个接口（旧档案 + 同地址两把 Key）')
  assert.equal(await page.locator('.mc-dups').count(),0,'刷新后无重复接口提示')
  assert.equal(await page.locator('details.models-advanced, details.adapter-block, .adapter-table, .models-intf, .models-app, .models-form').count(),0,'旧版精细设置/适配矩阵/旧弹窗 DOM 不存在')
  for(const name of ['按端精细设置（旧界面）','蜂群：预览与保存','BTFLy 1.3.1：预览与保存','清除蜂群旧连接','清除 BTFLy 旧连接','清除中控台旧连接','新增接口']){
    assert.equal(await page.getByRole('button',{name,exact:true}).count(),0,'旧版按钮不应存在：'+name)
  }
  const noOldText=squash(await section.innerText())
  assert.ok(!noOldText.includes('适配矩阵')&&!noOldText.includes('按端精细设置')&&!noOldText.includes('同地址接口')&&!noOldText.includes('合并重复接口'),'页面无旧界面/重复合并过时提示')
  const swarmEnvAfter=fs.readFileSync(swarmEnv,'utf8')
  assert.ok(swarmEnvAfter.includes('CCB_MODEL_KEY_M1='+mockKey2),'刷新后蜂群 .env 仍保留第二把 Key')
  await page.screenshot({path:path.join(out,'10-final.png')})
  console.log('PASS H 刷新后 claude_code 协调器往返保持、同地址两接口保留、旧版界面/重复提示不存在、.env 保持')

  await section.scrollIntoViewIfNeeded()
  await size()
  assert.deepEqual(errors,[],'页面出现 JS 错误：'+JSON.stringify(errors))
  console.log('PASS I 无页面 JS 错误、无横向溢出')
  console.log('MODEL CENTER SIMPLIFIED UI CHECK PASSED')
  console.log('截图目录：'+out)
 }finally{
  try{mock&&mock.kill()}catch{}
  try{host&&host.kill()}catch{}
  await browser.close()
  try{fs.rmSync(tmp,{recursive:true,force:true})}catch{}
 }
}
test().catch(e=>{console.error('FAILED:',e&&e.stack||e&&e.message||e);process.exit(1)})
