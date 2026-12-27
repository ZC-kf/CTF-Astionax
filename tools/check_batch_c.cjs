// 35 号计划批次 C：批量导入结果（C21）/ 全场副本缺项（C31）/ WP 分层（C32）/
// 赛后队内交付清单（C33）/ 最近备份摘要（C34）UI 回归。
// 用法：NODE_PATH=<playwright-core 所在 node_modules> node tools/check_batch_c.cjs
// 不依赖真实归档后台：在页面加载前注入 window.__TAURI_INTERNALS__ 模拟 archive 命令，验证真实构建产物 ui/dist。
const fs=require('node:fs'),path=require('node:path'),http=require('node:http'),assert=require('node:assert/strict')
const root=path.resolve(__dirname,'..'),dist=path.join(root,'ui','dist'),out=path.join(root,'target','ui-batch-c-qa')

function loadPlaywright(){
  const tries=[]
  for(const m of ['playwright-core','playwright']){try{return require(m)}catch(e){tries.push(m)}}
  if(process.env.PW_CORE){try{return require(process.env.PW_CORE)}catch(e){tries.push(process.env.PW_CORE)}}
  throw new Error('未找到 playwright-core（尝试：'+tries.join(', ')+'）。可设置 NODE_PATH 或 PW_CORE 指向 playwright-core 目录。')
}
function chromePath(){
  if(process.env.CHROME_PATH&&fs.existsSync(process.env.CHROME_PATH))return process.env.CHROME_PATH
  const base=path.join(process.env.LOCALAPPDATA||'','ms-playwright')
  if(fs.existsSync(base)){
    const dirs=fs.readdirSync(base).filter(d=>/^chromium-\d+$/.test(d)).sort().reverse()
    for(const d of dirs){const exe=path.join(base,d,'chrome-win64','chrome.exe');if(fs.existsSync(exe))return exe}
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

// 注入页面的 Tauri 模拟层
function mockTauri(){
  const now=Date.now()
  const session={instance:'inst-batch-c',root:'C:\\Mock 工作区',workspace_id:'W-MOCK',pid:4242}
  const contest={id:'C1',name:'批次C验收赛',created_ms:now-7200000,event_revision:1,started_ms:now-3600000,
    equipment:[],wallets:[],handoff_config:{bridge:'D:\\CCB-BTFLy-交接',platform:'https://ctf.example.com',auto:false,auto_start_btfly:false,timeout_minutes:0,retry_max:2,retry_backoff_seconds:60,event_revision:1}}
  const mkTask=(task,title,extra)=>Object.assign({
    handoff:null,tool_report_count:0,evidence_revision:null,receipt_conflict:false,origins:{},runs:0,usage_revision:null,
    contest:'C1',task,title,category:'Web',revision:1,head:'h1',review:null,review_label:'待复核',receipt_label:'无回执',
    needs_receipt_review:false,wp:'底稿可用',source:'01-题面与附件',last_ms:now-60000,path:'C:\\Mock 工作区\\'+task,unregistered:[],
  },extra||{})
  const t1=mkTask('t1','示例题一 · 缺项题',{
    origins:{'01-题面与附件':1},
    runs:0,
    unregistered:['06-截图','07-回执','08-录像索引'],
    wp:'底稿可用',
  })
  const t2=mkTask('t2','示例题二 · 齐全题',{
    origins:{'01-题面与附件':1,'02-蜂群记录':1,'04-人工记录':1,'06-截图':1,'07-回执':1,'08-录像索引':1},
    runs:2,
    unregistered:[],
    wp:'有正式稿，底稿待核',
    receipt_label:'回执已记录',
  })
  const tasks=[t1,t2]
  const state={batchCalls:[],attachCalls:[],attachRun:0,ops:[]}
  window.__mock=state
  const snap=()=>({timeline:{first_hash:null,items:[],revision:0,head:'h1'},watchers:[],contests:[contest],tasks,workspace_id:'W-MOCK',as_of_ms:Date.now()})
  const overview=()=>({
    ok:true,contest:'C1',name:contest.name,generated_ms:Date.now(),status:'ready',ready:true,issue_count:0,
    fields:{
      contest:{label:'赛事编号',value:'C1',state:'ok',auto:true},
      name:{label:'赛事名称',value:contest.name,state:'ok',required:true},
      start:{label:'开始时间',value_ms:contest.started_ms,state:'ok'},
      platform:{label:'平台',state:'ok',configured:true,kind:'ctfd',kind_label:'CTFd',base_url:'http://127.0.0.1:8099',token_saved:true,token_label:'已保存（不回显）',gate_status:'ok',gate_label:'已连通',gate_message:'',gate_checked_ms:now,paused:false,auto_sync:true,last_sync_ms:now,summary:'已连通'},
      model:{label:'模型',state:'warn',configured:false,interfaces:0,interfaces_with_key:0,key_saved:false,vendors:[],apps_bound:0,apps:{},summary:'未配置'},
      handoff:{label:'交接目录',state:'ok',configured:true,customized:false,path:'C:\\Mock 工作区\\02-Control\\handoff\\C1',bridge:'C:\\Mock 工作区\\02-Control\\handoff\\C1',default_bridge:'C:\\Mock 工作区\\02-Control\\handoff\\C1',exists:true,inbox:true,outbox:true,auto:false,platform:'',summary:'已就绪'},
    },
    dirs:{handoff:'C:\\Mock 工作区\\02-Control\\handoff\\C1',inbox:'C:\\Mock 工作区\\02-Control\\handoff\\C1\\inbox',outbox:'C:\\Mock 工作区\\02-Control\\handoff\\C1\\outbox',handoff_root:'C:\\Mock 工作区\\02-Control\\handoff',data_root:'C:\\Mock 工作区',customized:false},
    issues:[],
  })
  const ready=()=>({
    ok:true,contest:'C1',configured:true,enabled:false,ready:true,state:'ready',missing:[],last_error:null,actions_count:0,last_auto:null,
    config:{...contest.handoff_config},has_token:true,token_source:'platform',
    counts:{total:0,unresolved:0,active:0,returned_unsolved:0,timeout_candidates:0},
    retries:{returned_unsolved:0,retry_max:2,retry_backoff_seconds:60,total_handoffs:0},
    btfly:{reachable:true,token_present:true,error:null},
    platform:{configured:true,base_url:'https://ctf.example.com',has_token:true},
  })
  const attachOut1={dir:'D:\\附件目录',attached:[{file:'a1_题面.pdf',task:'a1',revision:1,sha256:'a'.repeat(64)}],duplicates:[],inboxed:[{file:'readme.txt',id:'0123456789abcdef0123'}],skipped:[{file:'zero.bin',reason:'空文件已跳过'}],total:3}
  const attachOut2={dir:'D:\\附件目录',attached:[],duplicates:[{file:'a1_题面.pdf',task:'a1'}],inboxed:[{file:'readme.txt',id:'0123456789abcdef0123'}],skipped:[{file:'zero.bin',reason:'空文件已跳过'}],total:3}
  async function handleArchive(op,args){
    args=args||[];state.ops.push(op)
    switch(op){
      case 'boot':return {state:'opened',session,workspace:session.root,created:false,external:false,last_contest:'C1',notices:[]}
      case 'snapshot':return snap()
      case 'usage-summary':return {contest:'C1',budgets:[],breakdown:[],tasks:{},conflicts:[],requests:0,tokens:null,actual_micros:{},estimated_micros:{},unknown_cost:0,unstructured:0,rates:[]}
      case 'ping':return session
      case 'prefs-last-contest':return {ok:true}
      case 'control-status':return {ok:true,at_ms:Date.now(),systems:{console:{running:true,pid:4242,workspace:session.root},platform:{configured:true,auto_sync:true,last_sync_ms:now,last_error:null,swarm_direct:false},swarm:{running:false,processes:[],state:'stopped'},btfly:{daemon:true,desktop:false,running:false,tasks:{total:0,running:0,paused:0,done:0},state:'idle'}},actions:[],notes:[]}
      case 'platform-info':return {ok:true,config:null,last_run:null,tasks:[],counts:{challenges:0,solved:0,files:0,bytes:0},has_token:true,sync_running:false}
      case 'models-info':{const app=()=>({interface:null,model:null,saved_ms:null,last_check:null,last_backup:null,status:{state:'unconfigured',label:'未配置'}});return {schema:'models-v2',interfaces:[],apps:{swarm:app(),btfly:app(),console:app()},files:{swarm_env:{path:'C:\\Mock\\.env',exists:false,has_model_config:false,placeholder:false},btfly_env:{path:'C:\\Mock\\btfly.env',exists:false,has_model_config:false,placeholder:false}},assignments:null}}
      case 'harness-status':return {ok:true,model:{configured:false,interface:null,model:null,verified:false},sessions:0,skills:0,experiences:0,automation:null}
      case 'harness-session-list':return {ok:true,sessions:[]}
      case 'skill-list':return {ok:true,skills:[]}
      case 'experience-list':return {ok:true,experiences:[]}
      case 'experience-search':return {ok:true,items:[]}
      case 'automation-get':return {ok:true,automation:{auto_handoff_btfly:false,tick_seconds:20,max_steps:6,swarm_msg_port:9400,updated_ms:now}}
      case 'automation-status':return {ok:true,at_ms:now,tick_seconds:20,rules:[]}
      case 'settings-list':return {ok:true,settings:{groups:[]}}
      case 'bridge-list':case 'bridge-events':return []
      case 'bridge-config':return {enabled:false,port:0,clients:[]}
      case 'inbox':case 'search-logs':case 'log-page':return {items:[],page:0,pages:1,total:0}
      case 'env-report':return {state:'missing',exists:false,label:'尚未检查',issues:[],summary:{pass:0,warn:0,fail:0}}
      case 'runtime-status':return {checked_ms:now,install_root:'C:\\Mock',install_version:'0.1.0',layout:'installed',components:[]}
      case 'preflight':return {inbox_total:0,inbox_pending:0,workspace_id:'W-MOCK',write_ok:true,index_ok:true,checked_ms:now,available_bytes:123456789,staging:0,records:0,tasks:2,issues:[],scope:'mock'}
      case 'storage-info':return {data_root:'C:\\Mock',install_root:'C:\\Mock',base_root:'C:\\Mock',redirected:false,default_workspace:'C:\\Mock 工作区',workspace:session.root,workspace_id:'W-MOCK',free_bytes:123456789,recordings_dir:'C:\\Mock\\recordings',exports_dir:'C:\\Mock\\exports',backups_dir:'C:\\Mock\\backups',custom:{recordings:false,exports:false,backups:false},
        backups:[
          {path:'C:\\Mock\\backups\\CCB-backup-100',name:'CCB-backup-100',bytes:1000,modified_ms:now-200000},
          {path:'C:\\Mock\\backups\\CCB-backup-200',name:'CCB-backup-200',bytes:2048,modified_ms:now-1000,sha256:'0123456789abcdef'.repeat(4)},
        ],cache_bytes:0,cache_files:0,migration:null}
      case 'contest-plan':case 'contest-plan-set':return {plan:null,history:[],clock:{start_ms:contest.started_ms,end_ms:null}}
      case 'recovery-summary':return {computed_ms:now,workspace_id:'W-MOCK',index_ok:true,last_record_ms:null,last_record_task:null,pending_staging:0,inbox_pending:0,tasks_total:2,tasks_without_material:1,verify_bad:0}
      case 'observe-state':return {ok:true,running:false,items:[]}
      case 'blood-list':return {entries:{},unknown:[]}
      case 'watch-status':return []
      case 'prepare-overview':return overview()
      case 'handoff-view':return {handoffs:[],prompt:'',config:{...contest.handoff_config},has_token:true,token_source:'platform'}
      case 'handoff-ready':return ready()
      case 'timeline':return {first_hash:null,items:[],revision:0,head:'h1'}
      case 'batch-tasks':{
        let rows=[];try{rows=JSON.parse(args[1]||'[]')}catch{}
        state.batchCalls.push(rows.map(r=>r&&r.task));
        if(state.batchCalls.length===1)return {created:['a1','a2'],existing:[],failed:[{row:4,task:'a3',reason:'模拟失败'}],total:3}
        return {created:['a3'],existing:[],failed:[],total:1}
      }
      case 'batch-attach-dir':{
        let p={};try{p=JSON.parse(args[1]||'{}')}catch{}
        state.attachCalls.push(p.dir||'')
        state.attachRun+=1
        return state.attachRun===1?attachOut1:attachOut2
      }
      default:return {ok:true}
    }
  }
  window.__TAURI_INTERNALS__={
    invoke:async(cmd,payload)=>{
      if(cmd==='archive')return handleArchive(payload.op,payload.args||[])
      if(cmd==='recording_panel')return {state:'idle'}
      if(cmd==='recorder')return {busy:false,screens:[],last:null}
      if(cmd==='plugin:event|listen')return 1
      if(cmd==='plugin:event|unlisten')return null
      return null
    },
    transformCallback:()=>1,unregisterCallback:()=>{},
    metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}},
  }
  window.isTauri=true
}

