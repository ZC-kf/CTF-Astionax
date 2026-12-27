// V-P1-19：赛事准备台表单收敛 / 高级设置折叠独立验收。
// 用法：NODE_PATH=<playwright-core 所在 node_modules> PW_CORE=<playwright-core 目录> node tools/check_prepare_form.cjs
// 不依赖真实归档后台：页面加载前注入 window.__TAURI_INTERNALS__ 模拟 archive 命令，验证真实构建产物 ui/dist。
const fs=require('node:fs'),path=require('node:path'),http=require('node:http'),assert=require('node:assert/strict')

const root=path.resolve(__dirname,'..'),dist=path.join(root,'ui','dist'),out=path.join(root,'target','ui-prepare-qa')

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
    for(const d of dirs){
      const exe=path.join(base,d,'chrome-win64','chrome.exe')
      if(fs.existsSync(exe))return exe
    }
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

// 注入到页面的 Tauri 模拟层（在页面脚本前执行）。scenario = 'contest' | 'nocontest'
function mockTauri(scenario){
  const now=Date.now()
  const session={instance:'inst-mock',root:'C:\\Mock 工作区',workspace_id:'W-MOCK',pid:4242}
  const state={contestId:scenario==='contest'?'C1':null,name:scenario==='contest'?'2026 测试赛':'',platform:false}
  const contest=scenario==='contest'?{id:'C1',name:'2026 测试赛',created_ms:now-7200000,event_revision:1,started_ms:now-3600000,
    equipment:[],wallets:[],handoff_config:{bridge:'',platform:'',auto:false,event_revision:0}}:null
  const contests=contest?[contest]:[]
  const handoffDir=id=>'C:\\Mock 工作区\\02-Control\\handoff\\'+id
  const overview=()=>{
    const cid=state.contestId||'C1',dir=handoffDir(cid),ok=state.platform
    return {
      ok:true,contest:cid,name:state.name||'2026 测试赛',generated_ms:Date.now(),
      status:ok?'ready':'needs_attention',ready:ok,issue_count:ok?0:1,
      fields:{
        contest:{label:'赛事编号',value:cid,state:'ok',auto:true},
        name:{label:'赛事名称',value:state.name||'2026 测试赛',state:'ok',required:true},
        start:{label:'开始时间',value_ms:now-3600000,state:'ok'},
        platform:ok
          ?{label:'平台',state:'ok',configured:true,kind:'ctfd',kind_label:'CTFd',base_url:'http://127.0.0.1:8099',token_saved:true,token_label:'已保存（不回显）',gate_status:'ok',gate_label:'已连通',gate_message:'',gate_checked_ms:Date.now(),paused:false,auto_sync:true,last_sync_ms:Date.now(),summary:'已连通'}
          :{label:'平台',state:'warn',configured:false,kind:'ctfd',kind_label:'未配置（待绑定）',base_url:'',contest_key:'',token_saved:false,token_state:'missing',token_label:'未保存',gate_status:'unconfigured',gate_label:'待自检',gate_message:'',gate_checked_ms:null,paused:false,auto_sync:false,last_sync_ms:null,summary:'未配置'},
        model:{label:'模型',state:'warn',configured:false,interfaces:0,interfaces_with_key:0,key_saved:false,vendors:[],apps_bound:0,apps:{},summary:'未配置'},
        handoff:{label:'交接目录',state:'ok',configured:true,customized:false,path:dir,bridge:dir,default_bridge:dir,exists:true,inbox:true,outbox:true,auto:false,platform:'',summary:'已就绪'},
      },
      dirs:{handoff:dir,inbox:dir+'\\inbox',outbox:dir+'\\outbox',handoff_root:'C:\\Mock 工作区\\02-Control\\handoff',data_root:'C:\\Mock 工作区',customized:false},
      issues:ok?[]:[{id:'platform-unconfigured',severity:'warn',title:'平台未绑定',why:'尚未绑定平台，自动同步与提交保持暂停。',action:'go-platform',action_label:'去平台绑定'}],
    }
  }
  const mock={ops:[],platformSaves:[],platformChecks:0,scaffoldCalls:0,creates:[]}
  window.__mock=mock
  const snap=()=>({timeline:{first_hash:null,items:[],revision:0,head:'h'},watchers:[],contests,tasks:[],workspace_id:'W-MOCK',as_of_ms:Date.now()})
  const usage={contest:'C1',budgets:[],breakdown:[],tasks:{},conflicts:[],requests:0,tokens:0,actual_micros:{},estimated_micros:{},unknown_cost:0,unstructured:0,rates:[]}
  async function handleArchive(op,args){
    args=args||[]
    mock.ops.push(op)
    switch(op){
      case 'boot':return {state:'opened',session,workspace:session.root,created:false,external:false,last_contest:state.contestId,notices:[]}
      case 'snapshot':return snap()
      case 'usage-summary':return usage
      case 'ping':return session
      case 'prefs-last-contest':return {ok:true}
      case 'control-status':return {ok:true,at_ms:Date.now(),systems:{console:{running:true,pid:4242,workspace:session.root},platform:{configured:false,auto_sync:false,last_sync_ms:null,last_error:null,swarm_direct:false},swarm:{running:false,processes:[],state:'stopped'},btfly:{daemon:false,desktop:false,running:false,tasks:{total:0,running:0,paused:0,done:0},state:'stopped'}},actions:[],notes:[]}
      case 'platform-info':return {ok:true,config:null,last_run:null,tasks:[],counts:{challenges:0,solved:0,files:0,bytes:0},has_token:false,sync_running:false}
      case 'models-info':{const app=()=>({interface:null,model:null,saved_ms:null,last_check:null,last_backup:null,status:{state:'unconfigured',label:'未配置'}});return {schema:'models-v2',interfaces:[],apps:{swarm:app(),btfly:app(),console:app()},files:{swarm_env:{path:'C:\\Mock\\.env',exists:false,has_model_config:false,placeholder:false},btfly_env:{path:'C:\\Mock\\btfly.env',exists:false,has_model_config:false,placeholder:false}},assignments:null}}
      case 'harness-status':return {ok:true,model:{configured:false,interface:null,model:null,verified:false},sessions:0,skills:0,experiences:0,automation:null}
      case 'harness-session-list':return {ok:true,sessions:[]}
      case 'skill-list':return {ok:true,skills:[]}
      case 'experience-list':return {ok:true,experiences:[]}
      case 'experience-search':return {ok:true,items:[]}
      case 'automation-get':return {ok:true,automation:{auto_handoff_btfly:false,tick_seconds:20,max_steps:6,swarm_msg_port:9400,updated_ms:now}}
      case 'settings-list':return {ok:true,settings:{groups:[]}}
      case 'bridge-list':case 'bridge-events':return []
      case 'bridge-config':return {enabled:false,port:0,clients:[]}
      case 'inbox':case 'search-logs':case 'log-page':return {items:[],page:0,pages:1,total:0}
      case 'env-report':return {state:'missing',exists:false,label:'尚未检查',issues:[],summary:{pass:0,warn:0,fail:0}}
      case 'runtime-status':return {checked_ms:now,install_root:'C:\\Mock',install_version:'0.1.0',layout:'installed',components:[]}
      case 'preflight':return {inbox_total:0,inbox_pending:0,workspace_id:'W-MOCK',write_ok:true,index_ok:true,checked_ms:now,available_bytes:123456789,staging:0,records:0,tasks:0,issues:[],scope:'mock'}
      case 'storage-info':return {data_root:'C:\\Mock',install_root:'C:\\Mock',base_root:'C:\\Mock',redirected:false,default_workspace:'C:\\Mock 工作区',workspace:session.root,workspace_id:'W-MOCK',free_bytes:123456789,recordings_dir:'C:\\Mock\\recordings',exports_dir:'C:\\Mock\\exports',backups_dir:'C:\\Mock\\backups',custom:{recordings:false,exports:false,backups:false},backups:[],cache_bytes:0,cache_files:0,migration:null}
      case 'contest-plan':case 'contest-plan-set':return {plan:null,history:[],clock:{start_ms:now-3600000,end_ms:null}}
      case 'recovery-summary':return {computed_ms:now,workspace_id:'W-MOCK',index_ok:true,last_record_ms:null,last_record_task:null,pending_staging:0,inbox_pending:0,tasks_total:0,tasks_without_material:0,verify_bad:0}
      case 'observe-state':return {ok:true,running:false,items:[]}
      case 'prepare-overview':return overview()
      case 'prepare-scaffold':
        mock.scaffoldCalls+=1
        return {ok:true,contest:state.contestId,scaffold:{handoff_dir:handoffDir(state.contestId||'C1'),default_handoff_dir:handoffDir(state.contestId||'C1'),customized:false,dir_ok:true,dir_error:null,created:['inbox','outbox'],config_written:false,config_revision:null,config_note:'交接目录已就绪'},overview:overview()}
      case 'platform-save':{
        let p={};try{p=JSON.parse(args[0]||'{}')}catch{}
        mock.platformSaves.push(p)
        state.platform=true
        return {ok:true,warnings:[]}
      }
      case 'platform-check':
        mock.platformChecks+=1
        return {ok:true,status:'ok',message:'连通性自检通过'}
      case 'prepare-contest-create':{
        const name=String(args[0]||''),started=Number(args[1]||0)
        mock.creates.push({name,started})
        const cid='C2'
        state.contestId=cid;state.name=name;state.platform=false
        if(!contests.some(c=>c.id===cid))contests.push({id:cid,name,created_ms:now,event_revision:1,started_ms:started||now,equipment:[],wallets:[],handoff_config:{bridge:'',platform:'',auto:false,event_revision:0}})
        return {ok:true,contest:cid,name,started_ms:started,scaffold:{handoff_dir:handoffDir(cid),default_handoff_dir:handoffDir(cid),customized:false,dir_ok:true,dir_error:null,created:['inbox','outbox'],config_written:true,config_revision:1,config_note:'已写入默认交接配置'},overview:overview()}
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
    transformCallback:()=>1,
    unregisterCallback:()=>{},
    metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}},
  }
  window.isTauri=true
}

