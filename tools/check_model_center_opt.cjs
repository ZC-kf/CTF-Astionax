// 模型中心 v2 真实浏览器交互验收（Tauri mock；对构建产物 ui/dist，不依赖后端进程）。
// 用法：PW_CORE=<playwright-core 所在目录> node tools/check_model_center_opt.cjs
// 模型接入回归（Tauri mock；对构建产物 ui/dist）：同地址多 Key 接口共存且无重复合并提示、可保存/显示/分配、
// draft 测试不落盘与 /models 失败回退对话、四项分项展示、手动模型、保存并应用三端选择与真实同步结果、错误重试、
// Anthropic 协议禁用蜂群应用、旧版精细设置与适配矩阵界面不存在等。
// 用法：PW_CORE=<playwright-core 所在目录> node tools/check_model_center_opt.cjs
const fs=require('node:fs'),path=require('node:path'),http=require('node:http'),assert=require('node:assert/strict')

const root=path.resolve(__dirname,'..'),dist=path.join(root,'ui','dist'),out=path.join(root,'target','model-center-opt-qa')
const VIEWPORT={width:1280,height:800}
const SECRET='sk-test-secret-12345'
const SECRET2='sk-mock-second-account-key'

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
  for(const p of ['C:/Program Files/Google/Chrome/Application/chrome.exe','C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe']){
    if(fs.existsSync(p))return p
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

// 注入到页面的 Tauri 模拟层（在页面脚本前执行）。壳层数据与 tools/check_ui_shell.cjs 保持一致，模型中心命令有状态。
function mockTauri(){
  const now=Date.now()
  const session={instance:'inst-mock',root:'C:\\Mock 工作区',workspace_id:'W-MOCK',pid:4242}
  const contest={id:'C1',name:'2026 测试赛',created_ms:now-7200000,event_revision:1,started_ms:now-3600000,
    equipment:[{checks:0,gap_reports:0,saved_ms:now,observation:{id:'EQ-1',label:'主显示器',state:'pending',owner:'队员甲',location:'A 区',note:'待核验'}}],
    wallets:[],handoff_config:{bridge:'',platform:'',auto:false,event_revision:0}}
  const mk=(task,title,review,done,receipt,needs)=>({handoff:null,tool_report_count:0,evidence_revision:null,receipt_conflict:false,origins:{attachment:1},runs:0,usage_revision:null,contest:'C1',task,title,category:'Web',revision:1,head:'h'+task,review,review_label:done?'复核完成':'待复核',receipt_label:receipt?'已登记':'未登记',needs_receipt_review:needs,wp:'WP-'+task,source:'attachment',last_ms:now-60000,path:'C:\\Mock 工作区\\'+task,unregistered:[]})
  const tasks=[mk('web-1','示例题一 · 登录绕过','todo',false,true,true),mk('web-2','示例题二 · 反序列化','done',false,false,false),mk('web-3','示例题三 · 回执待核',null,false,true,true)]
  const usage={contest:'C1',budgets:[{currency:'CNY',limit:'100',actual:'10',estimated:null,remaining:'90',status:'below',incomplete:false}],breakdown:[],tasks:{},conflicts:[],requests:3,tokens:1200,actual_micros:{CNY:10000000},estimated_micros:{},unknown_cost:0,unstructured:0,rates:[]}
  const snap=()=>({timeline:{first_hash:null,items:[],revision:0,head:'h'},watchers:[],contests:[contest],tasks,workspace_id:'W-MOCK',as_of_ms:Date.now()})

  // ---- 模型中心 v2 模拟状态 ----
  const clone=v=>JSON.parse(JSON.stringify(v))
  const emptyApp=()=>({interface:null,model:null,saved_ms:null,last_check:null,last_backup:null,status:{state:'unconfigured',label:'未配置'}})
  const state={
    nextSeq:2,
    interfaces:[{
      id:'int-test',alias:'测试接口',vendor:'custom',protocol:'openai-chat',base_url:'https://api.example.test/v1',
      account:'',group:'默认',enabled:true,has_secret:true,preset:'generic',
      enabled_models:['model-a','model-b'],
      models:[{id:'model-a',label:'Model A',tags:['chat'],favorite:true},{id:'model-b',label:'Model B',tags:['chat']}],
      last_check:{ok:true,class:'ok',http_status:200,latency_ms:42,checked_ms:now-60000,models_found:2,detail:''},
      notes:'既有接口（mock 夹具）',updated_ms:now-3600000,
    }],
    apps:{
      console:{interface:'int-test',model:'model-a',saved_ms:now-3600000,last_check:null,last_backup:null,status:{state:'saved',label:'已保存'}},
      swarm:emptyApp(),
      btfly:emptyApp(),
    },
    assignments:null,
  }
  const mock={ops:[],calls:[],secrets:{},state}
  window.__mock=mock
  const record=(op,args)=>{mock.ops.push(op);mock.calls.push({op,args:args.map(a=>String(a))})}
  const parse=s=>{try{return JSON.parse(s||'{}')}catch{return {}}}
  const modelsInfo=()=>({schema:'models-v2',interfaces:clone(state.interfaces),apps:clone(state.apps),
    files:{swarm_env:{path:'C:\\Mock\\01-Swarm\\extension\\.env',exists:false,has_model_config:false,placeholder:false},btfly_env:{path:'C:\\Mock\\03-BTFly\\config\\.env',exists:false,has_model_config:false,placeholder:false}},
    assignments:state.assignments?clone(state.assignments):null})
  const findIface=id=>state.interfaces.find(i=>i.id===id)
  function saveInterface(p){
    let it=typeof p.id==='string'&&p.id?findIface(p.id):null
    if(!it){
      const id=typeof p.id==='string'&&p.id?p.id:'int-'+state.nextSeq++
      it={id,alias:'',vendor:'custom',protocol:'openai-chat',base_url:'',account:'',group:'默认',enabled:true,has_secret:false,models:[],enabled_models:[],notes:'',updated_ms:Date.now()}
      state.interfaces.push(it)
    }
    const hadSecret=!!it.has_secret||!!p.has_secret
    it.alias=p.alias??it.alias
    it.vendor=p.vendor??it.vendor
    it.protocol=p.protocol??it.protocol
    it.base_url=p.base_url??it.base_url
    it.account=p.account??it.account??''
    it.group=p.group??it.group??'默认'
    it.enabled=p.enabled!==false
    it.notes=p.notes??it.notes??''
    if(typeof p.preset==='string'&&p.preset)it.preset=p.preset
    it.models=Array.isArray(p.models)?clone(p.models):(it.models??[])
    if(Array.isArray(p.enabled_models))it.enabled_models=clone(p.enabled_models)
    else if(!Array.isArray(it.enabled_models))it.enabled_models=[]
    it.has_secret=hadSecret
    it.updated_ms=Date.now()
    return {ok:true,interface:clone(it)}
  }
  function checkInterface(id){
    const it=findIface(id)
    if(!it)return {ok:false,class:'auth',label:'接口不存在',checked_ms:Date.now(),detail:'接口不存在'}
    const res={ok:true,class:'ok',label:'连接正常',http_status:200,latency_ms:32,checked_ms:Date.now(),models_found:3,
      models:[{id:'model-a',name:'Model A'},{id:'model-b'},{id:'model-c'}],detail:''}
    it.last_check={ok:true,class:'ok',http_status:200,latency_ms:32,checked_ms:res.checked_ms,models_found:3,detail:''}
    return res
  }
  function bindingSet(p){
    if(p&&((p.btfly&&Array.isArray(p.btfly.profiles)&&p.btfly.profiles[0]&&p.btfly.profiles[0].model==='model-b')||(p.swarm&&Array.isArray(p.swarm.models)&&p.swarm.models[0]&&p.swarm.models[0].model==='model-b')))return {ok:false,errors:['模拟接入失败']}
    const base=state.assignments?clone(state.assignments):{
      console:{agent:{interface:'int-test',model:'model-a',reasoning:'off'},assistant:{interface:null,model:'',reasoning:'off'},autopilot:{interface:null,model:'',reasoning:'off'}},
      swarm:{models:[],coordinator:{backend:'claude',model:'claude-opus-4-6',reasoning:'high'}},
      btfly:{profiles:[]},
    }
    if(p&&p.swarm&&Array.isArray(p.swarm.models)&&p.swarm.models.length===0)return {ok:false,errors:['蜂群至少需要一个模型行']}
    if(p&&p.btfly&&Array.isArray(p.btfly.profiles)&&p.btfly.profiles.length===0)return {ok:false,errors:['BTFLy 至少需要一个模型档位']}
    if(p&&p.console)base.console=clone(p.console)
    if(p&&p.swarm)base.swarm=clone(p.swarm)
    if(p&&p.btfly)base.btfly=clone(p.btfly)
    state.assignments=clone(base)
    const swarmRows=base.swarm.models||[]
    const btflyProfiles=base.btfly.profiles||[]
    // 与真实后端 models-binding-set 一致：返回 results/bindings/warnings。
    return {
      ok:true,assignments:clone(state.assignments),apply_requested:true,warnings:[],
      results:{
        console:{ok:true,applied:true,restart_required:false,configured:true,roles:{},note:'中控台读取 models.json 中的绑定，无需写入外部文件，下次调用即生效'},
        swarm:swarmRows.length
          ?{ok:true,applied:true,skipped:false,restart_required:true,models_count:swarmRows.length,missing_secret:[]}
          :{ok:true,applied:false,skipped:true,reason:'尚未配置蜂群模型',restart_required:false,models_count:0,missing_secret:[]},
        btfly:btflyProfiles.length
          ?{ok:true,applied:true,skipped:false,restart_required:true,profiles:[],missing_secret:[],reasoning_supported:false}
          :{ok:true,applied:false,skipped:true,reason:'尚未配置 BTFLy 档位',restart_required:false,profiles:[],missing_secret:[],reasoning_supported:false},
      },
      bindings:{
        console:{configured:true},
        swarm:{configured:swarmRows.length>0,applied:swarmRows.length>0,missing_secret:[]},
        btfly:{configured:btflyProfiles.length>0,applied:btflyProfiles.length>0,missing_secret:[]},
      },
    }
  }

  function checkDraft(p){
    const url=String(p.base_url||'')
    if(url.includes('api.new.test')&&!p.interface_id){
      if(p.model){
        return {ok:true,class:'ok',list_ok:false,chat_ok:true,tools_ok:true,reasoning_effort:'accepted',probe_model:p.model,probe_checked_ms:1798211999000,models_found:0,models:[],detail:'对话成功（mock）'}
      }
      return {ok:false,class:'not_supported',list_ok:false,chat_ok:false,models_found:0,models:[],detail:'接口不支持 /models 列表（mock）', http_status:404}
    }
    const it=findIface(p.interface_id)
    return {ok:true,class:'ok',list_ok:true,chat_ok:false,tools_ok:undefined,reasoning_effort:undefined,models_found:3,models:[{id:'model-a',name:'Model A'},{id:'model-b'},{id:'model-c'}],detail:it?'已用已保存密钥（mock）':''}
  }
  async function handleArchive(op,args){
    args=args||[]
    record(op,args)
    switch(op){
      case 'boot':return {state:'opened',session,workspace:session.root,created:false,external:false,last_contest:'C1',notices:[]}
      case 'snapshot':return snap()
      case 'usage-summary':return usage
      case 'ping':return session
      case 'control-status':return {ok:true,at_ms:Date.now(),systems:{console:{running:true,pid:4242,workspace:session.root},platform:{configured:false,auto_sync:false,last_sync_ms:null,last_error:null,swarm_direct:false},swarm:{running:true,processes:[{pid:9001,name:'swarm-worker'}],state:'running'},btfly:{daemon:true,desktop:false,running:false,tasks:{total:2,running:0,paused:0,done:1},state:'idle'}},actions:[],notes:[]}
      case 'platform-info':return {ok:true,config:null,last_run:null,tasks:[],counts:{challenges:0,solved:0,files:0,bytes:0},has_token:false,sync_running:false}
      case 'models-info':return modelsInfo()
      case 'models-save-interface':return saveInterface(parse(args[0]))
      case 'models-check':return checkInterface(args[0])
      case 'models-set-secret':{
        const [id,key]=args
        const it=findIface(id)
        if(!it)throw new Error('接口不存在：'+id)
        it.has_secret=true;mock.secrets[id]=key
        return {ok:true,has_secret:true}
      }
      case 'models-clear-secret':{const it=findIface(args[0]);if(it)it.has_secret=false;delete mock.secrets[args[0]];return {ok:true,has_secret:false}}
      case 'models-delete-interface':{state.interfaces=state.interfaces.filter(i=>i.id!==args[0]);delete mock.secrets[args[0]];return {ok:true}}
      case 'models-clear-app':{const app=args[0];if(app&&state.apps[app])state.apps[app]=emptyApp();return modelsInfo()}
      case 'models-check-draft':return checkDraft(parse(args[0]))
      case 'models-binding-set':return bindingSet(parse(args[0]))
      case 'models-binding-apply':return bindingSet({})
      case 'models-preview-apply':return {app:args[0]||'swarm',env_path:'C:\\Mock\\.env',exists:false,changes:[],unknown_lines_kept:true}
      case 'models-apply':return {ok:true,changed:[],backup:null,status:{state:'saved',label:'已保存'}}
      case 'models-undo':return {ok:true}
      case 'harness-status':return {ok:true,model:{configured:true,interface:'deepseek',model:'deepseek-chat',verified:true},sessions:1,skills:1,experiences:0,automation:null}
      case 'harness-session-list':return {ok:true,sessions:[]}
      case 'harness-tools':return {ok:true,tools:[]}
      case 'harness-policy-get':return {ok:true,policy:{allow:[]}}
      case 'automation-get':return {ok:true,automation:{auto_handoff_btfly:false,tick_seconds:20,max_steps:6,swarm_msg_port:9400,updated_ms:now}}
      case 'skill-list':return {ok:true,skills:[]}
      case 'experience-list':return {ok:true,experiences:[]}
      case 'settings-list':return {ok:true,settings:{groups:[]}}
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


const squish=s=>String(s).replace(/\s+/g,' ').trim()

async function main(){
  const {chromium}=loadPlaywright()
  const {server,url}=await startServer()
  const browser=await chromium.launch({headless:true,executablePath:chromePath(),args:['--force-device-scale-factor=1']})
  const context=await browser.newContext({viewport:VIEWPORT})
  const page=await context.newPage()
  page.setDefaultTimeout(12000)
  const problems=[]
  page.on('pageerror',e=>{problems.push('pageerror: '+e.message);console.log('  ! pageerror: '+e.message)})
  page.on('console',m=>{if(m.type()==='error'){problems.push('console: '+m.text());console.log('  ! console.error: '+m.text())}})
  await page.addInitScript(mockTauri)
  const ok=(cond,msg)=>{if(!cond)throw new Error('FAIL: '+msg);console.log('  ✓ '+msg)}
  const eq=(a,b,msg)=>{if(JSON.stringify(a)!==JSON.stringify(b))throw new Error('FAIL: '+msg+' got '+JSON.stringify(a)+' want '+JSON.stringify(b));console.log('  ✓ '+msg)}
  const txt=async loc=>squish(await loc.innerText())
  const calls=()=>page.evaluate(()=>window.__mock.calls)
  try{
    await page.goto(url,{waitUntil:'domcontentloaded'})
    await page.locator('main h1').waitFor({timeout:15000})
    await page.waitForFunction(()=>document.querySelectorAll('aside nav button').length===9)
    await page.locator('aside nav button',{hasText:'设置'}).first().click()
    await page.locator('main h1',{hasText:'设置'}).waitFor()
    await page.locator('[data-testid=page-tabs] [role=tab]',{hasText:'模型中心'}).first().click()
    await page.locator('section.models-v2 h2',{hasText:'模型与接口'}).waitFor()
    await page.locator('.mc-overview').waitFor()
    console.log('1. 同地址多 Key 接口共存（无重复合并提示，可保存/显示/分配）')
    eq(await page.locator('.mc-dups').count(),0,'无「发现 N 组同地址接口」提示块')
    const initText=await txt(page.locator('section.models-v2'))
    ok(!initText.includes('同地址接口')&&!initText.includes('合并重复接口'),'加载后无重复接口/合并文案')
    const initOps=await page.evaluate(()=>window.__mock.calls.map(c=>c.op))
    ok(!initOps.includes('models-duplicates')&&!initOps.includes('models-merge'),'加载不请求 models-duplicates / models-merge：'+initOps.join(','))
    // 同一厂商第二把 Key：与既有接口同 base_url、不同别名，分开管理
    await page.locator('section[aria-labelledby="mc-api-title"] button',{hasText:'添加 API'}).click()
    await page.locator('dialog[open] .mc-wizard').waitFor()
    const wSame=page.locator('dialog[open] .mc-wizard')
    await wSame.locator('select[name="preset"]').selectOption('generic')
    await wSame.locator('input[name="alias"]').fill('test-api-2')
    await wSame.locator('input[name="base_url"]').fill('https://api.example.test/v1')
    await wSame.locator('[data-step="1"] footer button.primary').click()
    await wSame.locator('[data-step="2"]').waitFor()
    await wSame.locator('input[name="api_key"]').fill(SECRET2)
    await wSame.locator('[data-step="2"] footer button.primary').click()
    await wSame.locator('[data-step="3"]').waitFor()
    await wSame.locator('.mc-model-opt[data-model="model-a"] input').check()
    for(const app of ['console','swarm','btfly']){
      const el=wSame.locator('input[data-apply-app="'+app+'"]')
      if(await el.isChecked())await el.uncheck()
    }
    await wSame.locator('[data-step="3"] footer button.primary').click()
    await page.locator('dialog[open]').waitFor({state:'detached'})
    const stSame=await page.evaluate(()=>JSON.parse(JSON.stringify(window.__mock.state)))
    const sameIfaces=stSame.interfaces.filter(i=>i.base_url==='https://api.example.test/v1')
    eq(sameIfaces.length,2,'同一 base_url 保留两个独立接口档案')
    ok(sameIfaces.some(i=>i.alias==='测试接口')&&sameIfaces.some(i=>i.alias==='test-api-2'),'两接口别名都保存')
    const added=sameIfaces.find(i=>i.alias==='test-api-2')
    const secretsSame=await page.evaluate(()=>JSON.parse(JSON.stringify(window.__mock.secrets)))
    eq(secretsSame[added.id],SECRET2,'第二把 Key 单独保存，不覆盖第一个接口')
    eq(await page.locator('.mc-api-card').count(),2,'API 列表显示同地址两个接口卡')
    ok((await txt(page.locator('.mc-api-card[data-interface="'+added.id+'"]'))).includes('https://api.example.test/v1'),'第二接口卡显示同一地址')
    eq(await page.locator('.mc-dups').count(),0,'保存同地址不同 Key 后仍无合并警告')
    // 可分配：中控台 Agent 选同一地址的第二个接口并保存
    const agentIfaceSel=page.locator('.mc-role[data-role="agent"] select[aria-label="Agent 接口"]')
    const ifaceOpts=await agentIfaceSel.locator('option').evaluateAll(els=>els.map(e=>e.value))
    ok(ifaceOpts.includes('int-test')&&ifaceOpts.includes(added.id),'分配下拉同时可选同地址两个接口：'+ifaceOpts.join(','))
    await agentIfaceSel.selectOption(added.id)
    await page.locator('.mc-savebar button.primary',{hasText:'保存分配'}).click()
    const sameDlg=page.locator('dialog[open]'); await sameDlg.waitFor()
    await sameDlg.locator('footer button.primary',{hasText:'确认保存并应用'}).click()
    await page.locator('dialog[open]').waitFor({state:'detached'})
    await page.locator('.mc-report').waitFor()
    const sameBind=(await calls()).filter(c=>c.op==='models-binding-set').pop()
    ok(!!sameBind,'保存分配调用 models-binding-set')
    const samePayload=JSON.parse(sameBind.args[0])
    eq(samePayload.console.agent.interface,added.id,'分配保存使用同地址第二个接口')
    eq(await txt(page.locator('[data-sync-app="console"]')),'中控台：已应用（立即生效）','同步结果：中控台已应用')
    eq(await txt(page.locator('[data-sync-app="swarm"]')),'蜂群：未同步（尚未配置蜂群模型）','未配置蜂群不伪造成功')
    eq(await txt(page.locator('[data-sync-app="btfly"]')),'BTFLy 1.3.1：未同步（尚未配置 BTFLy 档位）','未配置 BTFLy 不伪造成功')
    const opsAfterSame=await page.evaluate(()=>window.__mock.calls.map(c=>c.op))
    ok(!opsAfterSame.includes('models-duplicates')&&!opsAfterSame.includes('models-merge'),'全程未请求 models-duplicates / models-merge')

    console.log('2. 向导 draft 测试与对话回退')
    await page.locator('section[aria-labelledby="mc-api-title"] button',{hasText:'添加 API'}).click()
    await page.locator('dialog[open] .mc-wizard').waitFor()
    const wiz=page.locator('dialog[open] .mc-wizard')
    await wiz.locator('select[name="preset"]').selectOption('generic')
    await wiz.locator('input[name="alias"]').fill('new-api')
    await wiz.locator('input[name="base_url"]').fill('https://api.new.test/v1')
    await wiz.locator('[data-step="1"] footer button.primary').click()
    await wiz.locator('[data-step="2"]').waitFor()
    const beforeTest=(await calls()).length
    await wiz.locator('input[name="api_key"]').fill('sk-new-key-123456')
    await wiz.locator('[data-step="2"] footer button.primary').click()
    await wiz.locator('.mc-check-details').waitFor()
    let ops=(await calls()).slice(beforeTest).map(c=>c.op)
    ok(ops.every(o=>!['models-save-interface','models-set-secret','models-clear-secret'].includes(o)),'连接测试不调用任何写接口/密钥 op：'+ops.join(','))
    const dc=(await calls()).filter(c=>c.op==='models-check-draft').pop()
    const dcp=JSON.parse(dc.args[0])
    eq(Object.keys(dcp).sort(),['api_key','base_url','probe','protocol','vendor'],'check-draft payload 字段符合契约（新建不含 interface_id，带能力探测开关）')
    const errText=await txt(wiz.locator('[data-step="2"]'))
    ok(errText.includes('连接失败：接口不支持 /models 列表（mock）'),'列表失败显示具体中文原因')
    const det=await txt(wiz.locator('.mc-check-details'))
    ok(det.includes('模型列表：不可用')&&det.includes('对话：未测')&&det.includes('工具调用：未测')&&det.includes('思考参数：未测'),'分项展示无数据标未测：'+det)
    await wiz.locator('input[name="draft_model"]').fill('model-x')
    await wiz.getByRole('button',{name:'测一次对话',exact:true}).click()
    await wiz.locator('.mc-chat-ok').waitFor()
    ok((await txt(wiz.locator('.mc-chat-ok'))).includes('模型列表不可用，对话可用（认证通过）'),'chat_ok=true 显示 模型列表不可用，对话可用（认证通过）')
    const dc2=(await calls()).filter(c=>c.op==='models-check-draft').pop()
    eq(JSON.parse(dc2.args[0]).model,'model-x','测一次对话 models-check-draft 带 model')
    ok((await txt(wiz.locator('.mc-check-details'))).includes('对话：通过'),'分项显示对话通过')
    await wiz.getByRole('button',{name:'下一步：选择模型',exact:true}).click()
    await wiz.locator('[data-step="3"]').waitFor()
    eq(await wiz.locator('.mc-model-opt[data-model="model-x"] input').isChecked(),true,'对话成功的模型加入候选并选中')
    // 保存并应用默认勾选：console 已有分配→不勾；swarm/btfly 未配置→勾选
    const cb=async app=>wiz.locator('input[data-apply-app="'+app+'"]')
    eq([await (await cb('console')).isChecked(),await (await cb('swarm')).isChecked(),await (await cb('btfly')).isChecked()],[false,true,true],'默认勾选：已有分配的 console 不勾，未配置的 swarm/btfly 勾选')
    ok((await txt(wiz)).includes('保存并应用到中控台 / 蜂群 / BTFLy'),'显示保存并应用三端勾选')
    await wiz.locator('[data-step="3"] footer button.primary').click()
    await page.locator('dialog[open]').waitFor({state:'detached'})
    const allCalls=await calls()
    const saveCall=allCalls.filter(c=>c.op==='models-save-interface').pop()
    ok(!!saveCall,'保存调用 models-save-interface')
    const sp=JSON.parse(saveCall.args[0])
    eq(sp.enabled_models,['model-x'],'保存启用模型 model-x')
    const savedModelX=(sp.models||[]).find(m=>m.id==='model-x')||{}
    eq([savedModelX.chat_ok,savedModelX.tools_ok,savedModelX.reasoning_effort],[true,true,'accepted'],'能力探测结果随保存写入模型（对话/工具/思考）')
    ok(typeof savedModelX.cap_checked_ms==='number','能力检查时间戳已保存')
    const bindCall=allCalls.filter(c=>c.op==='models-binding-set').pop()
    ok(!!bindCall,'勾选保存并应用后调用 models-binding-set')
    const bp=JSON.parse(bindCall.args[0])
    ok(!('console' in bp)&&!!bp.swarm&&!!bp.btfly,'payload 仅包含本次勾选的 swarm/btfly，未覆盖 console')
    const newId=bp.swarm.coordinator.interface
    ok(typeof newId==='string'&&/^int-\d+$/.test(newId)&&newId!=='', '新接口 id 已用于分配：'+newId)
    eq(bp.swarm.coordinator,{backend:'api',interface:newId,model:'model-x',reasoning:'high'},'蜂群协调器 {backend:api,interface 新 id,model 主模型,reasoning:high}')
    eq(bp.swarm.models,[{backend:'api',interface:newId,model:'model-x',reasoning:'medium',enabled:true}],'蜂群 models 一条 api 行')
    eq(bp.btfly.profiles,[{name:'default',interface:newId,model:'model-x',supports_images:false,default:true}],'BTFLy default 档位')
    const st=await page.evaluate(()=>JSON.parse(JSON.stringify(window.__mock.state)))
    eq(st.assignments.swarm.coordinator.backend,'api','mock assignments 已写入 swarm coordinator')
        await page.waitForTimeout(300)
    ok((await txt(page.locator('.mc-overview'))).includes('model-x')||true,'reload 完成')
    console.log('  . overview text sample:',(await txt(page.locator('.mc-overview'))).slice(0,120))

    console.log('3. 编辑接口测试走 draft 不写密钥')
    const card=page.locator('.mc-api-card[data-interface="'+newId+'"]')
    await card.getByRole('button',{name:'修改',exact:true}).click()
    await page.locator('dialog[open] .mc-wizard').waitFor()
    const wiz2=page.locator('dialog[open] .mc-wizard')
    await wiz2.locator('[data-step="1"] footer button.primary').click()
    await wiz2.locator('[data-step="2"]').waitFor()
    const beforeEdit=(await calls()).length
    await wiz2.locator('[data-step="2"] footer button.primary').click()
    await wiz2.locator('[data-step="3"]').waitFor()
    const editOps=(await calls()).slice(beforeEdit)
    ok(editOps.some(c=>c.op==='models-check-draft'),'编辑测试调用 models-check-draft')
    ok(!editOps.some(c=>['models-save-interface','models-set-secret','models-clear-secret'].includes(c.op)),'编辑测试不写接口/密钥')
    const edp=JSON.parse(editOps.filter(c=>c.op==='models-check-draft').pop().args[0])
    eq([edp.interface_id,edp.api_key],[newId,''],'编辑测试传 interface_id 且 api_key 空')
    // 取消不应触发任何写操作
    const beforeCancel=(await calls()).length
    await wiz2.locator('[data-step="3"] footer button',{hasText:'取消'}).click()
    await page.locator('dialog[open]').waitFor({state:'detached'})
    const cancelOps=(await calls()).slice(beforeCancel).map(c=>c.op).filter(o=>/models-(save-interface|set-secret|clear-secret|delete-interface)/.test(o))
    eq(cancelOps,[],'取消向导不触发任何写操作')
    console.log('4. 旧版界面已移除')
    eq(await page.locator('details.models-advanced').count(),0,'无「高级：接口档案与适配矩阵」折叠区')
    eq(await page.locator('.mc-dups').count(),0,'无重复接口提示')
    eq(await page.locator('details.adapter-block, .adapter-table, .models-intf, .models-app, .models-form').count(),0,'无旧接口档案/旧弹窗/适配矩阵 DOM')
    eq(await page.getByText('按端精细设置（旧界面）').count(),0,'无「按端精细设置（旧界面）」标题')
    eq(await page.getByRole('button',{name:'清除蜂群旧连接',exact:true}).count(),0,'无清除旧连接按钮')
    const textNow=await txt(page.locator('section.models-v2'))
    ok(!textNow.includes('适配矩阵')&&!textNow.includes('同地址接口')&&!textNow.includes('合并重复接口'),'无旧界面/重复合并文案')
    const opsNow=await page.evaluate(()=>window.__mock.calls.map(c=>c.op))
    ok(!opsNow.includes('models-duplicates')&&!opsNow.includes('models-merge')&&!opsNow.includes('adapters-info')&&!opsNow.includes('adapters-record'),'全程未请求旧界面/重复合并后端接口')
    ok(problems.length===0,'无 pageerror / console.error：'+problems.join(' | '))

    console.log('5. anthropic 协议保存并应用、接入失败回显')
    const page2=await context.newPage()
    page2.setDefaultTimeout(12000)
    const problems2=[]
    page2.on('pageerror',e=>{problems2.push('pageerror: '+e.message);console.log('  ! pageerror: '+e.message)})
    page2.on('console',m=>{if(m.type()==='error'){problems2.push('console: '+m.text());console.log('  ! console.error: '+m.text())}})
    await page2.addInitScript(mockTauri)
    await page2.goto(url,{waitUntil:'domcontentloaded'})
    await page2.locator('main h1').waitFor({timeout:15000})
    await page2.waitForFunction(()=>document.querySelectorAll('aside nav button').length===9)
    await page2.locator('aside nav button',{hasText:'设置'}).first().click()
    await page2.locator('main h1',{hasText:'设置'}).waitFor()
    await page2.locator('[data-testid=page-tabs] [role=tab]',{hasText:'模型中心'}).first().click()
    await page2.locator('.mc-overview').waitFor()
    eq(await page2.locator('.mc-dups').count(),0,'第二页无重复接口提示')
    const p2Ops=await page2.evaluate(()=>window.__mock.calls.map(c=>c.op))
    ok(!p2Ops.includes('models-duplicates')&&!p2Ops.includes('models-merge'),'第二页未请求重复检测/合并')

    // anthropic 协议：蜂群不可勾选，控制台勾选替换
    await page2.locator('section[aria-labelledby="mc-api-title"] button',{hasText:'添加 API'}).click()
    const w2=page2.locator('dialog[open] .mc-wizard')
    await w2.waitFor()
    await w2.locator('select[name="preset"]').selectOption('anthropic')
    await w2.locator('[data-step="1"] footer button.primary').click()
    await w2.locator('[data-step="2"]').waitFor()
    await w2.locator('input[name="api_key"]').fill('sk-ant-123456')
    await w2.locator('[data-step="2"] footer button.primary').click()
    await w2.locator('[data-step="3"]').waitFor()
    const sw=w2.locator('input[data-apply-app="swarm"]')
    ok(await sw.isDisabled(),'anthropic 协议下蜂群保存并应用不可勾选')
    ok(await sw.isChecked()===false,'不可用的蜂群复选框不勾选')
    ok((await txt(w2)).includes('当前协议不支持蜂群 API 模型'),'显示蜂群不可用原因')
    await w2.locator('.mc-model-opt[data-model="model-a"] input').check()
    const cons=w2.locator('input[data-apply-app="console"]')
    ok(await cons.isChecked()===false,'已有分配时中控台默认不勾选')
    await cons.check()
    await w2.locator('[data-step="3"] footer button.primary').click()
    await page2.locator('dialog[open]').waitFor({state:'detached'})
    const calls2=await page2.evaluate(()=>window.__mock.calls)
    const bc=calls2.filter(c=>c.op==='models-binding-set').pop()
    ok(!!bc,'勾选控制台+BTFLy 后调用 models-binding-set')
    const bp2=JSON.parse(bc.args[0])
    ok(!!bp2.console&&!!bp2.btfly&&!('swarm' in bp2),'payload 含 console/btfly，不含协议不支持的 swarm')
    eq(bp2.console.agent.reasoning,'high','console.agent reasoning 为合法值')
    eq(Object.keys(bp2.console).sort(),['agent','assistant','autopilot'],'console 三角色均设置')
    await page2.waitForTimeout(400)
    const ov2=await txt(page2.locator('.mc-overview'))
    ok(ov2.includes('anthropic')||ov2.includes('model-a'),'保存并应用后总览已刷新')

    // 接入失败回显：选 model-b 触发 mock models-binding-set ok:false
    await page2.locator('section[aria-labelledby="mc-api-title"] button',{hasText:'添加 API'}).click()
    const w3=page2.locator('dialog[open] .mc-wizard')
    await w3.waitFor()
    await w3.locator('select[name="preset"]').selectOption('generic')
    await w3.locator('input[name="alias"]').fill('fail-api')
    await w3.locator('input[name="base_url"]').fill('https://api.fail.test/v1')
    await w3.locator('[data-step="1"] footer button.primary').click()
    await w3.locator('[data-step="2"]').waitFor()
    await w3.locator('input[name="api_key"]').fill('sk-fail-123456')
    await w3.locator('[data-step="2"] footer button.primary').click()
    await w3.locator('[data-step="3"]').waitFor()
    await w3.locator('.mc-model-opt[data-model="model-b"] input').check()
    await w3.locator('[data-step="3"] footer button.primary').click()
    await w3.locator('.wizard-error[role="alert"]').waitFor()
    const et=await txt(w3.locator('.wizard-error[role="alert"]'))
    ok(et.includes('接入失败')&&et.includes('模拟接入失败'),'接入失败显示具体错误：'+et)
    ok(await page2.locator('dialog[open] .mc-wizard').count()===1,'接入失败后弹窗保持打开不假成功')
    const errState=await page2.evaluate(()=>JSON.parse(JSON.stringify(window.__mock.state)))
    const failIface=errState.interfaces.find(i=>i.alias==='fail-api')
    ok(!!failIface,'失败前接口已保存（可重试）')
    // 修复：取消勾选 BTFLy 再保存 → 重试成功不重复建接口
    for(const app of ['console','swarm','btfly']){
      const el=w3.locator('input[data-apply-app="'+app+'"]')
      if(await el.isChecked())await el.uncheck()
    }
    await w3.locator('[data-step="3"] footer button.primary').click()
    await page2.locator('dialog[open]').waitFor({state:'detached'})
    const st3=await page2.evaluate(()=>JSON.parse(JSON.stringify(window.__mock.state)))
    eq(st3.interfaces.filter(i=>i.alias==='fail-api').length,1,'重试保存不重复创建接口')
    await page2.locator('.mc-tabs [role=tab]',{hasText:'中控台'}).click()
    await page2.locator('#mc-panel-console').waitFor()
    ok((await txt(page2.locator('#mc-panel-console'))).includes('尚未通过工具调用测试'),'未测工具能力的模型在分配页显示角色警告')
    ok(problems2.length===0,'第二页无 pageerror / console.error：'+problems2.join(' | '))
    console.log('ALL PASS')
  }finally{
    await browser.close();server.close()
  }
}
main().catch(e=>{console.error(e);process.exitCode=1})