async function main(){
  assert.ok(fs.existsSync(path.join(dist,'index.html')),'缺少 ui/dist/index.html，请先在 ui/ 运行 npm run build')
  fs.mkdirSync(out,{recursive:true})
  const {chromium}=loadPlaywright()
  const {server,url}=await startServer()
  const browser=await chromium.launch({headless:true,executablePath:chromePath(),args:['--force-device-scale-factor=1']})
  const context=await browser.newContext({viewport:{width:1440,height:960}})
  const page=await context.newPage()
  page.setDefaultTimeout(10000)
  const pageErrors=[],consoleErrors=[]
  page.on('pageerror',e=>pageErrors.push(e.message))
  page.on('console',m=>{if(m.type()==='error'&&!/Failed to load resource|favicon/.test(m.text()))consoleErrors.push(m.text())})
  await page.addInitScript(mockTauri)
  let passed=0
  const ok=(cond,msg)=>{assert.ok(cond,msg);passed+=1;console.log('  ✓ '+msg)}
  const shot=name=>page.screenshot({path:path.join(out,name)})
  try{
    await page.goto(url,{waitUntil:'domcontentloaded'})
    await page.locator('main h1').waitFor({timeout:15000})
    await page.waitForFunction(()=>document.querySelectorAll('aside nav button').length===9)

    console.log('\nC21 批量导入结果：冲突/跳过/重复/实际登记 + 批次差异 + 只重试失败行')
    await page.locator('aside nav button',{hasText:'题目档案'}).first().click()
    await page.locator('main h1',{hasText:'题目档案'}).waitFor()
    await page.getByRole('button',{name:'批量登记',exact:true}).first().click()
    const dialog=page.locator('dialog[open]').filter({hasText:'批量登记题目'})
    await dialog.waitFor()
    const csv=['题号,分类,题名','a1,web,甲','a2,web,乙','a1,web,重复','a3,web,丙','Bad ID,web,非法'].join('\n')
    await page.getByLabel('批量登记内容').fill(csv)
    await dialog.getByText('解析 5 行（CSV），可登记 4 行，非法 1 行。').waitFor()
    const previewText=await dialog.locator('.batchpreview').innerText()
    ok(previewText.includes('同批重复题号 1 行')&&previewText.includes('第 3 行 · a1'),'预览列出同批重复题号（第 3 行 · a1）：'+previewText.replace(/\s+/g,' ').slice(0,120))
    await dialog.getByRole('button',{name:'开始登记',exact:true}).click()
    await dialog.getByText('登记结果：共 3 行，新建 2，已存在 0，失败 1。').waitFor()
    const resultText=await dialog.locator('.batchresult').innerText()
    ok(resultText.includes('本批汇总：实际登记 2 · 冲突/已存在 0 · 跳过（同批重复） 1 · 失败 1'),'汇总行同时显示实际登记/冲突/跳过/失败：'+resultText.replace(/\s+/g,' ').slice(0,140))
    ok(/跳过（skipped · 同批重复）\s*1\s+第 3 行 · a1/.test(resultText),'结果表显示跳过（同批重复）行与题号：'+resultText.replace(/\s+/g,' ').slice(0,200))
    ok(resultText.includes('批次差异（本窗口内 1 批）')&&/第 1 批\s+首次登记\s+5\s+2\s+0\s+1\s+1/.test(resultText),'批次差异表显示第 1 批：提交 5/新建 2/已存在 0/跳过 1/失败 1')
    const calls1=await page.evaluate(()=>window.__mock.batchCalls)
    ok(calls1.length===1&&calls1[0].length===5,'首次提交发送全部 5 行')
    const retry= dialog.getByRole('button',{name:'重试失败行（1）',exact:true})
    ok(await retry.isVisible(),'存在「重试失败行（1）」按钮')
    await retry.click()
    await dialog.getByText('登记结果：共 1 行，新建 1，已存在 0，失败 0。').waitFor()
    const calls2=await page.evaluate(()=>window.__mock.batchCalls)
    ok(calls2.length===2&&calls2[1].length===1&&calls2[1][0]==='a3','重试只发送失败行（仅 a3 一行）：'+JSON.stringify(calls2))
    const after=await dialog.locator('.batchresult').innerText()
    ok(after.includes('批次差异（本窗口内 2 批）')&&/第 2 批\s+重试失败行\s+1\s+1\s+0\s+0\s+0/.test(after),'重试后批次差异表记录第 2 批（重试失败行 1/新建 1）')
    ok(await dialog.getByRole('button',{name:/重试失败行/}).count()===0,'重试成功后不再显示重试失败行按钮')
    await shot('c21-batch-retry.png')
    await dialog.getByRole('button',{name:'完成',exact:true}).click()
    await dialog.waitFor({state:'detached'})

    // 附件目录导入：冲突/跳过/重复/实际登记 + 修订历史 + 批次差异 + 重试
    await page.getByRole('button',{name:'批量登记',exact:true}).first().click()
    const attachDialog=page.locator('dialog[open]').filter({hasText:'批量登记题目'})
    await attachDialog.waitFor()
    await attachDialog.getByLabel('附件目录路径').fill('D:\\附件目录')
    await attachDialog.getByRole('button',{name:'导入附件目录',exact:true}).click()
    await attachDialog.getByText('导入结果：共 3 个文件，入档 1，重复 0，进收件箱 1，跳过 1。').waitFor()
    const attach1=await attachDialog.locator('.attachresult').innerText()
    ok(/跳过（skipped）\s*1\s+zero\.bin · 空文件已跳过/.test(attach1),'附件结果在一处显示跳过（skipped）明细：'+attach1.replace(/\s+/g,' ').slice(0,220))
    ok(attach1.includes('本次修订历史：a1 → 新增 r1（a1_题面.pdf）'),'附件结果显示本次新增修订（a1 → r1）')
    ok(attach1.includes('导入批次差异（本窗口内 1 批）')&&/第 1 批\s+3\s+1\s+0\s+1\s+1/.test(attach1),'附件导入批次差异表记录第 1 批')
    const retryAttach=attachDialog.getByRole('button',{name:/重试跳过文件/})
    ok(await retryAttach.isVisible(),'存在「重试跳过文件（重新扫描目录）」按钮')
    await retryAttach.click()
    await attachDialog.getByText('导入结果：共 3 个文件，入档 0，重复 1，进收件箱 1，跳过 1。').waitFor()
    const attach2=await attachDialog.locator('.attachresult').innerText()
    ok(/重复（duplicates）\s*1\s+a1_题面\.pdf → a1/.test(attach2)&&/跳过（skipped）\s*1\s+zero\.bin/.test(attach2),'重跑显示重复与仍跳过明细')
    ok(attach2.includes('导入批次差异（本窗口内 2 批）')&&/第 2 批\s+3\s+0\s+1\s+1\s+1/.test(attach2),'重跑后附件批次差异表记录第 2 批（入档 0/重复 1/收件箱 1/跳过 1）')
    await shot('c21-attach-history.png')
    await attachDialog.getByRole('button',{name:'取消',exact:true}).click()
    await attachDialog.waitFor({state:'detached'})

    console.log('\nC31 全场副本缺项 / C32 WP 分层（赛事准备台）')
    await page.locator('aside nav button',{hasText:'比赛工具'}).first().click()
    await page.locator('main h1',{hasText:'比赛工具'}).waitFor()
    await page.locator('[data-testid=page-tabs] [role=tab]',{hasText:'赛事准备台'}).first().click()
    const panel=page.locator('section[aria-label="赛事准备台"]')
    await panel.waitFor()
    const copySec=panel.locator('section[aria-label="全场副本缺项"]')
    await copySec.waitFor()
    await copySec.getByText('可导出（2 题）').waitFor()
    ok((await copySec.innerText()).includes('1 / 2 题'),'分别显示「可导出（2 题）」与「证据齐全 1 / 2 题」')
    const copyDetails=copySec.locator('[data-testid=contest-copy-missing]')
    ok(await copyDetails.evaluate(el=>!el.open),'具体缺项默认收起（可展开）')
    await copyDetails.locator('summary').first().click()
    await copyDetails.getByText('示例题一 · 缺项题').first().waitFor()
    const t1Detail=copyDetails.locator('.dlv-task').filter({hasText:'示例题一 · 缺项题'})
    await t1Detail.locator('summary').click()
    const t1Text=await t1Detail.innerText()
    ok(t1Text.includes('缺截图')&&t1Text.includes('缺回执')&&t1Text.includes('缺录像索引/视频'),'缺项展开为具体类别（缺截图/缺回执/缺录像索引/视频）：'+t1Text.replace(/\s+/g,' ').slice(0,160))
    ok(t1Text.includes('日志未关联')&&t1Text.includes('缺队员正式稿（仅底稿）'),'提醒列出日志未关联与缺队员正式稿（仅底稿）')
    const t2Detail=copyDetails.locator('.dlv-task').filter({hasText:'示例题二 · 齐全题'})
    ok((await t2Detail.locator('summary').innerText()).includes('证据齐全'),'齐全题标为「证据齐全」')
    const wpSec=panel.locator('section[aria-label="WP 分层检查"]')
    await wpSec.waitFor()
    const wpText=await wpSec.innerText()
    ok(wpText.includes('可用 1 · 待核 1'),'WP 底稿计数：可用 1 · 待核 1（实际：'+wpText.replace(/\s+/g,' ').slice(0,120)+'）')
    ok(wpText.includes('有 1 题 · 无 1 题'),'WP 队员正式稿计数：有 1 题 · 无 1 题')
    ok(wpText.includes('已核验稿')&&/无数据/.test(wpText)&&!/(已核验稿[^\n]*\d+\s*题)/.test(wpText),'已核验稿显示无数据（不伪造计数）')
    ok(wpText.includes('不覆盖手写稿')&&wpText.includes('分层明细（有正式稿 1 题 · 底稿待核 1 题）'),'WP 分层包含不覆盖手写稿说明与分层明细（有正式稿 1 题 · 底稿待核 1 题）')
    await shot('c31-c32-prepare.png')

    console.log('\nC33 赛后队内交付清单（题目详情 → 交接区块）')
    await page.locator('aside nav button',{hasText:'题目档案'}).first().click()
    await page.locator('main h1',{hasText:'题目档案'}).waitFor()
    const allTab=page.locator('main [role=tab]',{hasText:'全部题目'}).first()
    if(await allTab.count())await allTab.click()
    await page.locator('.item').filter({hasText:'示例题一 · 缺项题'}).first().click()
    await page.locator('.drawer').waitFor()
    const pane=page.locator('.drawer .handoff')
    await pane.waitFor()
    const delivery=pane.locator('[data-testid=handoff-delivery]')
    await delivery.waitFor()
    const dSummary=(await delivery.locator('summary').innerText()).trim()
    ok(dSummary.includes('赛后队内交付清单')&&dSummary.includes('已具备 1 / 7 项'),'交付清单摘要显示已具备 1 / 7 项：'+dSummary)
    await delivery.locator('summary').click()
    const row=k=>delivery.locator(`li[data-key="${k}"]`)
    ok((await row('attachment').getAttribute('data-state'))==='ok'&&(await row('attachment').innerText()).includes('已登记 1 项'),'题面/附件：来自 origins 计数，已具备 1 项')
    ok((await row('records').getAttribute('data-state'))==='missing','记录：无记录时标为缺失')
    ok((await row('logs').getAttribute('data-state'))==='missing'&&(await row('logs').innerText()).includes('尚未关联本地日志'),'日志：runs=0 标为缺失')
    ok((await row('receipt').getAttribute('data-state'))==='missing','回执：无回执记录标为缺失')
    ok((await row('wp').getAttribute('data-state'))==='missing'&&(await row('wp').innerText()).includes('仅底稿（底稿可用），缺队员正式稿'),'WP：仅底稿标为缺失并引用真实标签')
    ok((await row('video').getAttribute('data-state'))==='missing','录像引用：未登记录像索引标为缺失')
    ok((await row('unassigned').getAttribute('data-state'))==='missing'&&(await row('unassigned').innerText()).includes('未登记类别：06-截图、07-回执、08-录像索引'),'未归属资料：列出真实未登记类别')
    await shot('c33-delivery.png')

    console.log('\nC32 WP 分层（选择性导出 / 导出摘要）')
    await page.locator('.drawer').getByRole('button',{name:'选择性导出',exact:true}).click()
    const review=page.locator('dialog[open] .reviewset')
    await review.waitFor()
    const wpline=await review.locator('[data-testid=review-wp-layers]').innerText()
    ok(wpline.includes('底稿 可用')&&wpline.includes('队员正式稿 无')&&wpline.includes('已核验稿 无数据'),'导出摘要区分底稿/队员正式稿/已核验稿：'+wpline)
    await page.locator('dialog[open] [aria-label="关闭"]').first().click()
    await page.locator('dialog[open]').waitFor({state:'detached'})
    await page.getByRole('button',{name:'关闭详情',exact:true}).click()
    await page.locator('.drawer').waitFor({state:'detached'})

    console.log('\nC34 最近备份摘要 / 核验状态 / 恢复提示（设置 → 本机工作区与存储）')
    await page.locator('aside nav button',{hasText:'设置'}).first().click()
    await page.locator('main h1',{hasText:'设置'}).waitFor()
    const latest=page.locator('[data-testid=storage-latest-backup]')
    await latest.waitFor()
    const lb=await latest.innerText()
    ok(lb.includes('最近备份：CCB-backup-200'),'最近备份取最新（CCB-backup-200，而非列表首项旧备份）')
    ok(/备份时间：\d{4}/.test(lb)&&lb.includes('大小：2.0 KiB（2,048 字节）'),'显示最近备份时间与大小（2.0 KiB / 2,048 字节）')
    ok(lb.includes('摘要（SHA-256）：0123456789abcdef')&&lb.includes('0123456789abcdef'.repeat(4)),'展示存储信息提供的目录摘要（不臆造）')
    ok(lb.includes('核验状态：已提供摘要')&&lb.includes('核验整库备份'),'显示核验状态与核验入口提示')
    ok(lb.includes('恢复到新目录')&&lb.includes('不会自动清理原片、录像或旧备份'),'显示恢复入口提示与不自动清理原片说明')
    ok(lb.includes('共 2 个备份目录 · 合计 3.0 KiB'),'显示备份数量与合计大小')
    await shot('c34-backup-summary.png')

    ok(pageErrors.length===0,'无 pageerror'+(pageErrors.length?'：'+pageErrors.join(' | '):''))
    ok(consoleErrors.length===0,'无 console.error'+(consoleErrors.length?'：'+consoleErrors.join(' | '):''))
  }finally{
    await browser.close()
    await new Promise(r=>server.close(r))
  }
  console.log(`\n批次 C 检查通过：${passed} 项；截图输出：${out}`)
}
main().catch(e=>{console.error('\n批次 C 检查失败：',e&&e.stack||e);process.exit(1)})
