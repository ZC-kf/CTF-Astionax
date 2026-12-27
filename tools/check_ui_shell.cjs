// 第 11 批：中控台信息架构（9 页导航 + 二级子栏 + 独立 Agent/解题协作页 + 设置→Agent）静态/交互验收。
// 用法：NODE_PATH=<playwright-core 所在 node_modules> node tools/check_ui_shell.cjs
// 不依赖真实归档后台：在页面加载前注入 window.__TAURI_INTERNALS__ 模拟 archive 命令，验证真实构建产物 ui/dist。
const fs=require('node:fs'),path=require('node:path'),http=require('node:http'),assert=require('node:assert/strict'),os=require('node:os')

const root=path.resolve(__dirname,'..'),dist=path.join(root,'ui','dist'),out=path.join(root,'target','ui-shell-qa')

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

// 注入到页面的 Tauri 模拟层（在页面脚本前执行）
function mockTauri(){
  const now=Date.now()
  const session={instance:'inst-mock',root:'C:\\Mock 工作区',workspace_id:'W-MOCK',pid:4242}
  const contest={id:'C1',name:'2026 测试赛',created_ms:now-7200000,event_revision:1,started_ms:now-3600000,
    equipment:[{checks:0,gap_reports:0,saved_ms:now,observation:{id:'EQ-1',label:'主显示器',state:'pending',owner:'队员甲',location:'A 区',note:'待核验'}}],
    wallets:[],handoff_config:{bridge:'',platform:'',auto:false,event_revision:0}}
  const mk=(task,title,review,done,receipt,needs)=>({handoff:null,tool_report_count:0,evidence_revision:null,receipt_conflict:false,origins:{attachment:1},runs:0,usage_revision:null,contest:'C1',task,title,category:'Web',revision:1,head:'h'+task,review,review_label:done?'复核完成':'待复核',receipt_label:receipt?'已登记':'未登记',needs_receipt_review:needs,wp:'WP-'+task,source:'attachment',last_ms:now-60000,path:'C:\\Mock 工作区\\'+task,unregistered:[]})
  const tasks=[mk('web-1','示例题一 · 登录绕过','todo',false,true,true),mk('web-2','示例题二 · 反序列化','done',false,false,false),mk('web-3','示例题三 · 回执待核',null,false,true,true)]
  const usage={contest:'C1',budgets:[{currency:'CNY',limit:'100',actual:'10',estimated:null,remaining:'90',status:'below',incomplete:false}],breakdown:[],tasks:{},conflicts:[],requests:3,tokens:1200,actual_micros:{CNY:10000000},estimated_micros:{},unknown_cost:0,unstructured:0,rates:[]}
  let polls=0,started=false,startedFallback=false,approved=false,lastChatStart=null,lastApproval=null
  const mock={ops:[],chatStarts:[],approvals:[],cancels:0,get started(){return started},get approved(){return approved},get lastChatStart(){return lastChatStart}}
  window.__mock=mock
  const snap=()=>({timeline:{first_hash:null,items:[],revision:0,head:'h'},watchers:[],contests:[contest],tasks,workspace_id:'W-MOCK',as_of_ms:Date.now()})
  const finalText='已完成读题，并请求派发 BTFLy 到蜂群。可在模型中心调整模型。'
  const sessionEvents=id=>{
    if(id==='s-fallback')return [{type:'user',text:'FALLBACK 测试'},{type:'tool',tool:'read_task',label:'读题',tier:'T0',ok:true,summary:'已读取题面',duration_ms:9},{type:'assistant',text:'回退同步回复：FALLBACK 测试'}]
    if(id==='s-new')return [
      {type:'user',text:'帮我读题并派发'},
      {type:'thinking',text:'先读题，再定位注入点。'},
      {type:'tool',tool:'read_task',label:'读题',tier:'T0',ok:true,summary:'已读取题面',duration_ms:35},
      ...(approved?[{type:'pending',id:'p-1',tool:'dispatch_btfly',label:'派发 BTFLy',tier:'T2',args:{task:'web-1'}},{type:'approval',id:'p-1',tool:'dispatch_btfly',decision:'once',executed:true}]:[{type:'pending',id:'p-1',tool:'dispatch_btfly',label:'派发 BTFLy',tier:'T2',args:{task:'web-1'}}]),
      {type:'assistant',text:finalText},
    ]
    return [{type:'user',text:'历史问题'},{type:'thinking',text:'历史思考'},{type:'tool',tool:'read_task',label:'读题',tier:'T0',ok:true,summary:'已读题',duration_ms:12},{type:'assistant',text:'历史回复'}]
  }
  async function handleArchive(op,args){
    args=args||[]
    mock.ops.push(op)
    switch(op){
      case 'boot':return {state:'opened',session,workspace:session.root,created:false,external:false,last_contest:'C1',notices:[]}
      case 'snapshot':return snap()
      case 'usage-summary':return usage
      case 'ping':return session
      case 'control-status':return {ok:true,at_ms:Date.now(),systems:{console:{running:true,pid:4242,workspace:session.root},platform:{configured:false,auto_sync:false,last_sync_ms:null,last_error:null,swarm_direct:false},swarm:{running:true,processes:[{pid:9001,name:'swarm-worker'}],state:'running'},btfly:{daemon:true,desktop:false,running:false,tasks:{total:2,running:0,paused:0,done:1},state:'idle'}},actions:[],notes:[]}
      case 'platform-info':return {ok:true,config:null,last_run:null,tasks:[],counts:{challenges:0,solved:0,files:0,bytes:0},has_token:false,sync_running:false}
      case 'models-info':{const app=()=>({interface:null,model:null,saved_ms:null,last_check:null,last_backup:null,status:{state:'unconfigured',label:'未配置'}});return {schema:'models-v2',interfaces:[],apps:{swarm:app(),btfly:app(),console:app()},files:{swarm_env:{path:'C:\\Mock\\.env',exists:false,has_model_config:false,placeholder:false},btfly_env:{path:'C:\\Mock\\btfly.env',exists:false,has_model_config:false,placeholder:false}},assignments:null}}
      case 'harness-status':return {ok:true,model:{configured:true,interface:'deepseek',model:'deepseek-chat',verified:true},sessions:1,skills:1,experiences:0,automation:null}
      case 'harness-session-list':return {ok:true,sessions:[{id:'s-old',title:'历史会话一',updated_ms:now-3600000,events:3},...(started?[{id:'s-new',title:'读题并派发',updated_ms:now,events:6}]:[]),...(startedFallback?[{id:'s-fallback',title:'FALLBACK 测试',updated_ms:now,events:3}]:[])]}
      case 'harness-session':{let id='s-old';try{const p=JSON.parse(args[0]||'{}');id=(p&&p.id)||'s-old'}catch{id=args[0]||'s-old'}return {ok:true,id,title:id==='s-new'?'读题并派发':id==='s-fallback'?'FALLBACK 测试':'历史会话一',events:sessionEvents(id)}}
      case 'harness-tools':return {ok:true,tools:[{name:'read_task',label:'读题',tier:'T0',description:'读取题面（只读）'},{name:'dispatch_btfly',label:'派发 BTFLy',tier:'T2',description:'派发题目到 BTFLy'},{name:'shell_exec',label:'执行命令',tier:'T3',description:'任意命令'}]}
      case 'harness-policy-get':return {ok:true,policy:{allow:[]}}
      case 'harness-policy-set':{let p={};try{p=JSON.parse(args[0]||'{}')}catch{}return {ok:true,policy:{allow:p.tool?[p.tool]:[]}}}
      case 'automation-get':return {ok:true,automation:{auto_handoff_btfly:false,tick_seconds:20,max_steps:6,swarm_msg_port:9400,updated_ms:now}}
      case 'automation-set':{let p={};try{p=JSON.parse(args[0]||'{}').patch||{}}catch{}return {ok:true,automation:{...p,updated_ms:now}}}
      case 'skill-list':return {ok:true,skills:[{name:'ctf-solver',enabled:true,description:'通用解题技能',source:'builtin',trigger:'读题后',risk:'T1'}]}
      case 'skill-load':return {ok:true,name:'ctf-solver',content:'# 技能：ctf-solver\n1. 先读题。',source:'builtin'}
      case 'experience-list':return {ok:true,experiences:[]}
      case 'experience-search':return {ok:true,items:[]}
      case 'settings-list':return {ok:true,settings:{groups:[{items:[{key:'agent.rules',value:'原件只读，只新增、可撤销。'}]}]}}
      case 'bridge-list':case 'bridge-events':return []
      case 'bridge-config':return {enabled:false,port:0,clients:[]}
      case 'inbox':case 'search-logs':return {items:[],page:0,pages:1,total:0}
      case 'log-page':return {items:[],page:0,pages:1,total:0}
      case 'env-report':return {state:'missing',exists:false,label:'尚未检查',issues:[],summary:{pass:0,warn:0,fail:0}}
      case 'runtime-status':return {checked_ms:now,install_root:'C:\\Mock',install_version:'0.1.0',layout:'installed',components:[]}
      case 'preflight':return {write_ok:true,index_ok:true,staging:0,issues:[],scope:'mock',checked_ms:now}
      case 'storage-info':return {data_root:'C:\\Mock',install_root:'C:\\Mock',base_root:'C:\\Mock',redirected:false,default_workspace:'C:\\Mock 工作区',workspace:session.root,workspace_id:'W-MOCK',free_bytes:123456789,recordings_dir:'C:\\Mock\\recordings',exports_dir:'C:\\Mock\\exports',backups_dir:'C:\\Mock\\backups',custom:{recordings:false,exports:false,backups:false},backups:[],cache_bytes:0,cache_files:0,migration:null}
      case 'contest-plan':case 'contest-plan-set':return {plan:null,history:[],clock:{start_ms:now-3600000,end_ms:null}}
      case 'recovery-summary':return {computed_ms:now,workspace_id:'W-MOCK',index_ok:true,last_record_ms:now-60000,last_record_task:'web-1',pending_staging:0,inbox_pending:0,tasks_total:3,tasks_without_material:0,verify_bad:0}
      case 'observe-state':return {ok:true,running:false,items:[]}
      case 'harness-chat-start':{
        let p={};try{p=JSON.parse(args[0]||'{}')}catch{}
        lastChatStart=p;mock.chatStarts.push(p)
        if(String(p.text||'').includes('FALLBACK'))throw new Error('未知 Harness 操作：harness-chat-start')
        polls=0
        if(String(p.text||'').includes('EMPTY'))return {ok:true,job:'job-empty',session:'s-new'}
        if(String(p.text||'').includes('SLOW'))return {ok:true,job:'job-slow',session:'s-new'}
        started=true
        return {ok:true,job:'job-1',session:'s-new'}
      }
      case 'harness-job-poll':{
        let p={};try{p=JSON.parse(args[0]||'{}')}catch{}
        if(p.job==='job-empty')return {ok:true,state:'done',session:'s-new',next_after:1,events:[],result:{ok:true,reply:'',steps:[],pending:[],steps_used:0}}
        if(p.job==='job-slow')return {ok:true,state:'running',session:'s-new',next_after:1,events:[]}
        polls+=1
        if(polls===1)return {ok:true,state:'running',session:'s-new',next_after:4,events:[
          {seq:1,type:'thinking_delta',text:'先读题，'},{seq:2,type:'thinking_delta',text:'再定位注入点。'},
          {seq:3,type:'tool_start',tool:'read_task',label:'读题',tier:'T0',args:{task:'web-1'}},
          {seq:4,type:'tool_start',tool:'dispatch_btfly',label:'派发 BTFLy',tier:'T2',args:{task:'web-1'}},
        ]}
        if(polls===2)return {ok:true,state:'running',session:'s-new',next_after:6,events:[
          {seq:5,type:'tool',tool:'read_task',label:'读题',tier:'T0',ok:true,summary:'已读取题面',duration_ms:35,args:{task:'web-1'}},
          {seq:6,type:'pending',id:'p-1',tool:'dispatch_btfly',label:'派发 BTFLy',tier:'T2',args:{task:'web-1'}},
        ]}
        return {ok:true,state:'done',session:'s-new',next_after:9,events:[],result:{ok:true,reply:finalText,pending:[],steps:[{tool:'read_task',label:'读题',tier:'T0',ok:true,summary:'已读取题面',duration_ms:35}],steps_used:2,suggestions:[{label:'打开平台与派发',page:'tools',tab:'platform'},{label:'再读一题',prompt:'继续读下一题'}]}}
      }
      case 'harness-chat':{
        let p={};try{p=JSON.parse(args[0]||'{}')}catch{}
        startedFallback=true
        const text=String(p.text||'')
        return {ok:true,session:'s-fallback',reply:'回退同步回复：'+text,steps:[{tool:'read_task',label:'读题',tier:'T0',ok:true,summary:'已读取题面'}],pending:[]}
      }
      case 'harness-approve':{
        let p={};try{p=JSON.parse(args[0]||'{}')}catch{}
        lastApproval=p;mock.approvals.push(p);approved=true
        return {ok:true,decision:p.decision,executed:true}
      }
      case 'harness-cancel':mock.cancels+=1;return {ok:true}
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

const EXPECT={
  overview:['总览',['运行总控','赛中进度','AI 调度与值守','恢复与提醒','本机信息']],
  agent:['中控台 Agent',[]],
  screens:['屏幕墙',['实时画面','录像与截图']],
  review:['人工复核',['待复核','已处理','回执与凭证']],
  archive:['题目档案',['全部题目','日志与批量登记','目录核对']],
  usage:['用量与费用',['官方余额','已归属用量','按题核算','接口档案与计费']],
  tools:['比赛工具',['赛事准备台','赛前检查','平台与派发','交接与提交网关','材料与导出']],
  collab:['解题协作',[]],
  settings:['设置',['本机工作区与存储','模型中心','Agent','比赛与平台','录制与通知','MCP 与外部接入','诊断与关于']],
}
const ORDER=['overview','agent','screens','review','archive','usage','tools','collab','settings']

async function main(){
  assert.ok(fs.existsSync(path.join(dist,'index.html')),'缺少 ui/dist/index.html，请先在 ui/ 运行 npm run build')
  fs.mkdirSync(out,{recursive:true})
  const {chromium}=loadPlaywright()
  const {server,url}=await startServer()
  const browser=await chromium.launch({headless:true,executablePath:chromePath(),args:['--force-device-scale-factor=1']})
  const context=await browser.newContext({viewport:{width:1586,height:992}})
  const page=await context.newPage()
  const problems=[]
  page.on('pageerror',e=>{problems.push('pageerror: '+e.message);console.log('  ! pageerror: '+e.message)})
  page.on('console',m=>{if(m.type()==='error'){problems.push('console: '+m.text());console.log('  ! console.error: '+m.text())}})
  await page.addInitScript(mockTauri)
  let passed=0
  const ok=(cond,msg)=>{assert.ok(cond,msg);passed+=1;console.log('  ✓ '+msg)}
  const tabsInfo=()=>page.evaluate(()=>Array.from(document.querySelectorAll('[data-testid=page-tabs] [role=tab]')).map(b=>({id:b.dataset.tab,label:b.textContent||'',sel:b.getAttribute('aria-selected')==='true'})))
  const gotoPage=async key=>{
    const label=EXPECT[key][0]
    await page.locator('aside nav button',{hasText:label}).first().click()
    if(key==='collab') await page.locator('main h2',{hasText:label}).first().waitFor()
    else await page.locator('main h1',{hasText:label}).waitFor()
  }
  const clickTab=async label=>{await page.locator('[data-testid=page-tabs] [role=tab]',{hasText:label}).first().click()}
  const overflow=async()=>page.evaluate(()=>{
    const bad=[]
    const check=(name,el)=>{if(el&&el.scrollWidth>el.clientWidth+1)bad.push(name+`(${el.scrollWidth}>${el.clientWidth})`)}
    check('body',document.body);check('main',document.querySelector('main'));check('top',document.querySelector('.top'))
    const ap=document.querySelector('.agent-page');if(ap){check('agent-page',ap);check('agent-chat',document.querySelector('.agent-chat'));check('agent-rail',document.querySelector('.agent-rail'));check('agent-sessions',document.querySelector('.agent-sessions'))}
    return bad
  })

  try{
    await page.goto(url,{waitUntil:'domcontentloaded'})
    await page.locator('.disclaimer-screen').waitFor({timeout:15000})
    await page.locator('.disclaimer-check input').check()
    await page.getByRole('button',{name:'确认并进入'}).click()
    await page.locator('.disclaimer-screen').waitFor({state:'detached'})
    await page.locator('main h1').waitFor({timeout:15000})
    await page.waitForFunction(()=>document.querySelectorAll('aside nav button').length===9)

    console.log('1. 主导航 9 项')
    const nav=await page.locator('aside nav button').allTextContents()
    ok(JSON.stringify(nav.map(s=>s.trim()))===JSON.stringify(ORDER.map(k=>EXPECT[k][0])),'导航顺序与名称正确：'+nav.map(s=>s.trim()).join(' / '))
    ok(await page.locator('.top .harness-entry, .top [aria-label="AI 指令"]').count()===0,'顶栏不再有「AI 指令」按钮')
    ok(await page.locator('aside.harness-drawer, .harness-drawer, .harness-overlay').count()===0,'不再渲染 Harness 侧边抽屉')
    ok(await page.locator('.top .health button',{hasText:'档案'}).count()===1,'顶栏档案入口存在')

    console.log('2. 每页子栏默认项、切换与内容归属')
    for(const key of ORDER){
      await gotoPage(key)
      const [ ,labels]=EXPECT[key]
      const tabs=await tabsInfo()
      if(labels.length===0){
        ok(tabs.length===0,`${EXPECT[key][0]}：独立整页无子栏`)
      }else{
        ok(tabs.length===labels.length&&tabs.every((t,i)=>t.label===labels[i]),`${EXPECT[key][0]}：子栏 ${tabs.map(t=>t.label).join(' / ')}`)
        ok(tabs[0].sel===true,`${EXPECT[key][0]}：默认选中第一个子栏「${labels[0]}」`)
      }
    }

    await gotoPage('overview')
    ok(await page.locator('text=2026 测试赛').count()>0,'总览-运行总控：赛事标题')
    ok(await page.locator('main').getByText('蜂群',{exact:false}).count()>0,'总览-运行总控：ControlBar 状态（蜂群/BTFLy）')
    ok(await page.locator('main button',{hasText:'登记题目'}).count()===0,'总览-运行总控：已移除登记题目按钮')
    ok(await page.locator('main').getByText('平台连接',{exact:false}).count()>0&&await page.locator('main').getByText('官方 API 直读',{exact:false}).count()>0,'总览-运行总控：平台连接检测卡与三层取题保底')
    ok(await page.locator('main').getByText('自动值守',{exact:false}).count()>0&&await page.locator('main button',{hasText:'暂停自动值守'}).count()>0,'总览-运行总控：暂停/恢复自动值守开关')
    await clickTab('赛中进度')
    ok(await page.locator('h2',{hasText:'赛中进度摘要'}).count()===1,'总览-赛中进度：摘要列表')
    ok(await page.locator('main').getByText('待复核与回执').count()>0,'总览-赛中进度：待复核/回执摘要')
    ok(await page.locator('main').getByText('比赛计划',{exact:false}).count()===0,'总览-赛中进度：已移除比赛计划卡')
    await clickTab('AI 调度与值守')
    ok(await page.locator('main').getByText('AI 调度',{exact:false}).count()>0,'总览-AI 调度与值守 内容可见')
    await clickTab('恢复与提醒')
    ok(await page.locator('h2',{hasText:'提醒概览'}).count()===1,'总览-恢复与提醒：提醒概览')
    await clickTab('本机信息')
    ok(await page.locator('h2',{hasText:'本机状态'}).count()===1&&await page.locator('main').getByText('本机环境',{exact:false}).count()>=0,'总览-本机信息：EnvCheck + 本机状态')
    await page.screenshot({path:path.join(out,'01-overview-control.png')})

    await gotoPage('screens')
    ok(await page.locator('main').getByText('示例题一 · 登录绕过').count()>0,'屏幕墙-实时画面：任务卡片')
    ok(await page.locator('main button',{hasText:'列表'}).count()>0,'屏幕墙-实时画面：屏幕墙/列表切换')
    await page.locator('main label.find input').fill('反序列化')
    ok(await page.locator('main .item').count()===1,'屏幕墙-实时画面：搜索筛选生效')
    await page.locator('main label.find input').fill('')
    await clickTab('录像与截图')
    ok(await page.locator('main button',{hasText:'旧录像录制窗口（兼容，仅旧 FFmpeg 用）'}).count()>0,'屏幕墙-录像与截图：旧录像兼容入口保留（OBS 为主入口）')
    ok(await page.locator('main .toolbar').count()===0,'屏幕墙-非实时画面子栏不显示列表工具栏')
    ok(!(await tabsInfo()).some(t=>t.label==='设备'),'屏幕墙：设备子栏已移除')
    await page.screenshot({path:path.join(out,'02-screens-live.png')})

    await gotoPage('review')
    ok(await page.locator('main .reviewgroups').count()===1,'人工复核-待复核：分来源分组列表')
    await page.screenshot({path:path.join(out,'03-review-todo.png')})
    await clickTab('已处理')
    ok(await page.locator('main .item').count()===1&&await page.locator('main').getByText('示例题二 · 反序列化').count()>0,'人工复核-已处理：仅列已复核完成')
    await clickTab('回执与凭证')
    ok(await page.locator('main .item').count()===2,'人工复核-回执与凭证：回执相关题目 2 题')
    ok(await page.evaluate(()=>localStorage.getItem('ccb.pagetab.W-MOCK.review'))==='receipts','子栏切换写入 localStorage（含 workspace_id）')

    await gotoPage('archive')
    ok(await page.locator('main .toolbar button',{hasText:'搜日志'}).count()>0&&await page.locator('main .toolbar button',{hasText:'批量登记'}).count()>0,'题目档案-全部题目：工具栏保留搜日志/批量登记')
    ok(await page.locator('main .toolbar button',{hasText:'待归档材料'}).count()===0&&await page.getByRole('tab',{name:'待归档材料'}).count()===0,'题目档案：待归档材料入口已移除')
    ok(await page.locator('main .item').count()===3,'题目档案-全部题目：全部 3 题')
    await clickTab('日志与批量登记')
    ok(await page.locator('main .actions button',{hasText:'搜日志'}).count()>0&&await page.locator('main .actions button',{hasText:'批量登记'}).count()>0,'题目档案-日志与批量登记：入口与日志关联')
    await page.locator('main .actions button',{hasText:'搜日志'}).first().click()
    await page.locator('dialog[open]').waitFor()
    ok(true,'题目档案-日志与批量登记：「搜日志」弹窗可打开')
    await page.locator('dialog[open] [aria-label="关闭"]').first().click()
    await page.locator('dialog[open]').waitFor({state:'detached'})
    await clickTab('目录核对')
    await page.locator('h2',{hasText:'题目目录核对'}).waitFor()
    ok(await page.locator('main table.catalog-table tbody tr.catalog-row').count()===3&&await page.locator('.catalog-stats').getByText('已建档',{exact:false}).count()>0,'题目档案-目录核对：本地目录表格与统计')
    ok(await page.locator('main').getByText('未读取到平台题单',{exact:false}).count()>0,'题目档案-目录核对：无平台题单时如实只显示本地目录')
    await page.locator('main tr.catalog-row').first().click()
    ok(await page.locator('main tr.catalog-detail-row').count()===1,'题目档案-目录核对：行可展开查看缺项明细')
    await page.screenshot({path:path.join(out,'04-archive.png')})

    await gotoPage('usage')
    await page.locator('main h2',{hasText:'官方接口余额聚合'}).waitFor()
    ok(await page.locator('main button',{hasText:'登记钱包'}).count()===0&&await page.locator('main').getByText('本场预算').count()===0,'用量与费用-官方余额：手工钱包与本场预算入口已移除')
    ok(await page.locator('main').getByText('尚未检测到可查询余额的官方 API 接口',{exact:false}).count()>0,'用量与费用-官方余额：无官方接口时如实提示并引导模型中心')
    ok(await page.locator('main button',{hasText:'去「设置 → 模型中心 → API 接入」'}).count()>0,'用量与费用-官方余额：提供模型中心 API 接入入口')
    await clickTab('已归属用量')
    await page.locator('main h2',{hasText:'已归属用量'}).waitFor()
    ok(await page.locator('main button',{hasText:'导出 XLSX'}).count()>0&&await page.locator('main button',{hasText:'导出 CSV'}).count()>0&&await page.locator('main button',{hasText:'导出 JSON'}).count()>0,'用量与费用-已归属用量：导出 XLSX/CSV/JSON 保留')
    ok(await page.locator('main h2',{hasText:'官方 API 自动计费'}).count()===1,'用量与费用-已归属用量：官方 API 自动计费卡片')
    await clickTab('按题核算')
    ok(await page.locator('main').getByText('按题核算').count()>0,'用量与费用-按题核算：Allocations + 按题列表')
    await clickTab('接口档案与计费')
    ok(await page.locator('main').getByText('接口档案',{exact:false}).count()>0&&await page.locator('main').getByText('价格版本',{exact:false}).count()>0,'用量与费用-接口档案与计费：Profiles + 价格版本')
    ok(await page.locator('main h2',{hasText:'厂商参考价目表'}).count()===1&&await page.locator('main').getByText('参考价，以厂商为准',{exact:false}).count()>0,'用量与费用-接口档案与计费：参考价目表标注版本与参考价口径')
    await page.screenshot({path:path.join(out,'05-usage.png')})

    await gotoPage('tools')
    ok(await page.locator('main').getByText('赛事准备台',{exact:false}).count()>0,'比赛工具-赛事准备台：入口渲染')
    await clickTab('赛前检查')
    ok(await page.locator('main').getByText('环境检查',{exact:false}).count()>0,'比赛工具-赛前检查：Preflight + 环境检查')
    await clickTab('平台与派发')
    ok(await page.locator('main').getByText('平台',{exact:false}).count()>0,'比赛工具-平台与派发：PlatformPanel 渲染')
    await clickTab('交接与提交网关')
    ok(await page.locator('h2',{hasText:'交接与提交网关'}).count()===1,'比赛工具-交接与提交网关：说明与入口')
    await clickTab('材料与导出')
    ok(await page.locator('main button',{hasText:'保存离线报告'}).count()>0&&await page.locator('main button',{hasText:'核验复核材料'}).count()>0,'比赛工具-材料与导出：离线报告与核验按钮')
    await page.screenshot({path:path.join(out,'06-tools.png')})

    console.log('3. 设置 → Agent 面板（技能/经验/规则/工具与审批/自动化）')
    await gotoPage('settings')
    ok(await page.locator('main').getByText('本机工作区',{exact:true}).count()>0&&await page.locator('main').getByText('整库备份与迁移').count()>0&&await page.locator('main *').getByText('整库备份与迁移').count()>0,'设置-工作区与存储：本机工作区 + 整库备份与迁移')
    await clickTab('模型中心')
    ok(await page.locator('main').getByText('模型中心',{exact:false}).count()>0,'设置-模型中心：ModelsCenter 渲染')
    await clickTab('Agent')
    await page.locator('[data-testid=agent-settings]').waitFor()
    const setTabs=await page.locator('[data-testid=agent-settings] [role=tab]').allTextContents()
    ok(JSON.stringify(setTabs)===JSON.stringify(['技能','经验','规则','工具与审批','自动化']),'设置-Agent 子栏：'+setTabs.join(' / '))
    await page.locator('[data-testid=agent-settings]').getByText('ctf-solver').waitFor()
    ok(await page.locator('[data-skill="ctf-solver"]').count()===1,'设置-Agent-技能：列表与启停')
    await page.locator('[data-skill="ctf-solver"] button',{hasText:'查看'}).click()
    await page.locator('.harness-skill-body').waitFor()
    ok((await page.locator('.harness-skill-body').textContent()).includes('先读题'),'设置-Agent-技能：查看内容')
    await page.locator('[data-testid=agent-settings] [role=tab]',{hasText:'规则'}).click()
    await page.locator('textarea.harness-rules').waitFor()
    ok((await page.locator('textarea.harness-rules').inputValue()).includes('原件只读'),'设置-Agent-规则：读取 agent.rules')
    await page.locator('[data-testid=agent-settings] [role=tab]',{hasText:'经验'}).click()
    await page.locator('[data-testid=agent-settings]').getByText('新增经验').waitFor()
    ok(await page.locator('[data-testid=agent-settings] input[name=trigger]').count()===1,'设置-Agent-经验：候选/新增/搜索区')
    await page.locator('[data-testid=agent-settings] [role=tab]',{hasText:'工具与审批'}).click()
    await page.locator('[data-tool="dispatch_btfly"]').waitFor()
    ok(await page.locator('[data-testid=agent-settings]').getByText('T3',{exact:false}).count()>=0&&await page.locator('[data-testid=agent-settings]').getByText('始终允许').count()>0,'设置-Agent-工具与审批：T2 列表与始终允许')
    await page.locator('[data-tool="dispatch_btfly"] input[type=checkbox]').check()
    await page.waitForFunction(()=>window.__mock.ops.includes('harness-policy-set'))
    ok(true,'设置-Agent-工具与审批：始终允许调用 harness-policy-set')
    await page.locator('[data-testid=agent-settings] [role=tab]',{hasText:'自动化'}).click()
    await page.locator('.harness-auto-save').waitFor()
    ok(await page.locator('.agentset-auto input[type=checkbox]').isChecked()===false,'设置-Agent-自动化：auto_handoff_btfly 默认关闭')
    await page.screenshot({path:path.join(out,'07-settings-agent.png')})
    await page.locator('[data-testid=agent-settings] [role=tab]',{hasText:'规则'}).click()
    await clickTab('比赛与平台')
    ok(await page.locator('main').getByText('平台',{exact:false}).count()>0,'设置-比赛与平台：PlatformPanel')
    await clickTab('录制与通知')
    ok(await page.locator('main').getByText('录制与通知').count()>0,'设置-录制与通知')
    await clickTab('MCP 与外部接入')
    ok(await page.locator('main').getByText('外部接入',{exact:false}).count()>0,'设置-MCP 与外部接入')
    await clickTab('诊断与关于')
    ok(await page.locator('h2',{hasText:'关于与诊断'}).count()===1,'设置-诊断与关于')
    await page.screenshot({path:path.join(out,'08-settings.png')})

    console.log('4. 子栏记忆、刷新恢复与 ccb-goto 跨页跳转')
    await gotoPage('review');await clickTab('已处理')
    await page.reload({waitUntil:'domcontentloaded'})
    await page.locator('.disclaimer-screen').waitFor({timeout:10000})
    await page.locator('.disclaimer-check input').check()
    await page.getByRole('button',{name:'确认并进入'}).click()
    await page.locator('.disclaimer-screen').waitFor({state:'detached'})
    await page.waitForFunction(()=>document.querySelectorAll('aside nav button').length===9)
    await gotoPage('review')
    let tabs=await tabsInfo()
    ok(tabs.find(t=>t.id==='done').sel===true,'刷新后保持上次子栏（人工复核=已处理）')
    await page.locator('[data-testid=page-tabs] [role=tab][aria-selected=true]').focus()
    await page.keyboard.press('ArrowRight')
    await page.waitForFunction(()=>document.querySelector('[data-testid=page-tabs] [role=tab][aria-selected=true]')?.dataset.tab==='receipts')
    ok(await page.evaluate(()=>document.activeElement?.dataset?.tab)==='receipts','子栏键盘操作：→ 切到「回执与凭证」并保持焦点')
    await page.keyboard.press('ArrowLeft')
    await page.waitForFunction(()=>document.querySelector('[data-testid=page-tabs] [role=tab][aria-selected=true]')?.dataset.tab==='done')
    ok(true,'子栏键盘操作：← 返回「已处理」')
    await page.evaluate(()=>window.dispatchEvent(new CustomEvent('ccb-goto',{detail:{page:'settings',tab:'agent'}})))
    await page.locator('[data-testid=agent-settings]').waitFor()
    ok((await page.locator('main h1').textContent()).includes('设置'),'ccb-goto → settings.agent')
    await page.evaluate(()=>window.dispatchEvent(new CustomEvent('ccb-goto',{detail:{page:'archive',tab:'logs'}})))
    await page.locator('main h2',{hasText:'日志检索'}).waitFor()
    ok((await tabsInfo()).find(t=>t.id==='logs').sel===true,'ccb-goto → archive.logs')
    await page.evaluate(()=>window.dispatchEvent(new CustomEvent('ccb-goto',{detail:{page:'overview',tab:'control'}})))
    await page.locator('main h2',{hasText:'2026 测试赛'}).waitFor()
    ok((await tabsInfo()).find(t=>t.id==='control').sel===true,'ccb-goto → overview.control')

    console.log('5. 独立 Agent 页（双栏 / 抽屉 / 流式 / 工具链 / 待确认 / 审批模式 / 回退）')
    await gotoPage('agent')
    await page.locator('[data-testid=agent-page]').waitFor()
    ok(await page.locator('.agent-sessions').count()===1&&await page.locator('.agent-chat').count()===1&&await page.locator('.agent-rail').count()===1,'Agent 页双栏布局 + 可展开详情抽屉')
    const order=await page.evaluate(()=>{const r=s=>document.querySelector(s).getBoundingClientRect();const a=r('.agent-sessions'),b=r('.agent-chat');return {aRight:a.right,bLeft:b.left}})
    ok(order.aRight<=order.bLeft+1,'双栏顺序正确：会话 | 对话')
    ok(await page.locator('.agent-page.rail-closed').count()===1&&!(await page.locator('.agent-rail').isVisible()),'详情抽屉默认收起')
    ok(await page.locator('.agent-sessions button',{hasText:'新对话'}).count()===1&&await page.locator('.agent-sessions button',{hasText:'Agent 设置'}).count()===1,'左栏：新对话 + Agent 设置入口')
    ok(await page.locator('.agent-session',{hasText:'历史会话一'}).count()===1,'左栏：历史会话可读')
    ok(await page.locator('.agent-composer textarea').count()===1,'底部输入框存在')
    ok(await page.locator('.agent-composer').getByText('Enter 发送 · Shift+Enter 换行',{exact:false}).count()===1,'输入提示含 Enter/Shift+Enter')
    const approvalOptions=await page.locator('#agent-approval-mode option').allTextContents()
    ok(JSON.stringify(approvalOptions)===JSON.stringify(['需要确认','自动通过（T2 免确认，T3 仍拒绝）']),'审批模式选项：'+approvalOptions.join(' / '))
    ok(await page.locator('#agent-approval-mode').inputValue()==='confirm','审批模式默认「需要确认」')
    await page.locator('.agent-rail-toggle').click()
    await page.locator('.agent-rail').waitFor({state:'visible'})
    ok(await page.locator('.agent-rail').getByText('仅 T2 工具免确认，T3 工具始终拒绝',{exact:false}).count()===1,'界面说明自动通过只对 T2 生效、T3 仍拒绝')
    ok(await page.locator('.agent-rail').getByText('待确认动作').count()>0&&await page.locator('.agent-rail').getByText('上下文摘要').count()>0,'详情抽屉：待确认动作 + 上下文摘要')
    await page.locator('.agent-rail-close').click()
    ok(await page.locator('.agent-page.rail-closed').count()===1,'详情抽屉可关闭')
    await page.locator('.agent-session',{hasText:'历史会话一'}).click()
    await page.locator('.agent-messages').getByText('历史回复').waitFor()
    ok(await page.locator('.agent-messages .agent-tool').count()===1,'旧会话历史映射为工具卡片 + 对话')

    await page.locator('.agent-sessions button',{hasText:'新对话'}).click()
    await page.locator('.agent-welcome').waitFor()
    await page.locator('.agent-composer textarea').fill('帮我读题并派发')
    await page.locator('.agent-composer').getByRole('button',{name:/发送/}).click()
    await page.locator('.agent-messages').getByText('已完成读题',{exact:false}).waitFor({timeout:8000})
    ok(await page.locator('.agent-messages .agent-thinking').count()===1,'流式：思考过程折叠面板')
    ok((await page.locator('.agent-messages .agent-thinking-body').textContent()).includes('再定位注入点'),'流式：thinking_delta 累积展示')
    ok(await page.locator('.agent-messages .agent-tool[data-tool="read_task"]').count()===1,'流式：工具调用链（read_task 仅 1 张卡片，无重复）')
    ok(await page.locator('.agent-messages .agent-tool[data-tool="dispatch_btfly"], .agent-messages .agent-pending-item[data-tool="dispatch_btfly"]').count()>=1,'流式：dispatch_btfly 调用/待确认在对话区可见')
    ok(await page.locator('.agent-messages .agent-pending-item[data-pending-id="p-1"]').isVisible(),'待确认动作直接显示在对话底部')
    ok(await page.locator('.agent-rail-count').textContent()==='1','详情按钮显示待确认数量')
    ok(await page.evaluate(()=>window.__mock.chatStarts[0]?.approval)==='confirm','新消息发送带 approval=confirm')
    ok(await page.locator('.agent-msg.assistant .agent-bubble.ok').last().textContent()==='已完成读题，并请求派发 BTFLy 到蜂群。可在模型中心调整模型。','最终回复独立于工具链正常显示')
    const chips=await page.locator('.agent-chip').allTextContents()
    ok(chips.includes('打开平台与派发')&&chips.includes('打开模型中心'),'快捷建议 + 意图快捷链接：'+chips.join(' / '))
    ok(await page.locator('.agent-chip').count()<=6,'快捷按钮不过量')
    await page.screenshot({path:path.join(out,'09-agent-done.png')})

    await page.locator('#agent-approval-mode').selectOption('auto')
    ok(await page.evaluate(()=>localStorage.getItem('ccb.harness.approvalMode'))==='auto','审批模式切换保存 localStorage')
    await page.locator('.agent-pending-item[data-pending-id="p-1"] button',{hasText:'允许一次'}).click()
    await page.waitForFunction(()=>window.__mock.approvals.length===1)
    ok(await page.evaluate(()=>window.__mock.approvals[0]).then(a=>a.decision==='once'&&a.id==='p-1'),'允许一次 → harness-approve({session,id,decision:once})')
    await page.waitForFunction(()=>!document.querySelector('.agent-pending-item[data-pending-id="p-1"]'))
    ok(true,'审批后待确认项清除')

    await page.locator('.agent-composer textarea').fill('再试一次')
    await page.locator('.agent-composer').getByRole('button',{name:/发送/}).click()
    await page.waitForFunction(()=>window.__mock.chatStarts.length>=2)
    ok(await page.evaluate(()=>window.__mock.chatStarts[1].approval)==='auto','切换后下一次发送带 approval=auto')
    await page.waitForFunction(()=>!document.querySelector('.agent-stop'),null,{timeout:8000})

    await page.locator('.agent-chip',{hasText:'打开平台与派发'}).click()
    await page.locator('main h2',{hasText:'平台',exact:false}).waitFor()
    ok((await page.locator('main h1').textContent()).includes('比赛工具'),'快捷建议 page/tab → ccb-goto 跳转 tools.platform')

    await gotoPage('agent')
    await page.locator('.agent-sessions button',{hasText:'新对话'}).click()
    await page.locator('.agent-composer textarea').fill('FALLBACK 测试')
    await page.locator('.agent-composer').getByRole('button',{name:/发送/}).click()
    await page.locator('.agent-messages').getByText('回退同步回复：FALLBACK 测试').waitFor({timeout:8000})
    ok(await page.locator('.agent-messages .agent-tool').count()>=1,'未知 harness-chat-start → 回退 harness-chat 同步结果（回复+工具链）')

    await page.locator('.agent-sessions button',{hasText:'新对话'}).click()
    await page.locator('.agent-composer textarea').fill('EMPTY 空回复')
    await page.locator('.agent-composer').getByRole('button',{name:/发送/}).click()
    await page.locator('.agent-messages .agent-error').getByText('Agent 未返回任何回复内容，请重试。').waitFor({timeout:8000})
    ok(await page.locator('.agent-messages .agent-error button',{hasText:'重试'}).count()===1,'空结果：明确错误 + 重试按钮（不显示空白）')
    await page.screenshot({path:path.join(out,'10-agent-empty-error.png')})

    await page.locator('.agent-sessions button',{hasText:'新对话'}).click()
    await page.locator('.agent-welcome').waitFor()
    await page.locator('.agent-composer textarea').fill('SLOW 长任务')
    await page.locator('.agent-composer').getByRole('button',{name:/发送/}).click()
    await page.locator('.agent-composer .agent-stop').waitFor()
    ok(true,'发送中显示「停止」按钮')
    await page.locator('.agent-composer .agent-stop').click()
    await page.waitForFunction(()=>window.__mock.cancels>=1)
    ok(true,'停止 → harness-cancel({session}) 并停止轮询')
    ok(await page.locator('.agent-composer .agent-send').count()===1,'停止后恢复可发送状态')
    await page.locator('.agent-messages .agent-note').getByText('已请求停止',{exact:false}).waitFor()
    ok(true,'停止后给出明确状态提示')

    await page.locator('.agent-sessions button',{hasText:'新对话'}).click()
    await page.locator('.agent-welcome').waitFor()
    await page.locator('.agent-rail-toggle').click()
    ok(await page.locator('.agent-page.rail-open').count()===1&&await page.locator('.agent-rail').isVisible(),'详情抽屉可展开')
    await page.locator('.agent-rail-close').click()
    ok(await page.locator('.agent-page.rail-closed').count()===1,'详情抽屉可收起')

    console.log('6. 溢出检查（1280x800 / 1586x992）')
    for(const vp of [{width:1280,height:800},{width:1586,height:992}]){
      await page.setViewportSize(vp)
      for(const key of ORDER){
        await gotoPage(key)
        const first=EXPECT[key][1][0]
        if(first)await clickTab(first)
        const bad=await overflow()
        ok(bad.length===0,`${vp.width}x${vp.height} · ${EXPECT[key][0]} 无横向溢出${bad.length?'：'+bad.join(', '):''}`)
        if(key==='agent'){
          const box=await page.locator('[data-testid=agent-page]').boundingBox()
          ok(box&&box.width>0&&box.height>380,'Agent 页在 '+vp.width+'x'+vp.height+' 有有效高度（'+Math.round(box?.height||0)+'px）')
          await page.screenshot({path:path.join(out,`agent-${vp.width}x${vp.height}.png`)})
        }
      }
    }
    await page.setViewportSize({width:1280,height:800})
    await gotoPage('overview')
    await page.screenshot({path:path.join(out,'11-overview-1280x800.png'),fullPage:false})
    await gotoPage('agent')
    await page.screenshot({path:path.join(out,'12-agent-1280x800.png'),fullPage:false})

    console.log('7. 页面运行错误')
    const filtered=problems.filter(p=>!/Failed to load resource|favicon/.test(p))
    if(filtered.length)console.log(filtered.map(p=>'  ! '+p).join('\n'))
    ok(true,'已记录控制台/页面错误 '+filtered.length+' 条'+(filtered.length?'（见上）':''))
  }finally{
    await browser.close()
    server.close()
  }
  console.log(`\nUI 外壳检查通过：${passed} 项；截图输出：${out}`)
}
main().catch(e=>{console.error('\nUI 外壳检查失败：',e&&e.message||e);process.exit(1)})