// 用 Playwright 的 :visible 判定真实可交互可见性（Chromium 对 <details> 收起内容用 content-visibility 隐藏，
// getBoundingClientRect 仍可能返回非零布局框，不能作为可见判据）。
const countVisibleControls=page=>page.locator('section[aria-label="赛事准备台"] input:visible, section[aria-label="赛事准备台"] select:visible, section[aria-label="赛事准备台"] textarea:visible').count()
const visibleControlIds=page=>page.locator('section[aria-label="赛事准备台"] input:visible, section[aria-label="赛事准备台"] select:visible, section[aria-label="赛事准备台"] textarea:visible').evaluateAll(els=>els.map(el=>el.tagName.toLowerCase()+(el.id?'#'+el.id:'')).join(', ')||'无')

async function contestScenario(browser,url){
  console.log('\n1. 已选赛事：首屏收敛 + 高级设置默认收起')
  const context=await browser.newContext({viewport:{width:1586,height:992}})
  const page=await context.newPage()
  page.setDefaultTimeout(8000)
  const pageErrors=[],consoleErrors=[]
  page.on('pageerror',e=>{pageErrors.push(e.message);console.log('  ! pageerror: '+e.message)})
  page.on('console',m=>{if(m.type()==='error'){const t=m.text();if(!/Failed to load resource|favicon/.test(t)){consoleErrors.push(t);console.log('  ! console.error: '+t)}}})
  await page.addInitScript(mockTauri,'contest')
  let passed=0
  const ok=(cond,msg)=>{assert.ok(cond,msg);passed+=1;console.log('  ✓ '+msg)}

  await page.goto(url,{waitUntil:'domcontentloaded'})
  await page.locator('main h1').waitFor({timeout:15000})
  await page.waitForFunction(()=>document.querySelectorAll('aside nav button').length===9)

  await page.locator('aside nav button',{hasText:'比赛工具'}).first().click()
  await page.locator('main h1',{hasText:'比赛工具'}).waitFor()
  await page.locator('[data-testid=page-tabs] [role=tab]',{hasText:'赛事准备台'}).first().click()
  const panel=page.locator('section[aria-label="赛事准备台"]')
  await panel.waitFor()
  await panel.locator('h2',{hasText:'赛事准备台'}).waitFor()
  ok(true,'工具页 → 赛事准备台可渲染')
  ok(await panel.getByText('赛事信息',{exact:true}).isVisible(),'首屏保留核心卡片：赛事信息')
  ok(await panel.getByText('平台连接',{exact:true}).isVisible()&&await panel.getByText('模型接入',{exact:true}).isVisible(),'首屏保留核心卡片：平台连接 / 模型接入')
  ok(await panel.locator('button',{hasText:'一键准备'}).first().isVisible(),'首屏保留主按钮「一键准备」')

  const firstCount=await countVisibleControls(page)
  console.log('    · 首屏可见 input/select/textarea 数量 = '+firstCount+'（'+await visibleControlIds(page)+'）')
  ok(firstCount>=0&&firstCount<=4,'首屏可见 input/select/textarea 收敛到 ≤4（实际 '+firstCount+'）')

  const adv=panel.locator('details.prep-adv')
  ok(await adv.count()===1,'存在「高级设置」折叠区（details.prep-adv）')
  ok(await adv.evaluate(el=>!el.open),'「高级设置」默认收起')
  ok((await adv.locator('summary').innerText()).includes('高级设置'),'折叠入口 summary 文案含「高级设置」')
  ok(await page.locator('[data-testid=prep-adv-platform]').isVisible()===false,'高级内平台手动绑定区域默认不可见')
  ok(await page.locator('#prep-platform-link').count()===1&&await page.locator('#prep-platform-token').count()===1,'原平台手工表单仍在 DOM（折叠未删除）')
  ok(await page.locator('#prep-platform-link').isVisible()===false&&await page.locator('#prep-platform-token').isVisible()===false,'高级内原输入框不占首屏')
  await page.screenshot({path:path.join(out,'01-prepare-first-screen.png')})

  console.log('\n2. 高级设置展开 / 收起与旧控件交互')
  const openBtn=panel.locator('button',{hasText:'填写平台地址与凭据'})
  ok(await openBtn.count()===1&&await openBtn.isVisible(),'首屏平台卡保留「填写平台地址与凭据」入口')
  await openBtn.click()
  await page.waitForFunction(()=>document.querySelector('details.prep-adv')?.open===true)
  ok(await page.locator('#prep-platform-link').isVisible(),'首屏入口可展开高级设置并看到原输入框')

  await adv.locator('summary').click()
  await page.waitForFunction(()=>!document.querySelector('details.prep-adv')?.open)
  ok(await page.locator('#prep-platform-link').isVisible()===false,'点击 summary 可再次收起，高级内控件回到不可见')

  await adv.locator('summary').click()
  await page.waitForFunction(()=>document.querySelector('details.prep-adv')?.open===true)
  ok(await page.locator('#prep-platform-link').isVisible()&&await page.locator('#prep-platform-token').isVisible(),'点击「高级设置」summary 展开后原手工输入框可见')
  ok(await page.locator('[data-testid=prep-adv-handoff]').isVisible(),'展开后交接目录详情与重建区域可见')
  ok(await page.locator('[data-testid=prep-adv-manual]').isVisible(),'展开后手动登记入口可见')
  ok(await panel.locator('button',{hasText:'创建交接目录'}).count()===1,'原「创建交接目录」按钮保留在高级区')
  await page.locator('[data-testid=prep-adv-platform]').scrollIntoViewIfNeeded()
  await page.screenshot({path:path.join(out,'02-prepare-advanced-open.png')})

  await page.setViewportSize({width:900,height:800})
  const overflow=await page.evaluate(()=>{
    const bad=[]
    const check=(name,el)=>{if(el&&el.scrollWidth>el.clientWidth+1)bad.push(name+'('+el.scrollWidth+'>'+el.clientWidth+')')}
    check('body',document.body);check('main',document.querySelector('main'));check('prep-panel',document.querySelector('section[aria-label="赛事准备台"]'))
    return bad
  })
  ok(overflow.length===0,'900px 窄窗口（高级设置展开）无横向溢出'+(overflow.length?'：'+overflow.join(', '):''))
  await page.screenshot({path:path.join(out,'04-prepare-900.png')})
  await page.setViewportSize({width:1586,height:992})
  await page.locator('[data-testid=prep-adv-platform]').scrollIntoViewIfNeeded()

  await page.locator('#prep-platform-link').fill('http://127.0.0.1:8099')
  ok((await page.locator('#prep-platform-link').inputValue())==='http://127.0.0.1:8099','原平台地址输入框可交互')
  ok((await page.locator('#prep-platform-token').getAttribute('type'))==='password','原 Token 输入框仍为 password（只写不回显）')
  await page.locator('#prep-platform-token').fill('tok-mock-123')
  ok((await page.locator('#prep-platform-token').inputValue())==='tok-mock-123','原 Token 输入框可交互')

  const saveBtn=page.locator('[data-testid=prep-adv-platform] button',{hasText:'保存并自检'})
  ok(await saveBtn.isVisible(),'展开后原「保存并自检」按钮可见')
  await saveBtn.click()
  await page.waitForFunction(()=>window.__mock.platformSaves.length===1)
  const saved=await page.evaluate(()=>window.__mock.platformSaves[0])
  ok(saved.contest==='C1'&&saved.kind==='ctfd'&&saved.base_url==='http://127.0.0.1:8099'&&saved.token==='tok-mock-123','原保存事件仍工作：platform-save 收到 contest/kind/base_url/token')
  await page.locator('.plat-msg.ok').waitFor()
  ok((await page.locator('.plat-msg.ok').innerText()).includes('平台配置已保存'),'保存后显示「平台配置已保存」提示')

  console.log('\n3. 主流程能力保留与运行错误')
  const prepBtn=panel.locator('button',{hasText:'一键准备'}).first()
  ok(await prepBtn.isVisible(),'「一键准备」主按钮仍在首屏')
  await prepBtn.click()
  await page.waitForFunction(()=>window.__mock.scaffoldCalls===1)
  ok(true,'「一键准备」仍调用 prepare-scaffold（交接目录能力保留）')
  ok(pageErrors.length===0,'无 pageerror'+(pageErrors.length?'：'+pageErrors.join(' | '):''))
  ok(consoleErrors.length===0,'无 console.error'+(consoleErrors.length?'：'+consoleErrors.join(' | '):''))
  await context.close()
  return passed
}

