// 第 01 批 UI 验收：自动打开（零选目录弹窗）、新建后重启复读、候选选择、错误分支、数据与存储设置。
// 运行: NODE_PATH=<playwright node_modules> CCB_QA_BIN=target/release node tools/check_default_storage.cjs
const {chromium}=require(process.env.PW_CORE||'playwright'),fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),cp=require('node:child_process'),os=require('node:os')
const dist=path.resolve('ui/dist'),out=path.resolve('target/ui-qa/default-storage-ui')
fs.mkdirSync(out,{recursive:true})
const ccb=app=>path.resolve(process.env.CCB_QA_BIN||'target/release','ccb-'+app+'.exe')
const hostExe=ccb('archive-host')
const env={...process.env}
async function test(){
 const browser=await chromium.launch({channel:'chrome',headless:true})
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-bootui-'))
 const data=path.join(tmp,'数据 根')
 env.CCB_DATA_ROOT=data
 let host=null,id='',wsRoot=''
 const run=(file,args,opt={})=>cp.execFileSync(file,args,{encoding:'utf8',windowsHide:true,stdio:['pipe','pipe','pipe'],env,...opt})
 const local=(op,...args)=>JSON.parse(run(hostExe,['local-request',op],{input:JSON.stringify(args.map(String))}))
 const request=(op,...args)=>JSON.parse(run(hostExe,['request-stdin',id,op],{input:JSON.stringify(args.map(String)),env:{...env,CCB_EXPECT_ROOT:wsRoot}}))
 const pingOk=()=>{try{request('ping');return true}catch{return false}}
 const stop=async()=>{if(host){try{host.kill()}catch{}host=null;for(let i=0;i<50&&pingOk();i++)await new Promise(r=>setTimeout(r,60))}}
 const serve=async(ws,wid)=>{id=wid;wsRoot=fs.realpathSync(ws);host=cp.spawn(hostExe,['serve',ws,wid],{windowsHide:true,stdio:'ignore',env});for(let n=0;n<120;n++){if(pingOk())return;await new Promise(r=>setTimeout(r,80))}throw new Error('host did not start')}
 const boot=async()=>{
   const r=local('boot-resolve','0');if(process.env.DBG)console.log('BOOT-RESOLVE',JSON.stringify(r).slice(0,220))
   if(r.action!=='open')return r
   if(!pingOk())await serve(r.workspace,r.workspace_id)
   return {state:'opened',session:request('ping'),workspace:r.workspace,workspace_id:r.workspace_id,created:r.created,external:r.external,last_contest:r.last_contest,notices:r.notices}
 }
 const ws=data?path.join(data,'workspace','default'):''
 const prefsPath=path.join(data,'settings','preferences.json')
 try{
  const page=await browser.newPage({viewport:{width:1586,height:992}})
  page.setDefaultTimeout(8000)
  const errors=[];page.on('pageerror',e=>errors.push(e.message))
  await page.route('**/*',route=>{
    const u=new URL(route.request().url())
    if(u.hostname!=='ccb.local')return route.abort()
    if(u.pathname==='/favicon.ico')return route.fulfill({status:204})
    return route.fulfill({path:path.join(dist,u.pathname==='/'?'index.html':u.pathname)})
  })
  page.on('console',m=>{if(process.env.DBG&&m.type()==='error')console.log('CONSOLE',m.text().slice(0,300))})
  page.on('pageerror',e=>{if(process.env.DBG)console.log('PAGEERR',e.message)})
  await page.exposeFunction('archiveBridge',async(cmd,{op,args})=>{try{if(process.env.DBG)console.log('BRIDGE',cmd,op,JSON.stringify(args)?.slice(0,120))
    if(cmd!=='archive')return {state:'idle'}
    if(op==='boot')return boot()
    if(op==='prefs-last-contest')return local(op,...args)
    if(op==='open-workspace'||op==='new-workspace'){
      const p=args[0]
      if(op==='new-workspace'){fs.mkdirSync(p,{recursive:true});run(ccb('archive-cli'),['init',p],{env})}
      const wid=fs.readFileSync(path.join(p,'.ccb'),'utf8').split('\n')[1]
      await stop();await serve(p,wid);local('prefs-set-workspace',p,wid);return request('ping')
    }
    if(op==='shutdown'){const v=request('shutdown',...args);await stop();return v}
    if(op==='storage-info'||op.startsWith('storage-')||op==='migrate-preview'||op==='cache-clean')return local(op,...args)
    return request(op,...args)
   }catch(e){if(process.env.DBG)console.log('BRIDGE-ERR',op,e.message.slice(0,300));throw e}})
  await page.addInitScript(()=>{window.isTauri=true;window.__TAURI_INTERNALS__={invoke:(cmd,args)=>window.archiveBridge(cmd,args)}})
  const click=(name)=>page.getByRole('button',{name,exact:true}).click()
  const clickTab=(label)=>page.locator('[data-testid=page-tabs] [role=tab]',{hasText:label}).first().click()
  await page.goto('https://ccb.local/')

  // A. 全新启动：自动建库并进入总览（无选目录弹窗）
  try{await page.getByRole('heading',{name:'未选择赛事'}).waitFor({timeout:5000})}catch(e){console.log('BODY:',(await page.locator('body').innerText()).replace(/\s+/g,' ').slice(0,600));throw e}
  assert.ok(fs.existsSync(path.join(ws,'.ccb')),'default workspace .ccb missing')
  assert.ok(fs.existsSync(prefsPath),'preferences.json missing')
  assert.equal(await page.locator('dialog[open]').count(),0,'不应弹出选目录/任何对话框')
  await page.screenshot({path:path.join(out,'01-empty-overview.png')})
  console.log('PASS A 全新启动自动进入总览（零选目录弹窗）')

  // B. 新建赛事 + 登记题目
  await click('新建赛事')
  await page.locator('input[name="赛事名称"]').fill('演示杯 2026')
  await page.locator('input[name="开始时间"]').fill('2026-12-25T09:00')
  await click('创建赛事')
  await page.locator('main').getByText('赛事准备台',{exact:false}).first().waitFor()
  await page.locator('aside nav button',{hasText:'总览'}).first().click()
  await page.getByRole('heading',{name:'演示杯 2026'}).waitFor()
  const created=request('snapshot').contests.find(c=>c.name==='演示杯 2026')
  assert.ok(created,'新建赛事后快照应包含该赛事')
  const createdId=created.id
  assert.match(createdId,/^c-\d{8}-\d{6}(-\d+)?$/,'自动生成的赛事编号格式应为 c-YYYYMMDD-HHMMSS：'+createdId)
  await page.locator('aside nav button',{hasText:'题目档案'}).first().click()
 await click('登记题目')
  await page.locator('input[name="题号"]').fill('t-001')
  await page.locator('input[name="分类"]').fill('web')
  await page.locator('input[name="题名"]').fill('测试题一')
  await click('保存')
  await page.getByText('测试题一').first().waitFor()
  await page.screenshot({path:path.join(out,'02-contest-task.png')})
  console.log('PASS B 新建赛事与题目')

  // C. 重启（页面重载）：自动重开同一工作区并回到上次赛事
  await page.reload()
  await page.getByRole('heading',{name:'演示杯 2026'}).waitFor()
  const prefsAfter=JSON.parse(fs.readFileSync(prefsPath,'utf8'))
  assert.equal(prefsAfter.last_contest,createdId,'last_contest 未持久化')
  assert.equal(await page.locator('dialog[open]').count(),0)
  await page.screenshot({path:path.join(out,'03-restart-autoreopen.png')})
  // 进阶：真正停掉后台再重启
  await stop()
  await page.reload()
  await page.getByRole('heading',{name:'演示杯 2026'}).waitFor()
  console.log('PASS C 重启后自动重开上次工作区与赛事')

  // D. 多候选 → choose 界面
  await stop()
  const p=JSON.parse(fs.readFileSync(prefsPath,'utf8'));delete p.workspace;delete p.workspace_id
  fs.writeFileSync(prefsPath,JSON.stringify(p,null,1))
  const ws2=path.join(data,'workspace','副本 二号');fs.mkdirSync(ws2,{recursive:true});run(ccb('archive-cli'),['init',ws2],{env})
  await page.reload()
  await page.getByRole('heading',{name:'发现多份工作区档案'}).waitFor()
  await page.screenshot({path:path.join(out,'04-choose.png')})
  const card=page.locator('.candidate').filter({hasText:'workspace\\default'})
  await card.getByRole('button',{name:'打开此工作区',exact:true}).click()
  await page.getByRole('heading',{name:'演示杯 2026'}).waitFor()
  console.log('PASS D 多候选列出并可选打开')

  // E. 错误分支：prefs 指向不存在的目录 → error 界面（含 打开比赛档案/重试/打开/新建/找回旧档案）
  await stop()
  const good=fs.readFileSync(prefsPath,'utf8')
  const q=JSON.parse(good);q.workspace=path.join(tmp,'已经搬走的旧档');fs.writeFileSync(prefsPath,JSON.stringify(q,null,1))
  await page.reload()
  await page.getByRole('heading',{name:'打开比赛档案'}).waitFor()
  await page.locator('.bootreason').waitFor()
  assert.ok((await page.locator('.bootreason').innerText()).includes('不存在'),'错误原因应说明目录不存在')
  await page.getByRole('button',{name:'重试',exact:true}).waitFor()
  await page.getByRole('button',{name:'找回旧档案',exact:true}).waitFor()
  await page.screenshot({path:path.join(out,'05-error.png')})
  fs.writeFileSync(prefsPath,good)
  await click('重试')
  await page.getByRole('heading',{name:'演示杯 2026'}).waitFor()
  console.log('PASS E 工作区缺失不静默换空库，重试后可恢复')

  // F. 设置 → 本机工作区与存储（子栏）
  await click('设置')
  await page.getByRole('heading',{name:'设置',exact:true}).waitFor()
  await clickTab('本机工作区与存储')
  await page.getByRole('heading',{name:'数据与存储'}).waitFor()
  await page.getByRole('button',{name:'修改数据位置',exact:true}).waitFor()
  const txt=await page.locator('main').innerText()
  assert.ok(txt.includes('workspace\\default'),'设置页应显示当前工作区路径')
  await page.screenshot({path:path.join(out,'06-settings-storage.png')})
  const bad=await page.evaluate(()=>Array.from(document.querySelectorAll('main,.top,aside,body')).filter(el=>el.scrollWidth>el.clientWidth+1).map(e=>e.tagName))
  assert.deepEqual(bad,[])
  assert.deepEqual(errors,[])
  console.log('PASS F 设置页数据与存储区块')
  console.log('DEFAULT STORAGE UI CHECK PASSED')
 }finally{
  await stop();await browser.close();try{fs.rmSync(tmp,{recursive:true,force:true})}catch{}
 }
}
test().catch(e=>{console.error('FAILED:',e.message||e);process.exit(1)})
