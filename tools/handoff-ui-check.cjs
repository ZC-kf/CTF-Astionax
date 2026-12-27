// Desktop-panel check for the 困难题交接 flow: real UI → archive host → localhost mock CTFd.
// Usage: node tools/handoff-ui-check.cjs <bin dir>   (python for mock_ctfd.py via CCB_QA_PY or "python")
const {chromium}=require(process.env.PW_CORE||'playwright'),fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),cp=require('node:child_process'),os=require('node:os')
const dist=path.resolve('ui/dist'),out=path.resolve('target/ui-qa')
fs.mkdirSync(out,{recursive:true})
const ccb=app=>path.resolve(process.argv[2]||process.env.CCB_QA_BIN||'target/release','ccb-'+app+'.exe')
const py=process.env.CCB_QA_PY||'python'
const launch=(app,...args)=>JSON.parse(cp.execFileSync(ccb(app),args,{windowsHide:true,encoding:'utf8',stdio:['ignore','pipe','pipe']}))
const TOKEN='ctfd-token-local-123456',FLAG='flag{local-handoff-ui-0001}',TITLE='签到题一'
async function test(){
 const mock=cp.spawn(py,[path.join('tools','mock_ctfd.py'),'--token',TOKEN,'--challenge','1|'+TITLE+'|'+FLAG],{windowsHide:true,stdio:['ignore','pipe','pipe']})
 const port=await new Promise((ok,no)=>{let buf='';mock.stdout.on('data',d=>{buf+=d;const m=buf.match(/PORT (\d+)/);if(m)ok(m[1])});mock.stderr.on('data',d=>{buf+=d});mock.on('exit',()=>no(new Error('mock exit: '+buf)))})
 const platform='http://127.0.0.1:'+port
 const browser=await chromium.launch({channel:'chrome',headless:true})
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-handoff-ui-'))
 const root=path.join(tmp,'交接 档案'),bridge=path.join(tmp,'btfly-bridge'),cred=path.join(tmp,'creds')
 const note=path.join(tmp,'题面.txt'),report=path.join(tmp,'蜂群自报.txt')
 fs.writeFileSync(note,'题目：把口令原样写成 flag。\n');fs.writeFileSync(report,'五路解题耗尽预算，自报未解。\n')
 let host,id
 const request=(op,...args)=>JSON.parse(cp.execFileSync(ccb('archive-host'),['request-stdin',id,op],{input:JSON.stringify(args.map(String)),windowsHide:true,encoding:'utf8',stdio:['pipe','pipe','pipe']}))
 try{
  const page=await browser.newPage({viewport:{width:1440,height:900}})
  page.setDefaultTimeout(10000)
  const errors=[]
  page.on('pageerror',e=>errors.push(e.message))
  page.on('console',msg=>{if(msg.type()==='error')errors.push(msg.text())})
  await page.route('**/*',route=>{const u=new URL(route.request().url());if(u.hostname!=='ccb.local')return route.abort();if(u.pathname==='/favicon.ico')return route.fulfill({status:204});return route.fulfill({path:path.join(dist,u.pathname==='/'?'index.html':u.pathname)})})
  await page.goto('https://ccb.local/')
  const click=name=>page.getByRole('button',{name,exact:true}).click()
  id=launch('archive-cli','init',root).workspace_id
  host=cp.spawn(ccb('archive-host'),['serve',root,id],{windowsHide:true,stdio:'ignore',env:{...process.env,CCB_CREDENTIAL_DIR:cred,CCB_MODELS_SECRET_DIR:path.join(tmp,'models-secrets')}})
  for(let n=0;n<80;n++){try{request('ping');break}catch{await new Promise(r=>setTimeout(r,80))}}
  await page.exposeFunction('archiveBridge',async(cmd,{op,args})=>{
    assert.equal(cmd,'archive')
    if(op==='boot')return {state:'error',reason:'test',message:'测试环境未启用自动打开'}
    if(op==='prefs-last-contest')return {ok:true}
    if(op==='storage-info')return {data_root:root,install_root:root,base_root:root,redirected:false,default_workspace:root,workspace:root,workspace_id:id,free_bytes:null,recordings_dir:path.join(root,'recordings'),exports_dir:path.join(root,'exports'),backups_dir:path.join(root,'backups'),custom:{recordings:false,exports:false,backups:false},backups:[],cache_bytes:0,cache_files:0,migration:null}
    if(op==='open'||op==='reconnect')return request('ping')
    if(op==='import')args.splice(args.length-2,0,note)
    if(op==='tool-report')args.splice(args.length-2,0,report)
    return request(op,...args)
  })
  await page.evaluate(()=>{window.isTauri=true;window.__TAURI_INTERNALS__={invoke:window.archiveBridge}})
  await click('打开工作区')
  await page.getByRole('heading',{name:'未选择赛事'}).waitFor()
  await click('新建赛事');await page.getByLabel('赛事名称').fill('交接界面验收');await page.getByLabel('开始时间').fill('2026-12-25T09:00');await click('创建赛事')
  await page.locator('aside nav button',{hasText:'总览'}).first().click()
  await page.getByText('结束计时').waitFor()
  const cid=request('snapshot').contests.find(c=>c.name==='交接界面验收').id
  assert.match(cid,/^c-\d{8}-\d{6}(-\d+)?$/,'自动生成的赛事编号格式应为 c-YYYYMMDD-HHMMSS：'+cid)
  await page.locator('aside nav button',{hasText:'题目档案'}).first().click();await click('登记题目');await page.getByLabel('题号').fill('t1');await page.getByLabel('分类').fill('web');await page.getByLabel('题名').fill(TITLE);await click('保存')
  await page.getByText('导入材料').waitFor()
  await click('登记工具自报')
  await page.getByLabel('运行编号').fill('run1');await page.getByLabel('阶段编号').fill('p1')
  await page.getByLabel('工具自报状态').selectOption('unresolved')
  await click('选择文件并保存')
  const pane=page.locator('.drawer .handoff')
  await pane.getByText('困难题交接').waitFor()
  await pane.getByText('尚未配置交接目录与平台地址。').waitFor()
  await pane.getByRole('button',{name:'交接设置',exact:true}).click()
  await page.getByLabel('交接目录（本机绝对路径）').fill(bridge)
  await page.getByLabel('平台地址').fill(platform)
  await click('保存设置')
  await page.getByRole('dialog').waitFor({state:'hidden'})
  await pane.getByText(bridge).waitFor()
  await pane.getByText('自动值守已开启').waitFor()
  await pane.getByRole('button',{name:'设置平台令牌',exact:true}).click()
  await page.getByLabel('平台令牌').fill(TOKEN)
  await click('保存令牌')
  await page.getByRole('dialog').waitFor({state:'hidden'})
  await pane.getByRole('button',{name:'更换平台令牌',exact:true}).waitFor()
  await pane.getByRole('button',{name:'生成交接 · 蜂群未解',exact:true}).click()
  await pane.getByText(/h0001 · 待投递/).waitFor()
  await pane.locator('summary').filter({hasText:'交接提示词'}).waitFor()
  await pane.getByRole('button',{name:'投递到交接目录',exact:true}).click()
  await pane.getByText(/h0001 · 已投递，等回传/).waitFor()
  assert.ok(fs.existsSync(path.join(bridge,'inbox',cid,'t1','h0001','READY')))
  fs.mkdirSync(path.join(bridge,'outbox'),{recursive:true})
  fs.writeFileSync(path.join(bridge,'outbox',cid+'-t1-h0001.json'),JSON.stringify({handoff:'h0001',contest:cid,task:'t1',status:'solved',flag:FLAG,data:'界面回传',solver:'CTF-BTFLy'}))
  await pane.getByRole('button',{name:'收取回传',exact:true}).click()
  await pane.getByText(/h0001 · 已收回传 · 已解出/).waitFor()
  await pane.getByText(FLAG).waitFor()
  await pane.getByRole('button',{name:'提交到平台',exact:true}).click()
  await pane.getByText(/h0001 · 已提交 · 已解出 · 本次正确/).waitFor()
  const view=request('handoff-view',cid,'t1')
  assert.equal(view.handoffs.length,1)
  assert.equal(view.handoffs[0].state,'submitted')
  assert.equal(view.handoffs[0].outcome,'correct')
  assert.equal(view.handoffs[0].flag,FLAG)
  assert.equal(view.has_token,true)
  assert.equal(view.config.auto,true,'交接设置默认开启自动值守（赛事级 auto 默认 true，第 9 条）')
  assert.equal(fs.readdirSync(cred).length,1)
  for(const f of fs.readdirSync(cred))
    assert.ok(!fs.readFileSync(path.join(cred,f),'utf8').includes(TOKEN),'token must stay DPAPI-sealed')
  const walk=d=>fs.readdirSync(d,{withFileTypes:true}).flatMap(e=>e.isDirectory()?walk(path.join(d,e.name)):[path.join(d,e.name)])
  for(const f of walk(root)){
    let bytes
    try{bytes=fs.readFileSync(f)}catch(e){if(['EBUSY','EPERM','EACCES'].includes(e.code))continue;throw e}
    assert.ok(!bytes.includes(TOKEN),'token must not be stored in workspace')
  }
  await page.screenshot({path:path.join(out,'handoff.png')})
  assert.deepEqual(errors,[])
  await page.getByRole('button',{name:'关闭详情',exact:true}).click()
  console.log('Handoff UI flow passed')
 } finally {
  try{host&&host.kill()}catch{}
  try{mock.kill()}catch{}
  await browser.close()
  try{fs.rmSync(tmp,{recursive:true,force:true})}catch{}
 }
}
test().catch(e=>{console.error(e);process.exit(1)})