async function noContestScenario(browser,url){
  console.log('\n4. 未选赛事：新建赛事核心表单仍 ≤4 且原 id 保留')
  const context=await browser.newContext({viewport:{width:1586,height:992}})
  const page=await context.newPage()
  page.setDefaultTimeout(8000)
  const pageErrors=[]
  page.on('pageerror',e=>{pageErrors.push(e.message);console.log('  ! pageerror: '+e.message)})
  await page.addInitScript(mockTauri,'nocontest')
  let passed=0
  const ok=(cond,msg)=>{assert.ok(cond,msg);passed+=1;console.log('  ✓ '+msg)}

  await page.goto(url,{waitUntil:'domcontentloaded'})
  await page.locator('main h1').waitFor({timeout:15000})
  await page.waitForFunction(()=>document.querySelectorAll('aside nav button').length===9)
  await page.locator('aside nav button',{hasText:'比赛工具'}).first().click()
  const panel=page.locator('section[aria-label="赛事准备台"]')
  await panel.waitFor()
  await panel.locator('h2',{hasText:'赛事准备台'}).waitFor()
  ok(true,'未选赛事时工具页 → 赛事准备台可渲染（新建赛事视图）')

  const count=await countVisibleControls(page)
  console.log('    · 无赛事首屏可见 input/select/textarea 数量 = '+count+'（'+await visibleControlIds(page)+'）')
  ok(count>0&&count<=4,'无赛事首屏可见 input/select/textarea 收敛到 ≤4（实际 '+count+'，仅赛事名称+开始时间）')
  ok(await page.locator('#prep-create-name').isVisible()&&await page.locator('#prep-create-start').isVisible(),'无赛事首屏保留核心字段：赛事名称 + 开始时间')
  ok(await page.locator('#prep-create-start').getAttribute('type')==='datetime-local'&&await panel.locator('button',{hasText:'创建并进入准备台'}).count()===1,'新建赛事原输入类型与主按钮保留')
  await page.locator('#prep-create-name').fill('准备台收敛杯')
  await page.locator('#prep-create-start').fill('2026-12-26T09:00')
  ok((await page.locator('#prep-create-name').inputValue())==='准备台收敛杯'&&(await page.locator('#prep-create-start').inputValue())==='2026-12-26T09:00','新建赛事输入可交互')
  await page.screenshot({path:path.join(out,'03-prepare-nocontest.png')})
  await panel.locator('button',{hasText:'创建并进入准备台'}).click()
  await page.waitForFunction(()=>window.__mock.creates.length===1)
  const created=await page.evaluate(()=>window.__mock.creates[0])
  ok(created.name==='准备台收敛杯'&&created.started===new Date('2026-12-26T09:00').getTime(),'原新建赛事事件仍工作：prepare-contest-create 收到名称与开始时间')
  await panel.getByText('准备台收敛杯').first().waitFor()
  ok((await panel.innerText()).includes('准备台收敛杯'),'创建后自动切入新赛事准备台（准备台收敛杯）')
  ok(pageErrors.length===0,'无赛事场景无 pageerror'+(pageErrors.length?'：'+pageErrors.join(' | '):''))
  await context.close()
  return passed
}

async function main(){
  assert.ok(fs.existsSync(path.join(dist,'index.html')),'缺少 ui/dist/index.html，请先在 ui/ 运行 npm run build')
  fs.mkdirSync(out,{recursive:true})
  const {chromium}=loadPlaywright()
  const {server,url}=await startServer()
  const browser=await chromium.launch({headless:true,executablePath:chromePath(),args:['--force-device-scale-factor=1']})
  let passed=0
  try{
    passed+=await contestScenario(browser,url)
    passed+=await noContestScenario(browser,url)
  }finally{
    await browser.close()
    server.close()
  }
  console.log(`\n赛事准备台表单收敛检查通过：${passed} 项；截图输出：${out}`)
}
main().catch(e=>{console.error('\n赛事准备台表单收敛检查失败：',e&&e.message||e);process.exit(1)})
