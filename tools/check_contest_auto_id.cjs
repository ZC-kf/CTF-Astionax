// 新增 UI 验收：新建赛事只填「赛事名称」+「开始时间」，后端自动生成赛事编号（c-YYYYMMDD-HHMMSS[-n]）
// 并将开始时间直接写入比赛开始记录（started_ms / event_revision=1）。
// 覆盖：1) 弹窗无赛事编号输入、字段/按钮正确；2) 过去时间创建后自动编号+立即计时（无开始计时）；
// 3) 生命周期进行中、开始比赛记录禁用、结束比赛可点；4) 第二场编号不冲突并自动切换；
// 5) 未来开始时间（请求 contest-create）→ 未开始、按钮禁用、顶部计时 --:--:--；6) 刷新自动重开上次赛事且无页面错误。
// 运行: PW_CORE=<playwright-core> CCB_QA_BIN=target/release node tools/check_contest_auto_id.cjs
const {chromium}=require(process.env.PW_CORE||'playwright'),fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),cp=require('node:child_process'),os=require('node:os')
const dist=path.resolve('ui/dist'),out=path.resolve('target/ui-qa/contest-auto-id')
fs.mkdirSync(out,{recursive:true})
const ccb=app=>path.resolve(process.env.CCB_QA_BIN||'target/release','ccb-'+app+'.exe')
const hostExe=ccb('archive-host')
const env={...process.env}
const pad=n=>String(n).padStart(2,'0')
const idRe=/^c-\d{8}-\d{6}(-\d+)?$/
const localInput=ms=>{const d=new Date(ms);return `${d.getFullYear()}-${pad(d.getMonth()+1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`}
async function test(){
 const browser=await chromium.launch({channel:'chrome',headless:true})
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-autoid-ui-'))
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
   const r=local('boot-resolve','0')
   if(r.action!=='open')return r
   if(!pingOk())await serve(r.workspace,r.workspace_id)
   return {state:'opened',session:request('ping'),workspace:r.workspace,workspace_id:r.workspace_id,created:r.created,external:r.external,last_contest:r.last_contest,notices:r.notices}
 }
 const ws=path.join(data,'workspace','default')
 try{
  const page=await browser.newPage({viewport:{width:1586,height:992}})
  page.setDefaultTimeout(8000)
  const errors=[];page.on('pageerror',e=>errors.push('pageerror: '+e.message))
  await page.route('**/*',route=>{
    const u=new URL(route.request().url())
    if(u.hostname!=='ccb.local')return route.abort()
    if(u.pathname==='/favicon.ico')return route.fulfill({status:204})
    return route.fulfill({path:path.join(dist,u.pathname==='/'?'index.html':u.pathname)})
  })
  page.on('console',m=>{if(m.type()==='error'){if(process.env.DBG)console.log('CONSOLE',m.text().slice(0,300));errors.push('console: '+m.text())}})
  page.on('pageerror',e=>{if(process.env.DBG)console.log('PAGEERR',e.message)})
  await page.exposeFunction('archiveBridge',async(cmd,{op,args})=>{try{
    if(cmd!=='archive')return {state:'idle'}
    if(process.env.DBG)console.log('BRIDGE',op,JSON.stringify(args)?.slice(0,120))
    if(op==='boot')return boot()
    if(op==='prefs-last-contest')return local(op,...args)
    if(op==='open'||op==='reconnect')return request('ping')
    if(op==='open-workspace'||op==='new-workspace'){
      const p=args[0]
      if(op==='new-workspace'){fs.mkdirSync(p,{recursive:true});run(ccb('archive-cli'),['init',p],{env})}
      const wid=fs.readFileSync(path.join(p,'.ccb'),'utf8').split('\n')[1]
      await stop();await serve(p,wid);local('prefs-set-workspace',p,wid);return request('ping')
    }
    if(op==='shutdown'){const v=request('shutdown',...args);await stop();return v}
    if(op==='control-status')return {ok:true,at_ms:Date.now(),systems:{console:{running:true,pid:4242,workspace:wsRoot},platform:{configured:false,auto_sync:false,last_sync_ms:null,last_error:null,swarm_direct:false},swarm:{running:false,processes:[],state:'stopped'},btfly:{daemon:false,desktop:false,running:false,tasks:{total:0,running:0,paused:0,done:0},state:'stopped'}},actions:[],notes:[]}
    if(op==='storage-info'||op.startsWith('storage-')||op==='migrate-preview'||op==='cache-clean')return local(op,...args)
    return request(op,...args)
  }catch(e){if(process.env.DBG)console.log('BRIDGE-ERR',op,e.message.slice(0,300));throw e}})
  await page.addInitScript(()=>{window.isTauri=true;window.__TAURI_INTERNALS__={invoke:(cmd,args)=>window.archiveBridge(cmd,args)}})
  const click=name=>page.getByRole('button',{name,exact:true}).click()
  const clickTab=label=>page.locator('[data-testid=page-tabs] [role=tab]',{hasText:label}).first().click()
  const until=async(fn,timeout=9000,label='condition')=>{const end=Date.now()+timeout;let last;while(Date.now()<end){try{const v=await fn();if(v)return v}catch(e){last=e}await new Promise(r=>setTimeout(r,100))}throw new Error('等待超时：'+label+(last?'（'+last.message+'）':''))}
  const contestByName=name=>request('snapshot').contests.find(c=>c.name===name)
  await page.goto('https://ccb.local/')

  // 1) 打开工作区后点「新建赛事」：无赛事编号输入，只有赛事名称+开始时间+「创建赛事」
  try{await page.getByRole('heading',{name:'未选择赛事'}).waitFor({timeout:6000})}catch(e){console.log('BODY:',(await page.locator('body').innerText()).replace(/\s+/g,' ').slice(0,600));throw e}
  assert.ok(fs.existsSync(path.join(ws,'.ccb')),'默认工作区 .ccb 缺失')
  await click('新建赛事')
  const dialog=page.locator('dialog[open]')
  await dialog.waitFor()
  assert.equal(await dialog.locator('input[name="赛事编号"]').count(),0,'新建赛事弹窗不应再有赛事编号输入框')
  assert.equal(await dialog.getByRole('button',{name:'保存',exact:true}).count(),0,'新建赛事弹窗不应再使用保存按钮')
  const nameInput=dialog.locator('input[name="赛事名称"]')
  const startInput=dialog.locator('input[name="开始时间"]')
  await nameInput.waitFor();await startInput.waitFor()
  assert.equal(await startInput.getAttribute('type'),'datetime-local','开始时间应为 datetime-local')
  const defaultStart=await startInput.inputValue()
  assert.match(defaultStart,/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/,'开始时间默认值应为当前本地时间（YYYY-MM-DDTHH:mm）：'+defaultStart)
  assert.equal(await dialog.getByRole('button',{name:'创建赛事',exact:true}).count(),1,'提交按钮应为「创建赛事」')
  await page.screenshot({path:path.join(out,'01-create-form.png')})
  console.log('PASS 1 新建赛事弹窗：无赛事编号输入，仅赛事名称+开始时间(datetime-local 默认 '+defaultStart+')+创建赛事')

  // 2) 过去时间创建第一场：自动编号 + started_ms 写入 + event_revision=1
  const pastMs=Math.floor((Date.now()-60*60*1000)/60000)*60000
  const pastStr=localInput(pastMs)
  await nameInput.fill('自动编号杯')
  await startInput.fill(pastStr)
  await click('创建赛事')
  await page.locator('main').getByText('赛事准备台',{exact:false}).first().waitFor()
  await page.locator('aside nav button',{hasText:'总览'}).first().click()
  await page.getByRole('heading',{name:'自动编号杯'}).waitFor()
  const c1=contestByName('自动编号杯')
  assert.ok(c1,'快照中应包含新建的「自动编号杯」')
  assert.match(c1.id,idRe,'自动生成的赛事编号应匹配 c-YYYYMMDD-HHMMSS[-n]：'+c1.id)
  assert.equal(c1.name,'自动编号杯','赛事名称应正确保存')
  assert.equal(c1.started_ms,new Date(pastStr).getTime(),'started_ms 应等于输入的开始时间（datetime-local 分钟精度）')
  assert.equal(c1.event_revision,1,'开始时间写入后 event_revision 应为 1')
  await page.getByText('结束计时').waitFor()
  assert.equal(await page.getByRole('button',{name:'开始计时',exact:true}).count(),0,'创建后概览不应再出现「开始计时」')
  await page.screenshot({path:path.join(out,'02-created.png')})
  console.log('PASS 2 过去时间创建：自动编号 '+c1.id+'，started_ms='+c1.started_ms+'，event_revision=1，概览显示结束计时')

  // 3) 生命周期：过去开始时间 → 进行中；开始比赛记录禁用、结束比赛可点
  await clickTab('运行总控')
  const life=page.locator('section.lifecycle-card')
  await life.waitFor()
  await life.locator('[data-field="actual_start"]').waitFor()
  const startText=(await life.locator('[data-field="actual_start"]').innerText()).trim()
  assert.ok(!startText.includes('尚未开始')&&/\d{4}/.test(startText),'生命周期应显示实际开始时间：'+startText)
  await until(async()=> (await life.locator('.lifecycle-state').innerText()).trim()!=='未开始',6000,'生命周期状态加载')
  assert.equal((await life.locator('.lifecycle-state').innerText()).trim(),'进行中','过去开始时间生命周期状态应为进行中')
  assert.equal(await life.getByRole('button',{name:'开始比赛记录',exact:true}).isDisabled(),true,'开始比赛记录应禁用')
  assert.equal(await life.getByRole('button',{name:'结束比赛',exact:true}).isEnabled(),true,'结束比赛应可点')
  console.log('PASS 3 生命周期进行中、开始比赛记录 disabled、结束比赛 enabled、实际开始 '+startText)

  // 4) 再通过 UI 新建第二场：编号不冲突，页面自动切到第二场
  await click('新建赛事')
  await page.locator('dialog[open] input[name="赛事名称"]').fill('自动编号杯 II')
  const secondMs=Math.floor((Date.now()-30*60*1000)/60000)*60000
  const secondStr=localInput(secondMs)
  await page.locator('dialog[open] input[name="开始时间"]').fill(secondStr)
  await click('创建赛事')
  await page.locator('main').getByText('赛事准备台',{exact:false}).first().waitFor()
  await page.locator('aside nav button',{hasText:'总览'}).first().click()
  await page.getByRole('heading',{name:'自动编号杯 II'}).waitFor()
  const all2=request('snapshot').contests
  const c2=all2.find(c=>c.name==='自动编号杯 II')
  assert.ok(all2.some(c=>c.id===c1.id)&&c2,'两场赛事均应保留在快照中')
  assert.notEqual(c2.id,c1.id,'两场赛事自动编号不应相同')
  assert.match(c2.id,idRe,'第二场编号应匹配正则：'+c2.id)
  assert.equal(c2.started_ms,new Date(secondStr).getTime(),'第二场 started_ms 应等于输入时间')
  assert.equal(c2.event_revision,1,'第二场开始时间写入后 event_revision 应为 1')
  assert.equal(await page.locator('.top select[aria-label="当前赛事"]').inputValue(),c2.id,'创建后应自动选中第二场')
  console.log('PASS 4 第二场自动编号 '+c2.id+' 与首场不同，页面自动切到第二场')

  // 5) 未来开始时间：直接 contest-create，页面选中后状态未开始且按钮禁用、顶部计时 --:--:--
  const futureMs=Date.now()+3600*1000
  const fc=request('contest-create','未来场',String(futureMs))
  assert.match(fc.contest,idRe,'未来场编号应匹配正则：'+fc.contest)
  assert.equal(fc.name,'未来场','contest-create 应返回赛事名称')
  assert.equal(fc.started_ms,futureMs,'contest-create 应返回输入的开始时间')
  const future=contestByName('未来场')
  assert.ok(future,'未来场应出现在快照中')
  assert.equal(future.started_ms,futureMs,'未来场 started_ms 应为未来值')
  assert.equal(future.event_revision,1,'未来场开始时间写入后 event_revision 应为 1')
  await click('刷新')
  await page.getByText('已读取最新档案。').waitFor()
  await page.locator('.top select[aria-label="当前赛事"]').selectOption(future.id)
  await page.getByRole('heading',{name:'未来场'}).waitFor()
  await until(async()=> (await life.locator('.lifecycle-state').innerText()).trim()==='未开始',6000,'未来场生命周期状态应为未开始')
  assert.equal(await life.getByRole('button',{name:'开始比赛记录',exact:true}).isDisabled(),true,'未开始时开始比赛记录应禁用')
  assert.equal(await life.getByRole('button',{name:'结束比赛',exact:true}).isDisabled(),true,'未开始时结束比赛应禁用')
  assert.equal((await page.locator('.top .clock').innerText()).trim(),'--:--:--','未来开始时间顶部计时应为 --:--:--')
  await page.screenshot({path:path.join(out,'03-future.png')})
  console.log('PASS 5 未来场 started_ms='+futureMs+'：未开始、开始比赛记录/结束比赛 disabled、顶部计时 --:--:--')

  // 6) 刷新页面自动重开上次赛事（未来场），全部赛事仍在，无页面/控制台错误
  await page.reload()
  await page.getByRole('heading',{name:'未来场'}).waitFor()
  assert.equal(await page.locator('.top select[aria-label="当前赛事"]').inputValue(),future.id,'刷新后应自动重开上次赛事')
  const afterReload=request('snapshot').contests
  assert.ok(afterReload.length>=3,'刷新后三场赛事仍应存在')
  for(const name of ['自动编号杯','自动编号杯 II','未来场']){
    const c=afterReload.find(x=>x.name===name)
    assert.ok(c&&idRe.test(c.id),'刷新后赛事应保留且编号合法：'+name)
  }
  assert.deepEqual(errors,[],'页面出现 pageerror/console 错误：'+JSON.stringify(errors.slice(0,5)))
  console.log('PASS 6 刷新后自动重开上次赛事（未来场），三场赛事保留，无页面/控制台错误')
  console.log('CONTEST AUTO ID UI CHECK PASSED')
 }finally{
  await stop();await browser.close();try{fs.rmSync(tmp,{recursive:true,force:true,maxRetries:3})}catch{}
 }
}
test().catch(e=>{console.error('FAILED:',e&&e.stack||e);process.exit(1)})
