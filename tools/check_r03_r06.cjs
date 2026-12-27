// 第 05 批剩余 R03–R06 UI 验收（真实 archive-host / archive-cli 二进制 + 构建后的 ui/dist）：
// 1) 总览「比赛计划」：表单保存（时区/负责人/计划起止跨日/材料/设备/提醒规则/备注）→ 刷新保留 → 修改一次 → 历史 ≥2 条；
// 2) 「比赛生命周期」：开始比赛记录(clock start 显示实际开始)→ 暂停观察(提示「观察已暂停（入档与录像不受影响）」)→ 继续观察
//    → 停止录制/断开后台可点（不强制副作用；停止录制仅打开独立录制窗口）→ 隐藏到托盘(window-hide) → 结束比赛(clock end)；
// 3) 「启动恢复」：recovery-summary 真实字段、null 显示「无法读取」/「—」（通过移走 staging 目录触发真实 null）、重新检查可用；
// 4) 顶栏通知中心：五类告警（数据丢失风险>录像异常>存储不足>复核待办>低额）排序、重复合并、首次出现/已解除、点击跳转。
// 可控夹具：storage-info 在脚本内低磁盘步骤覆盖 free_bytes；recording_panel 在脚本内返回授权即将到期状态；window-hide 仅计数。
// 运行: NODE_PATH=<playwright-core 所在 node_modules> CCB_QA_BIN=target/release node tools/check_r03_r06.cjs
const {chromium}=require(process.env.PW_CORE||'playwright'),fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),cp=require('node:child_process'),os=require('node:os')
const dist=path.resolve('ui/dist'),out=path.resolve('target/ui-qa/r03-r06')
fs.mkdirSync(out,{recursive:true})
const ccb=app=>path.resolve(process.env.CCB_QA_BIN||'target/release','ccb-'+app+'.exe')
const hostExe=ccb('archive-host'),cliExe=ccb('archive-cli')
async function test(){
 assert.ok(fs.existsSync(hostExe),'缺少 release 程序：'+hostExe+'（先构建 Rust 或用 CCB_QA_BIN 指定）')
 assert.ok(fs.existsSync(cliExe),'缺少 release 程序：'+cliExe)
 const browser=await chromium.launch({channel:'chrome',headless:true})
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-r03r06-'))
 const data=path.join(tmp,'数据 根')
 const ws=path.join(data,'workspace','default')
 const env={...process.env,CCB_DATA_ROOT:data}
 let host=null,id='',wsRoot=''
 const run=(file,args,opt={})=>cp.execFileSync(file,args,{encoding:'utf8',windowsHide:true,stdio:['pipe','pipe','pipe'],env,...opt})
 const local=(op,...args)=>JSON.parse(run(hostExe,['local-request',op],{input:JSON.stringify(args.map(String))}))
 const request=(op,...args)=>JSON.parse(run(hostExe,['request-stdin',id,op],{input:JSON.stringify(args.map(String)),env:{...env,CCB_EXPECT_ROOT:wsRoot}}))
 const pingOk=()=>{try{request('ping');return true}catch{return false}}
 const stop=async()=>{if(host){try{host.kill()}catch{}host=null;for(let i=0;i<50&&pingOk();i++)await new Promise(r=>setTimeout(r,60))}}
 const until=async(fn,timeout=9000,label='condition',step=100)=>{
   const end=Date.now()+timeout
   let last
   while(Date.now()<end){
     try{const v=await fn();if(v)return v}catch(e){last=e}
     await new Promise(r=>setTimeout(r,step))
   }
   throw new Error('等待超时：'+label+(last?'（'+last.message+'）':''))
 }
 let bridgedErrors=[]
 try{
  const init=JSON.parse(run(cliExe,['init',ws]))
  id=init.workspace_id
  wsRoot=fs.realpathSync(ws)
  host=cp.spawn(hostExe,['serve',ws,id],{windowsHide:true,stdio:'ignore',env})
  for(let n=0;n<120;n++){if(pingOk())break;await new Promise(r=>setTimeout(r,80))}
  assert.ok(pingOk(),'archive host did not start')

  let lowDisk=false,recordingAlert=false,recordingOpen=0,hideCalls=0
  const page=await browser.newPage({viewport:{width:1586,height:992}})
  page.setDefaultTimeout(12000)
  const errors=[]
  page.on('pageerror',e=>errors.push(e.message))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
  await page.route('**/*',route=>{
    const u=new URL(route.request().url())
    if(u.hostname!=='ccb.local')return route.abort()
    if(u.pathname==='/favicon.ico')return route.fulfill({status:204})
    return route.fulfill({path:path.join(dist,u.pathname==='/'?'index.html':u.pathname)})
  })
  await page.exposeFunction('archiveBridge',async(cmd,payload)=>{
    try{
      if(cmd==='recording_panel'){
        const open=!!(payload&&payload.open)
        if(open)recordingOpen++
        if(recordingAlert)return {state:'recording',remaining_seconds:59}
        return {state:'idle'}
      }
      if(cmd!=='archive')return {state:'idle'}
      const {op,args}=payload||{}
      if(process.env.DBG)console.log('BRIDGE',op,JSON.stringify(args||[]).slice(0,160))
      if(op==='boot')return {state:'error',reason:'test',message:'测试环境未启用自动打开'}
      if(op==='prefs-last-contest')return {ok:true}
      if(op==='window-hide'){hideCalls++;return {ok:true}}
      if(op==='open'||op==='reconnect')return request('ping')
      if(op==='shutdown'){const v=request('shutdown',...args);await stop();return v}
      if(op==='storage-info'||op.startsWith('storage-')||op==='migrate-preview'||op==='cache-clean'){
        const v=local(op,...args)
        if(op==='storage-info'&&lowDisk&&v&&typeof v==='object')return {...v,free_bytes:100*1024*1024}
        return v
      }
      return request(op,...args)
    }catch(e){
      bridgedErrors.push(String(e&&e.message||e))
      if(process.env.DBG)console.log('BRIDGE-ERR',payload&&payload.op,String(e&&e.message||e).slice(0,240))
      throw e
    }
  })
  await page.addInitScript(()=>{window.isTauri=true;window.__TAURI_INTERNALS__={invoke:(cmd,args)=>window.archiveBridge(cmd,args)}})
  const click=name=>page.getByRole('button',{name,exact:true}).click()
  const clickTab=label=>page.locator('[data-testid=page-tabs] [role=tab]',{hasText:label}).first().click()
  const overflow=async(sel='main,.top,aside,body')=>{
    const bad=await page.evaluate(s=>Array.from(document.querySelectorAll(s)).filter(el=>el.scrollWidth>el.clientWidth+1).map(e=>e.tagName+'.'+(e.className||'')),sel)
    assert.deepEqual(bad,[],'页面出现横向溢出：'+JSON.stringify(bad))
  }

  // 入口：空库 → 新建赛事 + 题目 → 总览三卡出现（三卡分属不同子栏：赛中进度/运行总控/恢复与提醒）
  await page.goto('https://ccb.local/')
  await page.getByText('打开比赛档案').waitFor()
  await click('打开工作区')
  await page.getByRole('heading',{name:'未选择赛事'}).waitFor()
  assert.equal(await page.locator('dialog[open]').count(),0,'不应弹出目录选择对话框')
  await click('新建赛事')
  await page.locator('input[name="赛事名称"]').fill('演示杯 2026')
  await page.locator('input[name="开始时间"]').fill('2026-12-23T08:00')
  const startMs=new Date('2026-12-23T08:00').getTime()
  await click('创建赛事')
  // 新建赛事后按设计进入「赛事准备台」；旧总览流程用例切回总览继续。
  await page.locator('main').getByText('赛事准备台',{exact:false}).first().waitFor()
  await page.locator('aside nav button',{hasText:'总览'}).first().click()
  await page.getByRole('heading',{name:'演示杯 2026'}).waitFor()
  const createdContest=request('snapshot').contests.find(c=>c.name==='演示杯 2026')
  assert.ok(createdContest,'新建赛事后快照应包含该赛事')
  const cid=createdContest.id
  assert.match(cid,/^c-\d{8}-\d{6}(-\d+)?$/,'自动生成的赛事编号格式应为 c-YYYYMMDD-HHMMSS：'+cid)
  assert.equal(createdContest.started_ms,startMs,'创建赛事时填写的开始时间应写入赛事开始记录')
  assert.equal(createdContest.event_revision,1,'开始时间写入后赛事事件修订应为 1')
  const createdPlan=request('contest-plan',cid)
  assert.equal(createdPlan.clock.start_ms,startMs,'contest-plan 的计时起点应等于创建时填写的开始时间')
  // 第 37 条：总览不再提供「登记题目」入口；单题登记保留在「题目档案 → 全部题目」。
  await page.locator('aside nav button',{hasText:'题目档案'}).first().click()
  await page.locator('main h1',{hasText:'题目档案'}).waitFor()
  await click('登记题目')
  await page.locator('input[name="题号"]').fill('t-001')
  await page.locator('input[name="分类"]').fill('web')
  await page.locator('input[name="题名"]').fill('测试题一')
  await click('保存')
  await page.locator('.drawer').waitFor()
  await click('关闭详情')
  await page.locator('.drawer').waitFor({state:'detached'})
  await page.locator('aside nav button',{hasText:'总览'}).first().click()
  await page.locator('main h1',{hasText:'总览'}).waitFor()
  await clickTab('赛中进度')
  await page.locator('h2',{hasText:'赛中进度摘要'}).waitFor()

  // ---------- 1. 总览赛中子栏：已移除「比赛计划」卡（第 37 条），保留赛中进度摘要 ----------
  assert.equal(await page.locator('section.plan-card').count(),0,'赛中进度不再显示比赛计划卡')
  const progressText=await page.locator('main').innerText()
  assert.ok(progressText.includes('赛中进度摘要')&&progressText.includes('待复核与回执'),'赛中进度摘要保留')
  assert.ok(!progressText.includes('比赛计划'),'赛中进度不再出现比赛计划入口或文案')
  await page.screenshot({path:path.join(out,'01-progress-no-plan.png')})

  await page.reload()
  await page.getByText('打开比赛档案').waitFor()
  await click('打开工作区')
  await page.locator('main h1',{hasText:'总览'}).waitFor()
  await clickTab('运行总控')
  await page.getByRole('heading',{name:'演示杯 2026'}).waitFor()
  await clickTab('赛中进度')
  await page.locator('h2',{hasText:'赛中进度摘要'}).waitFor()
  assert.equal(await page.locator('section.plan-card').count(),0,'刷新后赛中进度仍无比赛计划卡')
  await clickTab('运行总控')
  console.log('PASS 1 赛中进度：已移除比赛计划卡，保留赛中进度摘要；题目登记改在题目档案页')

  // ---------- 2. 生命周期：创建即写入开始时间（无需点开始比赛记录）/暂停观察/继续观察/停止录制与断开可点/隐藏到托盘/结束 ----------
  const life=page.locator('section.lifecycle-card')
  await life.locator('[data-field="actual_start"]').waitFor()
  const startedText=(await life.locator('[data-field="actual_start"]').innerText()).trim()
  assert.ok(!startedText.includes('尚未开始')&&/\d{4}/.test(startedText),'创建赛事后应直接显示实际开始时间：'+startedText)
  assert.equal(request('contest-plan',cid).clock.start_ms,startMs,'计时起点应为创建时填写的开始时间')
  await until(async()=> (await life.locator('.lifecycle-state').innerText()).trim()!=='未开始',6000,'生命周期状态应为进行中')
  assert.equal((await life.locator('.lifecycle-state').innerText()).trim(),'进行中','过去开始时间应显示进行中')
  assert.equal(await life.getByRole('button',{name:'开始比赛记录',exact:true}).isDisabled(),true,'开始时间已写入，开始比赛记录应禁用')
  assert.equal(await life.getByRole('button',{name:'结束比赛',exact:true}).isEnabled(),true,'开始后结束比赛应可点')
  await until(async()=> (await life.locator('[data-field="observe_state"]').innerText()).trim()!=='读取中…',6000,'生命周期观察状态加载')
  assert.equal(await life.getByRole('button',{name:'暂停观察',exact:true}).isEnabled(),true,'开始后暂停观察应可点')
  // 暂停观察
  await life.getByRole('button',{name:'暂停观察',exact:true}).click()
  await life.locator('[data-field="paused_banner"]').waitFor()
  const banner=await life.locator('[data-field="paused_banner"]').innerText()
  assert.ok(banner.includes('观察已暂停（入档与录像不受影响）'),'暂停后应显示「观察已暂停（入档与录像不受影响）」：'+banner)
  let obs=request('observe-state',cid)
  assert.equal(obs.paused,true)
  assert.ok(obs.since_ms>0,'暂停应记录 since_ms')
  assert.equal((await life.locator('[data-field="observe_state"]').innerText()).trim(),'已暂停')
  assert.equal(await life.getByRole('button',{name:'继续观察',exact:true}).count(),1)
  assert.equal(await life.getByRole('button',{name:'暂停观察',exact:true}).count(),0)
  await life.scrollIntoViewIfNeeded()
  await page.screenshot({path:path.join(out,'03-lifecycle-paused.png')})
  // 继续观察
  await life.getByRole('button',{name:'继续观察',exact:true}).click()
  await until(()=>request('observe-state',cid).paused===false,9000,'observe resume')
  await until(async()=> (await life.locator('[data-field="observe_state"]').innerText()).trim()==='进行中',6000,'观察状态恢复')
  assert.equal(await life.locator('.lifecycle-paused').count(),0,'继续观察后不应再显示暂停横幅')
  assert.equal(await life.getByText('观察已暂停（入档与录像不受影响）').count(),0,'继续观察后不应残留观察已暂停提示')
  assert.equal(await life.getByRole('button',{name:'暂停观察',exact:true}).isEnabled(),true)
  // 停止录制 / 断开后台可点（不强制断开副作用；停止录制打开 OBS 录像页）
  const stopBtn=life.getByRole('button',{name:'停止录制',exact:true})
  const disconnectBtn=life.getByRole('button',{name:'断开后台',exact:true})
  assert.equal(await stopBtn.isEnabled(),true,'停止录制按钮应可点')
  assert.equal(await disconnectBtn.isEnabled(),true,'断开后台按钮应可点')
  await stopBtn.click()
  await page.getByRole('heading',{name:'OBS 录像',exact:true}).waitFor()
  console.log('PASS 2a 停止录制打开 OBS 录像页（屏幕墙 → 录像与截图）')
  await page.locator('aside nav button',{hasText:'总览'}).first().click()
  await page.locator('main h1',{hasText:'总览'}).waitFor()
  await clickTab('运行总控')
  await life.locator('[data-field="actual_start"]').waitFor()
  assert.equal(await disconnectBtn.isEnabled(),true,'未断开后断开后台仍应可点')
  // 隐藏到托盘
  await life.getByRole('button',{name:'隐藏到托盘',exact:true}).click()
  await until(()=>hideCalls>=1,6000,'window-hide 调用')
  await page.getByText('已隐藏到托盘。').waitFor()
  // 结束比赛
  await life.getByRole('button',{name:'结束比赛',exact:true}).click()
  await until(()=>request('contest-plan',cid).clock.end_ms!=null,9000,'clock end')
  await until(async()=>!((await life.locator('[data-field="actual_end"]').innerText()).includes('尚未结束')),9000,'实际结束时间显示')
  const endedText=(await life.locator('[data-field="actual_end"]').innerText()).trim()
  assert.ok(/\d{4}/.test(endedText),'结束后应显示实际结束时间：'+endedText)
  assert.equal(await life.getByRole('button',{name:'开始比赛记录',exact:true}).isDisabled(),true)
  assert.equal(await life.getByRole('button',{name:'结束比赛',exact:true}).isDisabled(),true)
  assert.equal(await life.getByRole('button',{name:'暂停观察',exact:true}).isDisabled(),true,'已结束后暂停观察应禁用')
  await life.scrollIntoViewIfNeeded()
  await page.screenshot({path:path.join(out,'04-lifecycle-ended.png')})
  console.log('PASS 2 生命周期：开始→暂停观察(含提示)→继续观察→停止录制/断开后台可点→隐藏到托盘→结束比赛')

  // ---------- 3. 启动恢复卡：真实字段、null→无法读取/—、重新检查 ----------
  await clickTab('恢复与提醒')
  const rec=page.locator('section.recovery-card')
  await rec.locator('.recovery-row').first().waitFor()
  let rs=request('recovery-summary')
  assert.equal(await rec.locator('[data-field="workspace_id"]').innerText(),rs.workspace_id)
  assert.equal(rs.workspace_id,id,'工作区编号应与真实工作区一致')
  assert.equal(rs.tasks_total,1)
  assert.equal(rs.tasks_without_material,1,'尚未登记材料时应有 1 题无材料')
  assert.equal(rs.last_record_ms,null,'尚无入档时 last_record_ms 应为 null')
  assert.equal(rs.last_record_task,null)
  assert.equal(await rec.locator('[data-field="index_ok"]').innerText(),rs.index_ok?'正常':'异常')
  assert.equal((await rec.locator('[data-field="computed_ms"]').innerText()).trim().length>0&&/2026/.test(await rec.locator('[data-field="computed_ms"]').innerText()),true,'检查时间应显示具体时间')
  assert.equal((await rec.locator('[data-field="last_record_ms"]').innerText()).trim(),'无法读取','null 入档时间应显示「无法读取」')
  assert.equal((await rec.locator('[data-field="last_record_task"]').innerText()).trim(),'—','null 入档题号应显示「—」')
  assert.equal((await rec.locator('[data-field="pending_staging"]').innerText()).trim(),String(rs.pending_staging))
  assert.equal((await rec.locator('[data-field="inbox_pending"]').innerText()).trim(),String(rs.inbox_pending))
  assert.equal((await rec.locator('[data-field="tasks_total"]').innerText()).trim(),'1')
  assert.equal((await rec.locator('[data-field="tasks_without_material"]').innerText()).trim(),'1')
  assert.equal((await rec.locator('[data-field="verify_bad"]').innerText()).trim(),String(rs.verify_bad))
  await rec.scrollIntoViewIfNeeded()
  await page.screenshot({path:path.join(out,'05-recovery.png')})
  // 触发真实 null：移走 staging 目录
  const staging=path.join(wsRoot,'staging')
  assert.ok(fs.existsSync(staging),'工作区应初始化 staging 目录')
  fs.rmSync(staging,{recursive:true,force:true})
  await rec.getByRole('button',{name:'重新检查',exact:true}).click()
  await until(async()=> (await rec.locator('[data-field="pending_staging"]').innerText()).trim()==='无法读取',8000,'staging null 显示无法读取')
  assert.equal(request('recovery-summary').pending_staging,null,'移走 staging 后真实后端应返回 null')
  fs.mkdirSync(staging,{recursive:true})
  await rec.getByRole('button',{name:'重新检查',exact:true}).click()
  await until(async()=> (await rec.locator('[data-field="pending_staging"]').innerText()).trim()==='0',8000,'staging 恢复后重新检查')
  assert.equal(request('recovery-summary').pending_staging,0)
  console.log('PASS 3 启动恢复：真实字段一致、null→无法读取/—、重新检查可点并刷新')

  // ---------- 4. 通知中心：五类告警、优先级、合并、首次出现/已解除、跳转 ----------
  // 4a) 数据丢失风险：真实 watch 关联后删除日志文件 → watcher error
  const logFile=path.join(tmp,'watch-log.txt')
  fs.writeFileSync(logFile,'第一行\n')
  request('watch',cid,'t-001','note','run1',logFile)
  await click('刷新')
  await page.getByText('已读取最新档案。').waitFor()
  fs.rmSync(logFile)
  await until(()=>{const w=request('watch-status');return Array.isArray(w)&&w.some(x=>x.status&&x.status.error)},9000,'watcher error')
  await until(async()=>{const t=await page.locator('.notify-count').innerText().catch(()=> '');return parseInt(t,10)>=1},9000,'通知角标出现')
  // 4b) 复核待办：真实登记 pending 复核
  const snap1=request('snapshot')
  const rev1=snap1.tasks.find(t=>t.contest===cid&&t.task==='t-001').revision
  const reviewFile=path.join(tmp,'review-note.txt')
  fs.writeFileSync(reviewFile,'人工复核记录\n')
  request('review',cid,'t-001','pending',reviewFile,'review-key',String(rev1))
  await click('刷新')
  await page.getByText('已读取最新档案。').waitFor()
  // 4c) 第 37 条：手工钱包/低额告警与预算告警已取消，不再登记低额钱包。
  // 4d) 存储不足（受控夹具）：storage-info 返回 100 MiB 可用
  lowDisk=true
  // 4e) 录像异常（受控夹具）：recording_panel 返回授权即将到期
  recordingAlert=true
  await page.getByText(/录制授权即将到期，预计剩余 59 秒/).waitFor({timeout:10000})
  // 回到总览检查三卡与通知中心
  await click('总览')
  await page.locator('main h1',{hasText:'总览'}).waitFor()
  const bell=page.getByRole('button',{name:'通知中心',exact:true})
  await bell.click()
  const pop=page.locator('.notify-pop')
  await pop.waitFor()
  await pop.locator('.notify-item[data-severity="storage"]').waitFor({timeout:10000})
  await until(async()=> (await pop.locator('.notify-item').count())>=4,9000,'通知条目 ≥4')
  const items=await pop.locator('.notify-item').evaluateAll(els=>els.map(e=>({key:e.dataset.key,sev:e.dataset.severity,resolved:e.dataset.resolved,text:e.innerText})))
  const rank={data_loss:0,recording:1,storage:2,review:3,low:4}
  for(let i=1;i<items.length;i++)assert.ok(rank[items[i-1].sev]<=rank[items[i].sev],'通知应按优先级排序：'+JSON.stringify(items.map(i=>i.sev)))
  const sevs=new Set(items.map(i=>i.sev))
  for(const s of ['data_loss','recording','storage','review'])assert.ok(sevs.has(s),'缺少告警类别：'+s+'（实际 '+JSON.stringify([...sevs])+'）')
  assert.ok(!sevs.has('low'),'不再生成低额/预算告警')
  assert.equal(new Set(items.map(i=>i.key)).size,items.length,'同 key 告警应合并为一条')
  for(const it of items)assert.ok(it.text.includes('首次出现'),'每条通知应显示首次出现时间：'+it.text.replace(/\s+/g,' ').slice(0,80))
  const watchKey=items.find(i=>i.key.startsWith('watch-error:'))
  assert.ok(watchKey&&watchKey.sev==='data_loss','日志读取中断应归入数据丢失风险：'+JSON.stringify(items.map(i=>i.key)))
  assert.ok(items.some(i=>i.key==='review-todo'&&i.sev==='review'),'缺少复核待办告警')
  assert.ok(!items.some(i=>i.key==='review-receipt'),'无回执不应再生成回执待核告警（B2 降噪）')
  assert.ok(items.some(i=>i.key==='storage-low-disk'&&i.sev==='storage'),'缺少存储不足告警')
  assert.ok(items.some(i=>i.key==='recording-expiring'&&i.sev==='recording'),'缺少录像异常告警')
  // 重复合并：等待轮询后条目数量与首次出现文案不变
  await page.waitForTimeout(1600)
  const again=await pop.locator('.notify-item').evaluateAll(els=>els.map(e=>({key:e.dataset.key,text:e.innerText})))
  assert.equal(again.length,items.length,'重复轮询不应新增重复告警')
  assert.equal(again.find(i=>i.key===watchKey.key).text,watchKey.text,'重复告警应合并并保留首次出现时间')
  await page.screenshot({path:path.join(out,'06-notify-center.png')})

  // 点击跳转
  await pop.locator('.notify-item[data-key="review-todo"]').click()
  await page.getByRole('heading',{name:'人工复核',exact:true}).waitFor()
  assert.equal(await page.locator('.notify-pop').count(),0,'点击通知后弹窗应关闭')
  await page.locator('.item').filter({hasText:'测试题一'}).waitFor()
  await click('总览')
  await bell.click()
  await page.screenshot({path:path.join(out,'07-notify-center-2.png')})
  await pop.locator('.notify-item[data-key="storage-low-disk"]').click()
  await page.getByRole('heading',{name:'设置',exact:true}).waitFor()
  await page.getByRole('heading',{name:'数据与存储',exact:true}).waitFor()
  await bell.click()
  await pop.locator('.notify-item[data-key="recording-expiring"]').click()
  await page.getByRole('heading',{name:'屏幕墙',exact:true}).waitFor()
  await page.getByRole('heading',{name:'OBS 录像',exact:true}).waitFor()
  await bell.click()
  await pop.locator('.notify-item[data-key="'+watchKey.key+'"]').click()
  await page.getByRole('heading',{name:'屏幕墙',exact:true}).waitFor()

  // 已解除：解除 watcher 关联并刷新 → 条目保留并标记已解除；已点开的通知已读，解除不改变未读数（V-P1-16）
  const unreadCount=async()=>{
    const el=page.locator('.notify-count')
    if(await el.count()===0)return 0
    return parseInt((await el.innerText()).trim()||'0',10)||0
  }
  const unreadBeforeUnwatch=await unreadCount()
  request('unwatch',cid,'t-001','note','run1')
  await click('刷新')
  await page.getByText('已读取最新档案。').waitFor()
  await page.waitForTimeout(1200)
  assert.equal(await unreadCount(),unreadBeforeUnwatch,'已解除的已读项不应改变未读红点数量')
  await bell.click()
  const resolvedItem=pop.locator('.notify-item[data-key="'+watchKey.key+'"]')
  await resolvedItem.waitFor()
  assert.equal(await resolvedItem.getAttribute('data-resolved'),'true','解除后条目应标记已解除')
  assert.ok((await resolvedItem.innerText()).includes('已解除'),'已解除通知应显示解除时间：'+(await resolvedItem.innerText()).replace(/\s+/g,' ').slice(0,80))
  await page.screenshot({path:path.join(out,'08-notify-resolved.png')})
  await pop.locator('button[aria-label="关闭通知中心"]').click()
  console.log('PASS 4 通知中心：四类告警（数据丢失/录像/存储/复核）按优先级排序、重复合并、首次出现/已解除、点击跳转；低额/预算告警已取消')

  // 布局与错误检查
  await click('总览')
  await page.locator('main h1',{hasText:'总览'}).waitFor()
  await clickTab('赛中进度')
  await page.locator('h2',{hasText:'赛中进度摘要'}).waitFor()
  await overflow()
  await page.screenshot({path:path.join(out,'09-overview-1586x992.png')})
  await page.setViewportSize({width:1366,height:768})
  await overflow()
  await bell.click()
  await pop.waitFor()
  await overflow('main,.top,aside,body,.notify-pop')
  await pop.locator('button[aria-label="关闭通知中心"]').click()
  await clickTab('恢复与提醒')
  await page.locator('section.recovery-card').scrollIntoViewIfNeeded()
  await page.screenshot({path:path.join(out,'10-overview-1366x768.png')})
  await page.setViewportSize({width:1586,height:992})
  assert.deepEqual(errors,[],'页面出现 JS/控制台错误：'+JSON.stringify(errors))
  console.log('PASS 5 布局：1586×992 与 1366×768 无横向溢出，无页面/控制台错误')
  console.log('R03-R06 UI CHECK PASSED')
 }finally{
  await stop()
  await browser.close()
  try{fs.rmSync(tmp,{recursive:true,force:true,maxRetries:3})}catch{}
 }
}
test().catch(e=>{console.error('FAILED:',e&&e.stack||e);process.exit(1)})
