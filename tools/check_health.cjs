// 第 05 批 UI 验收：总览「本机环境检查」四态（missing/ok/warn/stale）+ 问题列表折叠 + 快速/完整检查按钮；
// 设置「运行状态」六行表格、install_version/layout、btfly 端口不监听为「离线」→ 脚本内子进程监听 127.0.0.1:18731 后刷新为「运行中」；
// 1586×992 与 1366×768 不溢出；截图 target/ui-qa/health/*.png。
// 后端 Rust（crates/archive/src/health.rs 的 env-report/env-run/runtime-status）尚在并行实现；本脚本只写不主动运行，待 op 就绪后再跑。
// 结构参照 tools/check_default_storage.cjs 与 tools/check_model_center.cjs：Playwright route ccb.local + exposeFunction archiveBridge；
// 临时 CCB_DATA_ROOT + 临时安装根（<tmp>/安装 根/02-Control/app 复制 release exe），不碰真实安装、真实报告、GUI 或 ZC_ZKT。
// 运行: NODE_PATH=<playwright node_modules> CCB_QA_BIN=target/release node tools/check_health.cjs
const {chromium}=require(process.env.PW_CORE||'playwright'),fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),cp=require('node:child_process'),os=require('node:os'),net=require('node:net')
const dist=path.resolve('ui/dist'),out=path.resolve('target/ui-qa/health')
fs.mkdirSync(out,{recursive:true})
const bin=path.resolve(process.env.CCB_QA_BIN||'target/release')
const exeName=app=>'ccb-'+app+'.exe'
const pad2=n=>String(n).padStart(2,'0')
const isoAt=d=>{
 const off=-d.getTimezoneOffset(),sign=off>=0?'+':'-',abs=Math.abs(off)
 return `${d.getFullYear()}-${pad2(d.getMonth()+1)}-${pad2(d.getDate())}T${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}${sign}${pad2(Math.floor(abs/60))}:${pad2(abs%60)}`
}
const portOpen=(port=18731)=>new Promise(resolve=>{
 const s=net.connect({host:'127.0.0.1',port})
 const done=v=>{try{s.destroy()}catch{};resolve(v)}
 s.setTimeout(400)
 s.once('connect',()=>done(true))
 s.once('timeout',()=>done(false))
 s.once('error',()=>done(false))
})
const listenPort=(port=18731)=>new Promise(resolve=>{
 const code=`const net=require('net');const s=net.createServer(c=>{try{c.end()}catch{}});s.on('error',e=>{console.error('ERR '+e.code);process.exit(2)});s.listen(${port},'127.0.0.1',()=>console.log('READY'));`
 const child=cp.spawn(process.execPath,['-e',code],{windowsHide:true,stdio:['ignore','pipe','pipe']})
 let outText='',errText='',settled=false
 const finish=(ok,why='')=>{if(settled)return;settled=true;clearTimeout(timer);resolve({child,ok,why:errText||why})}
 const timer=setTimeout(()=>finish(false,'timeout'),5000)
 child.stdout.on('data',d=>{outText+=String(d);if(outText.includes('READY'))finish(true)})
 child.stderr.on('data',d=>{errText+=String(d)})
 child.once('exit',c=>finish(false,'exit '+c))
 child.once('error',e=>{errText+=e.message;finish(false)})
})
async function test(){
 const browser=await chromium.launch({channel:'chrome',headless:true})
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-health-ui-'))
 // 临时安装布局：<tmp>/安装 根/02-Control/app/{ccb-archive-host,ccb-archive-cli,ccb-desktop}.exe
 // 按 ccb-domain::layout：exe 位于 .../02-Control/app 时 base_root=02-Control，install_root=安装 根。
 const install=path.join(tmp,'安装 根')
 const control=path.join(install,'02-Control')
 const appDir=path.join(control,'app')
 const dataRoot=control
 const ws=path.join(dataRoot,'workspace','default')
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
 // 安装元数据：install_version 与 layout=installed
 const setupDir=path.join(install,'04-Setup')
 const checkerDir=path.join(setupDir,'checker')
 const reportPath=path.join(checkerDir,'last-report.json')
 fs.mkdirSync(checkerDir,{recursive:true})
 fs.writeFileSync(path.join(setupDir,'install-state.json'),JSON.stringify({version:'2026.12.22',installed_at:isoAt(new Date())},null,1)+'\n')
 // 其余组件占位文件：btfly exe（存在才会探测 18731 端口）、蜂群 venv（pyvenv.cfg version=3.14.7）、MCP README
 fs.mkdirSync(path.join(install,'03-BTFly','application'),{recursive:true})
 fs.writeFileSync(path.join(install,'03-BTFly','application','CTF-BTFly.exe'),'placeholder-btfly-exe\n')
 const swarmExt=path.join(install,'01-Swarm','extension')
 fs.mkdirSync(path.join(swarmExt,'.venv','Scripts'),{recursive:true})
 fs.writeFileSync(path.join(swarmExt,'.venv','pyvenv.cfg'),'home = C:\\Python314\nversion = 3.14.7\n')
 fs.writeFileSync(path.join(swarmExt,'.venv','Scripts','python.exe'),'placeholder-python\n')
 fs.mkdirSync(path.join(control,'mcp'),{recursive:true})
 fs.writeFileSync(path.join(control,'mcp','README.md'),'# MCP\n\n占位说明。\n')
 // 报告样本：ok(warn0 fail0) / warn(7 条 WARN 用于折叠) / stale(checked_at 旧于 24h) / missing(删文件)
 const mkItems=rows=>rows.map(([name,status,detail,fix])=>({name,status,detail,fix}))
 const baseReport=over=>({schema:'ccb-check-report/1',checked_at:isoAt(new Date()),root:install,full:true,summary:{pass:0,warn:0,fail:0},items:[],data_protection:{},...over})
 const sampleOk=()=>baseReport({full:true,summary:{pass:16,warn:0,fail:0},items:mkItems([['工作区目录','PASS','目录可读',''],['归档索引','PASS','索引一致','']])})
 const sampleWarn=()=>baseReport({full:false,summary:{pass:9,warn:7,fail:0},items:mkItems([['已通过项（不应显示）','PASS','正常',''],...Array.from({length:7},(_,i)=>['提示项 '+(i+1),'WARN','示例提示说明 '+(i+1),'示例修复建议 '+(i+1)])])})
 const sampleStale=()=>baseReport({full:true,checked_at:isoAt(new Date(Date.now()-48*3600*1000)),summary:{pass:15,warn:1,fail:0},items:mkItems([['录像目录','WARN','目录不存在或不可写','在设置中检查录像保存位置']])})
 const writeReport=r=>{fs.mkdirSync(path.dirname(reportPath),{recursive:true});fs.writeFileSync(reportPath,JSON.stringify(r,null,1)+'\n')}
 const removeReport=()=>{try{fs.rmSync(reportPath,{force:true})}catch{}}
 const env={...process.env,CCB_DATA_ROOT:dataRoot,CCB_EXE_DIR:appDir,CCB_CREDENTIAL_DIR:cred,LOCALAPPDATA:path.join(tmp,'本机应用数据')}
 let host=null,id='',portChild=null
 const run=(file,args,opt={})=>cp.execFileSync(file,args,{encoding:'utf8',windowsHide:true,stdio:['pipe','pipe','pipe'],env,...opt})
 const local=(op,...args)=>JSON.parse(run(hostExe,['local-request',op],{input:JSON.stringify(args.map(String))}))
 const request=(op,...args)=>JSON.parse(run(hostExe,['request-stdin',id,op],{input:JSON.stringify(args.map(String))}))
 const pingOk=()=>{try{request('ping');return true}catch{return false}}
 const stop=async()=>{if(host){try{host.kill()}catch{}host=null;for(let i=0;i<50&&pingOk();i++)await new Promise(r=>setTimeout(r,60))}}
 const init=JSON.parse(run(cliExe,['init',ws]))
 id=init.workspace_id
 host=cp.spawn(hostExe,['serve',ws,id],{windowsHide:true,stdio:'ignore',env})
 for(let n=0;n<120;n++){if(pingOk())break;await new Promise(r=>setTimeout(r,80))}
 try{
  assert.ok(pingOk(),'archive host did not start')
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
      if(op==='open'||op==='reconnect')return request('ping')
      // 本机健康/运行状态 op 与设置页既有数据 op 全部转发给临时安装布局的 archive-host local-request
      if(op==='env-report'||op==='env-run'||op==='runtime-status')return local(op,...args)
      if(op==='storage-info'||op.startsWith('storage-')||op==='migrate-preview'||op==='cache-clean')return local(op,...args)
      if(op.startsWith('models-')||op.startsWith('adapters-'))return local(op,...args)
      return request(op,...args)
    }catch(e){if(process.env.DBG)console.log('BRIDGE-ERR',op,e.message.slice(0,300));throw e}
  })
  await page.addInitScript(()=>{window.isTauri=true;window.__TAURI_INTERNALS__={invoke:(cmd,args)=>window.archiveBridge(cmd,args)}})
  const click=name=>page.getByRole('button',{name,exact:true}).click()
  const clickTab=label=>page.locator('[data-testid=page-tabs] [role=tab]',{hasText:label}).first().click()
  const overflow=async()=>{
    const bad=await page.evaluate(()=>Array.from(document.querySelectorAll('main,.top,aside,body,section.envcheck,section.runtime')).filter(el=>el.scrollWidth>el.clientWidth+1).map(e=>e.tagName+'.'+(e.className||'')))
    assert.deepEqual(bad,[],'页面出现横向溢出：'+JSON.stringify(bad))
  }
  const envSection=()=>page.locator('section.envcheck')
  const badge=()=>envSection().locator('.envcheck-badge').first()
  const hasContest=async()=>await page.locator('.top select[aria-label="当前赛事"]').count()>0
  // 新壳总览页在无赛事时只渲染「未选择赛事」占位（不渲染各子栏内容），先通过界面建立一场赛事再进入总览子栏
  const ensureContest=async()=>{
    if(await hasContest())return
    await page.getByRole('heading',{name:'未选择赛事'}).waitFor()
    await click('新建赛事')
    await page.locator('input[name="赛事名称"]').fill('演示杯 2026')
    await page.locator('input[name="开始时间"]').fill('2026-12-25T09:00')
    await click('创建赛事')
    await page.locator('.top select[aria-label="当前赛事"]').waitFor()
    await page.locator('aside nav button',{hasText:'总览'}).first().click()
    await page.locator('main h1',{hasText:'总览'}).waitFor()
  }
  const enterOverview=async()=>{
    await page.goto('https://ccb.local/')
    await page.getByText('打开比赛档案').waitFor()
    await click('打开工作区')
    await page.locator('main h1',{hasText:'总览'}).waitFor()
    await ensureContest()
    await clickTab('本机信息')
    await envSection().waitFor()
    try{await badge().waitFor({timeout:8000})}catch(e){
      console.log('ENVCHECK BODY:',(await envSection().innerText()).replace(/\s+/g,' ').slice(0,600))
      throw e
    }
    return envSection()
  }
  const enterRuntime=async()=>{
    await click('设置')
    await page.locator('main h1',{hasText:'设置'}).waitFor()
    await clickTab('录制与通知')
    await page.getByRole('heading',{name:'运行状态'}).waitFor()
    const section=page.locator('section.runtime')
    await section.locator('.runtime-table tbody tr').first().waitFor()
    await section.scrollIntoViewIfNeeded()
    return section
  }

  // A. missing：不写报告
  removeReport()
  let section=await enterOverview()
  await page.getByRole('heading',{name:'本机环境检查'}).waitFor()
  assert.equal(await badge().getAttribute('data-env-state'),'missing','无报告时状态应为 missing')
  let text=await section.innerText()
  assert.ok(text.includes('尚未运行环境检查'),'missing 应显示「尚未运行环境检查」')
  await section.getByRole('button',{name:'快速检查',exact:true}).waitFor()
  await section.getByRole('button',{name:'完整检查',exact:true}).waitFor()
  await overflow()
  await page.screenshot({path:path.join(out,'01-env-missing.png')})
  console.log('PASS A missing：尚未运行环境检查 + 两个检查按钮')

  // B. ok：warn=0 fail=0
  writeReport(sampleOk())
  section=await enterOverview()
  assert.equal(await badge().getAttribute('data-env-state'),'ok','通过报告状态应为 ok')
  text=await section.innerText()
  const metaOk=await section.locator('.envcheck-meta').innerText()
  assert.match(metaOk,/通过\s*16/,'ok 报告通过计数应为 16')
  assert.match(metaOk,/提示\s*0/,'ok 报告提示计数应为 0')
  assert.match(metaOk,/失败\s*0/,'ok 报告失败计数应为 0')
  assert.ok((await section.locator('.envcheck-full').innerText()).includes('完整检查'),'full=true 应标「完整检查」')
  assert.equal(await section.locator('.envcheck-issue').count(),0,'ok 报告不应有问题条目')
  assert.ok((await section.locator('.envcheck-message').innerText()).trim().length>0,'ok 报告应有状态消息')
  await overflow()
  await page.screenshot({path:path.join(out,'02-env-ok.png')})
  console.log('PASS B ok：徽标/计数 16-0-0/完整检查/无问题条目')

  // C. warn：7 条 WARN（另含 1 条 PASS），超过 5 条折叠「还有 2 项」
  writeReport(sampleWarn())
  section=await enterOverview()
  assert.equal(await badge().getAttribute('data-env-state'),'warn','警告报告状态应为 warn')
  const metaWarn=await section.locator('.envcheck-meta').innerText()
  assert.match(metaWarn,/通过\s*9/,'warn 报告通过计数应为 9')
  assert.match(metaWarn,/提示\s*7/,'warn 报告提示计数应为 7')
  assert.match(metaWarn,/失败\s*0/,'warn 报告失败计数应为 0')
  assert.ok((await section.locator('.envcheck-full').innerText()).includes('快速检查'),'full=false 应标「快速检查」')
  assert.equal(await section.locator('.envcheck-issue').count(),5,'问题超过 5 条时应先显示 5 条')
  text=await section.innerText()
  assert.ok(!text.includes('已通过项（不应显示）'),'PASS 项不应出现在问题列表')
  const firstIssue=(await section.locator('.envcheck-issue').first().innerText()).replace(/\s+/g,' ')
  assert.ok(firstIssue.includes('提示项 1')&&firstIssue.includes('示例提示说明 1')&&firstIssue.includes('示例修复建议 1'),'问题条目应含 名称+detail+fix：'+firstIssue)
  const more=section.getByRole('button',{name:'还有 2 项',exact:true})
  await more.waitFor()
  await overflow()
  await page.screenshot({path:path.join(out,'03-env-warn.png')})
  await more.click()
  assert.equal(await section.locator('.envcheck-issue').count(),7,'点击「还有 2 项」后应展开为 7 条')
  assert.equal(await section.getByRole('button',{name:'收起',exact:true}).count(),1,'展开后应出现「收起」')
  await section.scrollIntoViewIfNeeded()
  await page.screenshot({path:path.join(out,'04-env-warn-expanded.png')})
  console.log('PASS C warn：计数 9-7-0、问题列表 5+2 折叠与详情/修复')

  // D. stale：checked_at 旧于 24h
  writeReport(sampleStale())
  section=await enterOverview()
  assert.equal(await badge().getAttribute('data-env-state'),'stale','48h 前报告状态应为 stale')
  text=await section.innerText()
  assert.ok(text.includes('检查报告已过期'),'stale 应显示过期消息')
  const metaStale=await section.locator('.envcheck-meta').innerText()
  assert.match(metaStale,/检查时间\s+\S+/,'stale 应显示检查时间')
  assert.ok(!/检查时间\s+暂无记录/.test(metaStale),'stale 检查时间不应为暂无记录')
  assert.equal(await section.locator('.envcheck-issue').count(),1,'stale 仍应列出报告内问题项')
  await overflow()
  await page.screenshot({path:path.join(out,'05-env-stale.png')})
  console.log('PASS D stale：过期提示 + 检查时间 + 仍带问题列表')

  // E. 按钮：[快速检查] 调 preflight 并刷新 env-report；[完整检查] 无脚本时 warn 显示后端中文错误
  writeReport(sampleOk())
  section=await enterOverview()
  await section.getByRole('button',{name:'快速检查',exact:true}).click()
  const quickNote=section.locator('.envcheck-note').last()
  await quickNote.waitFor({timeout:20000})
  const quickText=await quickNote.innerText()
  assert.ok(quickText.includes('快速检查'),'快速检查后应显示摘要/错误提示：'+quickText)
  await section.getByRole('button',{name:'快速检查',exact:true}).waitFor({timeout:10000})
  assert.equal(await badge().getAttribute('data-env-state'),'ok','快速检查后 env-report 应重新读取（ok 样本仍在）')
  await page.screenshot({path:path.join(out,'06-env-quick-check.png')})
  await section.getByRole('button',{name:'完整检查',exact:true}).click()
  const fullNote=section.locator('.envcheck-note.level-warn').last()
  await fullNote.waitFor({timeout:20000})
  const fullText=await fullNote.innerText()
  assert.ok(fullText.includes('完整检查'),'无脚本布局下完整检查应给出 warn 提示：'+fullText)
  await section.getByRole('button',{name:'完整检查',exact:true}).waitFor({timeout:10000})
  await page.screenshot({path:path.join(out,'07-env-full-check-warn.png')})
  console.log('PASS E 快速检查('+quickText.replace(/\s+/g,' ').slice(0,90)+')；完整检查无脚本 warn('+fullText.replace(/\s+/g,' ').slice(0,90)+')')

  // F. 设置 → 运行状态：六行表格、顶部版本/布局、btfly 离线 → 监听 18731 后刷新为运行中
  const portInitiallyOpen=await portOpen(18731)
  const rt=await enterRuntime()
  assert.equal(await rt.locator('.runtime-table tbody tr').count(),6,'运行状态表格应有 6 行')
  const heads=await rt.locator('.runtime-table thead th').allInnerTexts()
  assert.deepEqual(heads.map(s=>s.trim()),['名称','版本','位置','状态','详情'],'表头应为 名称/版本/位置/状态/详情')
  const rtText=await rt.innerText()
  for(const label of ['中控台','归档后台','蜂群','BTFLy','录制','MCP'])assert.ok(rtText.includes(label),'运行状态应包含组件：'+label)
  const rtMeta=await rt.locator('.runtime-meta').innerText()
  assert.ok(rtMeta.includes('2026.12.22'),'顶部应显示 install_version 2026.12.22：'+rtMeta.replace(/\s+/g,' '))
  assert.ok(rtMeta.includes('installed'),'顶部应显示 layout installed：'+rtMeta.replace(/\s+/g,' '))
  const knownStates=['运行中','已安装（未验证运行）','无响应','离线','未检查','未安装']
  const squash=s=>s.replace(/\s+/g,'')
  for(const idn of ['console','archive','swarm','btfly','recorder','mcp']){
    const row=rt.locator('.runtime-table tr[data-component="'+idn+'"]')
    assert.equal(await row.count(),1,'缺少组件行：'+idn)
    assert.equal(await row.locator('.runtime-dot').count(),1,'组件行应有状态色点：'+idn)
    const st=squash(await row.locator('.runtime-state').innerText())
    assert.ok(knownStates.some(k=>squash(k)===st),'组件 '+idn+' 状态中文不在映射表内：'+st)
    assert.ok((await row.locator('.runtime-path').innerText()).trim().length>0,'组件 '+idn+' 应显示位置')
  }
  const btflyState=()=>rt.locator('.runtime-table tr[data-component="btfly"] .runtime-state')
  if(!portInitiallyOpen){
    assert.equal(squash(await btflyState().innerText()),'离线','btfly 端口未监听时应显示「离线」')
    assert.ok((await btflyState().getAttribute('class')).includes('state-offline'),'btfly 离线应有 state-offline 色点样式')
    await overflow()
    await page.screenshot({path:path.join(out,'08-settings-runtime-offline.png')})
    console.log('PASS F1 运行状态 6 行 + install_version/layout + btfly「离线」')

    const srv=await listenPort(18731)
    if(!srv.ok){
      console.log('SKIP 无法监听 127.0.0.1:18731（端口被占或启动失败）：'+(srv.why||'').replace(/\s+/g,' ').slice(0,160))
    }else{
      portChild=srv.child
      await rt.locator('button',{hasText:'刷新'}).click()
      const running=btflyState().filter({hasText:'运行中'})
      try{await running.waitFor({timeout:10000})}catch(e){
        console.log('BTFLY STATE:',(await btflyState().innerText()).trim(),'| RUNTIME:',(await rt.innerText()).replace(/\s+/g,' ').slice(0,500))
        throw e
      }
      assert.ok((await btflyState().getAttribute('class')).includes('state-running'),'btfly 运行中应有 state-running 色点样式')
      await overflow()
      await page.screenshot({path:path.join(out,'09-settings-runtime-running.png')})
      console.log('PASS F2 监听 127.0.0.1:18731 后刷新，btfly 显示「运行中」')
    }
  }else{
    console.log('SKIP 127.0.0.1:18731 开始前已被占用：跳过「离线」与临时监听节点步骤')
    await overflow()
    await page.screenshot({path:path.join(out,'08-settings-runtime.png')})
  }

  // G. 1366×768 与 1586×992 不溢出（总览问题列表 + 设置运行状态）
  writeReport(sampleWarn())
  await page.setViewportSize({width:1366,height:768})
  section=await enterOverview()
  await section.scrollIntoViewIfNeeded()
  await overflow()
  await page.screenshot({path:path.join(out,'10-overview-1366x768.png')})
  const rtSmall=await enterRuntime()
  await rtSmall.scrollIntoViewIfNeeded()
  await overflow()
  await page.screenshot({path:path.join(out,'11-settings-runtime-1366x768.png')})
  await page.setViewportSize({width:1586,height:992})
  await overflow()
  assert.deepEqual(errors,[],'页面出现 JS 错误：'+JSON.stringify(errors))
  console.log('PASS G 1366×768 与 1586×992 无横向溢出，无页面错误')
  console.log('HEALTH UI CHECK PASSED')
 }finally{
  try{portChild&&portChild.kill()}catch{}
  await stop()
  await browser.close()
  try{fs.rmSync(tmp,{recursive:true,force:true})}catch{}
 }
}
test().catch(e=>{console.error('FAILED:',e&&e.message||e);process.exit(1)})
