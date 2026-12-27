// 模型中心 v2 真实浏览器交互验收（Tauri mock；对构建产物 ui/dist，不依赖后端进程）。
// 用法：PW_CORE=<playwright-core 所在目录> node tools/check_model_center_v2.cjs
// 覆盖：
//  1) 三端接入总览（mock models-info 含已有接口 int-test / 测试接口 / enabled_models=[model-a,model-b] / console 已绑定 model-a）；
//  2) 三步添加 API：预设与通用、连接测试、多选 model-a/model-b、保存 payload（enabled_models+models）、Key 不写 localStorage；
//  3) 三端分配 Tabs：中控台三用途（agent/assistant/autopilot）、蜂群多行（api/claude-sdk/codex + 添加/删除行）、
//     协调器含 api/basic/claude/codex/claude_code（默认 deepseek-flash、思考深度保留、保存 payload 与 coordinatorOf 回显往返）；
//     BTFLy 多档位（恰一个默认、思考深度禁用且提示不支持）；保存并应用 → models-binding-set payload 校验 + 真实同步结果 + 需重启提示；
//  4) 重复接口提示与旧版界面（接口档案/按端精细设置/适配矩阵）已移除，且不请求 models-duplicates/models-merge/adapters-*；
//  5) 1280x800 无横向溢出、控制台错误 0；
//  6) 截图输出 target/model-center-v2-qa。
const fs=require('node:fs'),path=require('node:path'),http=require('node:http'),assert=require('node:assert/strict')

const root=path.resolve(__dirname,'..'),dist=path.join(root,'ui','dist'),out=path.join(root,'target','model-center-v2-qa')
const VIEWPORT={width:1280,height:800}
const SECRET='sk-test-secret-12345'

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
    // 与真实后端 models-binding-set 一致：返回 results/bindings/warnings，不返回 apply/status。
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
      case 'models-check-draft':{
        const p=parse(args[0])
        const saved=p.interface_id?findIface(p.interface_id):null
        const key=String(p.api_key||'')
        if(!key&&!(saved&&saved.has_secret))return {ok:false,class:'auth',label:'认证失败',list_ok:false,chat_ok:false,models_found:0,models:[],http_status:401,detail:'鉴权失败（mock：未提供 Key）'}
        if(!p.model)return {ok:true,class:'ok',label:'连接正常',list_ok:true,chat_ok:false,models_found:3,models:[{id:'model-a',name:'Model A'},{id:'model-b'},{id:'model-c'}],http_status:200,latency_ms:32,detail:''}
        return {ok:true,class:'ok',label:'对话可用',list_ok:false,chat_ok:true,models_found:0,models:[],http_status:404,chat_status:200,latency_ms:35,detail:'模型列表不可用，对话可用',note:'模型列表不可用，对话可用'}
      }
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
      case 'models-binding-set':return bindingSet(parse(args[0]))
      case 'models-binding-apply':return bindingSet({})
      case 'models-preview-apply':return {app:args[0]||'swarm',env_path:'C:\\Mock\\.env',exists:false,changes:[],unknown_lines_kept:true}
      case 'models-apply':return {ok:true,changed:[],backup:null,status:{state:'saved',label:'已保存'}}
      case 'models-undo':return {ok:true}
      case 'models-balance':{
        const opt=args[0]?parse(args[0]):{}
        mock.balanceCalls=(mock.balanceCalls||0)+1
        if(opt.force===true)mock.balanceForce=(mock.balanceForce||0)+1
        return {ok:true,now_ms:Date.now(),ttl_ms:600000,wallets:[{provider:'deepseek',provider_label:'DeepSeek',aliases:['测试接口'],status:'ok',status_label:'可用',key_fp:'mock1234',source:'自动识别',balances:[{currency:'CNY',total:'12.34',topped_up:'10.00',granted:'2.34'}],low_balance:false,cached:false,endpoint:'https://api.deepseek.com/user/balance'}]}
      }
      case 'models-probe-batch':{
        const opt=args[0]?parse(args[0]):{}
        if(opt.confirm===true){
          mock.probeConfirm=(mock.probeConfirm||0)+1
          return {ok:true,count:1,limit:20,remaining:0,succeeded:1,failed:0,updated:1,results:[{interface_id:'int-test',alias:'测试接口',model:'model-a',ok:true,tools_ok:true,detail:'工具调用验证通过'}],skipped:[]}
        }
        mock.probeDry=(mock.probeDry||0)+1
        return {ok:true,dry_run:true,count:1,limit:20,remaining:0,candidates:[{interface_id:'int-test',alias:'测试接口',model:'model-a',vendor:'deepseek',reason:'尚未探测'}],skipped:[],notice:'尚未发送任何请求，需你确认后才会发送。'}
      }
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
  assert.ok(fs.existsSync(path.join(dist,'index.html')),'缺少 ui/dist/index.html，请先在 ui/ 运行 npm run build')
  fs.mkdirSync(out,{recursive:true})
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
  let passed=0
  const ok=(cond,msg)=>{assert.ok(cond,msg);passed+=1;console.log('  ✓ '+msg)}
  const eq=(actual,expected,msg)=>{assert.deepStrictEqual(actual,expected,msg);passed+=1;console.log('  ✓ '+msg)}
  const txt=async loc=>squish(await loc.innerText())
  const calls=()=>page.evaluate(()=>window.__mock.calls)
  const mockState=()=>page.evaluate(()=>JSON.parse(JSON.stringify(window.__mock.state)))
  const shot=name=>page.screenshot({path:path.join(out,name)})
  const overflow=()=>page.evaluate(()=>{
    const bad=[]
    const check=(name,el,force)=>{if(!el)return;if(!force&&getComputedStyle(el).overflowX!=='visible')return;if(el.scrollWidth>el.clientWidth+1)bad.push(name+'('+el.scrollWidth+'>'+el.clientWidth+')')}
    check('document',document.documentElement,true);check('body',document.body,true);check('main',document.querySelector('main'),true)
    const sels=['.top','.models-v2','.mc-overview','.mc-ov-card','.mc-ov-row-main','.mc-global','.mc-api-list','.mc-api-card','.mc-assign','.mc-tabpanel','.mc-role','.mc-role-grid','.mc-swarm-rows','.mc-swarm-row','.mc-coord','.mc-coord-grid','.mc-btfly-rows','.mc-btfly-row','.mc-btfly-grid','.mc-tabs','.mc-sec-head','.mc-savebar','.mc-report','.mc-summary','.mc-wizard','.mc-wizard-form','.mc-model-grid','.mc-models-head','.mc-manual','.mc-selected','dialog[open]']
    for(const s of sels)document.querySelectorAll(s).forEach((el,i)=>check(s+'['+i+']',el))
    return bad
  })
  const checkOverflow=async label=>{const bad=await overflow();ok(bad.length===0,'1280x800 无横向溢出 · '+label+(bad.length?'：'+bad.join(', '):''))}
  const storageDump=()=>page.evaluate(()=>{const dump={local:{},session:{}};for(let i=0;i<localStorage.length;i++){const k=localStorage.key(i);dump.local[k]=localStorage.getItem(k)}for(let i=0;i<sessionStorage.length;i++){const k=sessionStorage.key(i);dump.session[k]=sessionStorage.getItem(k)}return dump})
  const secretInStorage=async()=>{const dump=await storageDump();return JSON.stringify(dump).includes(SECRET)||Object.keys(dump.local).concat(Object.keys(dump.session)).some(k=>/secret|api[-_]?key/i.test(k))}
  const wiz=()=>page.locator('dialog[open] .mc-wizard')
  const mcTab=label=>page.locator('.mc-tabs [role=tab]',{hasText:label})
  const roleRow=key=>page.locator('.mc-role[data-role="'+key+'"]')
  const swarmRow=i=>page.locator('.mc-swarm-row[data-row="'+i+'"]')
  const btflyRow=i=>page.locator('.mc-btfly-row[data-profile="'+i+'"]')
  const card=app=>page.locator('.mc-ov-card[data-app="'+app+'"]')

  try{
    await page.goto(url,{waitUntil:'domcontentloaded'})
    await page.locator('main h1').waitFor({timeout:15000})
    await page.waitForFunction(()=>document.querySelectorAll('aside nav button').length===9)
    await page.locator('aside nav button',{hasText:'设置'}).first().click()
    await page.locator('main h1',{hasText:'设置'}).waitFor()
    await page.locator('[data-testid=page-tabs] [role=tab]',{hasText:'模型中心'}).first().click()
    await page.locator('section.models-v2 h2',{hasText:'模型与接口'}).waitFor()
    await page.locator('.mc-overview').waitFor()

    // ------------------------------------------------------------------
    console.log('1. 三端接入总览（mock models-info：int-test / 测试接口 / console 已绑定 model-a）')
    eq(await page.locator('.mc-ov-card').evaluateAll(els=>els.map(e=>e.dataset.app)),['console','swarm','btfly'],'总览三张卡顺序：中控台 / 蜂群 / BTFLy')
    eq(await txt(card('console').locator('.mc-ov-head .mc-pill')),'已配置','中控台卡状态=已配置')
    const agentRow=txt(card('console').locator('.mc-ov-row[data-role="agent"]'))
    const agentText=await agentRow
    ok(agentText.includes('测试接口')&&agentText.includes('model-a')&&agentText.includes('思考深度 关'),'中控台 Agent 行显示 测试接口 · model-a · 思考深度 关：'+agentText)
    for(const k of ['assistant','autopilot']){
      const t=await txt(card('console').locator('.mc-ov-row[data-role="'+k+'"]'))
      ok(t.includes('未配置 · 点击「修改」选择接口与模型'),'中控台 '+k+' 行未配置占位：'+t)
    }
    eq(await txt(card('swarm').locator('.mc-ov-head .mc-pill')),'未配置','蜂群卡状态=未配置')
    const swarmText=await txt(card('swarm'))
    ok(swarmText.includes('未配置并行模型'),'蜂群卡显示未配置并行模型')
    ok(swarmText.includes('协调器')&&swarmText.includes('API 模型')&&swarmText.includes('未配置')&&swarmText.includes('点击「修改」选择 API 模型'),'蜂群卡协调器默认 API 模型 · 未配置（不默认 Claude CLI）：'+swarmText)
    eq(await txt(card('btfly').locator('.mc-ov-head .mc-pill')),'未配置','BTFLy 卡状态=未配置')
    const btflyText=await txt(card('btfly'))
    ok(btflyText.includes('default')&&btflyText.includes('默认'),'BTFLy 卡显示默认档位 default（默认标记）')
    const globalText=await txt(page.locator('.mc-global'))
    ok(globalText.includes('已保存')&&globalText.includes('当前展示的是已保存的模型接入'),'全局状态条显示已保存：'+globalText.slice(0,60))
    const apiCard=page.locator('.mc-api-card[data-interface="int-test"]')
    ok(await apiCard.count()===1,'API 接入列表显示已有接口 int-test')
    const apiText=await txt(apiCard)
    ok(apiText.includes('测试接口')&&apiText.includes('已启用')&&apiText.includes('密钥已保存'),'接口卡显示 测试接口 / 已启用 / 密钥已保存')
    ok(apiText.includes('https://api.example.test/v1')&&apiText.includes('已启用模型（2）'),'接口卡显示地址与已启用模型（2）')
    eq(await apiCard.locator('.mc-chip').allInnerTexts().then(list=>list.map(squish)),['model-a ★','model-b'],'接口卡已启用模型 chips：model-a（收藏★）/ model-b')
    ok(await secretInStorage()===false,'初始 localStorage/sessionStorage 不含本次测试 Key')
    ok(await page.locator('.mc-dups').count()===0,'初始页面无「发现 N 组同地址接口」提示')
    const initOps=(await calls()).map(c=>c.op)
    ok(!initOps.includes('models-duplicates')&&!initOps.includes('adapters-info'),'加载模型中心不请求 models-duplicates / adapters-info：'+initOps.join(','))
    await checkOverflow('接入总览')
    await shot('01-overview.png')
    await page.locator('.mc-api-list').scrollIntoViewIfNeeded()
    await shot('01b-api-list.png')
    await page.locator('.mc-overview').scrollIntoViewIfNeeded()

    // ------------------------------------------------------------------
    console.log('1b. 余额自动查询 / 模型能力批量探测（V-P1-15 / V-P1-17 mock 状态）')
    const balanceSec=page.locator('.mc-balance-sec')
    await balanceSec.waitFor()
    await balanceSec.locator('.mc-balance-card[data-balance-provider="deepseek"]').waitFor()
    const balanceText=await txt(balanceSec)
    ok(balanceText.includes('DeepSeek')&&balanceText.includes('CNY 12.34')&&balanceText.includes('充值 10.00 · 赠送 2.34'),'余额卡显示供应商/余额/充值赠送：'+balanceText.slice(0,160))
    ok(await balanceSec.locator('.mc-balance-card.level-ok').count()===1,'余额正常状态徽标 level-ok')
    ok(balanceText.includes('尚未保存任何接口档案')===false,'有余额结果时不显示空态')
    await balanceSec.locator('button',{hasText:'刷新余额'}).click()
    await page.waitForFunction(()=>window.__mock.balanceForce>=1)
    ok((await page.evaluate(()=>window.__mock.balanceForce))>=1,'刷新余额调用 models-balance {force:true}')
    await page.locator('button',{hasText:'一键探测未测接口'}).click()
    const probeDlg=page.locator('dialog[open]')
    await probeDlg.waitFor()
    ok((await txt(probeDlg)).includes('确认探测模型能力')&&(await txt(probeDlg)).includes('测试接口')&&(await txt(probeDlg)).includes('model-a'),'能力探测先显示 dry-run 候选')
    ok((await page.evaluate(()=>window.__mock.probeDry))>=1,'dry-run 调用 models-probe-batch {}')
    await probeDlg.locator('button',{hasText:'确认探测'}).click()
    await page.locator('dialog[open] h2',{hasText:'能力探测结果'}).waitFor()
    const probeText=await txt(page.locator('dialog[open]'))
    ok(probeText.includes('成功 1')&&probeText.includes('工具调用已验证'),'探测结果回填显示成功 1 / 工具调用已验证：'+probeText.slice(0,160))
    ok((await page.evaluate(()=>window.__mock.probeConfirm))>=1,'确认后才发送 models-probe-batch {confirm:true}')
    await page.locator('dialog[open] footer button',{hasText:'关闭'}).click()
    await page.locator('dialog[open]').waitFor({state:'detached'})

    // ------------------------------------------------------------------
    console.log('2. 三步添加 API（预设 → 通用 + Key 测试 → 多选模型保存）')
    await page.locator('section[aria-labelledby="mc-api-title"] button',{hasText:'添加 API'}).click()
    await page.locator('dialog[open]').waitFor()
    await wiz().locator('[data-step="1"]').waitFor()
    ok(await wiz().locator('.wizard-steps li').count()===3,'向导显示三步（服务商 / 连接测试 / 选择模型）')
    await wiz().locator('select[name="preset"]').selectOption('deepseek')
    ok(await wiz().locator('input[name="alias"]').inputValue()==='deepseek','选预设 deepseek 自动填别名 deepseek')
    ok(await wiz().locator('input[name="base_url"]').inputValue()==='https://api.deepseek.com/v1','选预设 deepseek 自动填 Base URL')
    await wiz().locator('select[name="preset"]').selectOption('generic')
    ok(await wiz().locator('input[name="base_url"]').inputValue()==='','选通用预设后 Base URL 清空可自填')
    await wiz().locator('input[name="alias"]').fill('new-api')
    await wiz().locator('input[name="base_url"]').fill('https://api.new.test/v1')
    await wiz().locator('[data-step="1"] footer button.primary').click()
    await wiz().locator('[data-step="2"]').waitFor()
    const step2Inputs=await wiz().locator('[data-step="2"] input').evaluateAll(els=>els.map(e=>({name:e.name,type:e.type,value:e.value,readOnly:e.readOnly})))
    ok(step2Inputs[0].readOnly&&step2Inputs[0].value==='new-api'&&step2Inputs[1].readOnly&&step2Inputs[1].value==='https://api.new.test/v1','第 2 步别名与地址只读回显')
    ok(step2Inputs[2].name==='api_key'&&step2Inputs[2].type==='password'&&!step2Inputs[2].readOnly,'第 2 步 API Key 为密码框')
    await wiz().locator('input[name="api_key"]').fill(SECRET)
    await wiz().locator('[data-step="2"] footer button.primary').click()
    await wiz().locator('[data-step="3"]').waitFor({timeout:8000})
    ok(true,'测试并获取模型成功 → 进入第 3 步选择模型')
    const afterTest=await calls()
    const writeOps=afterTest.filter(c=>['models-save-interface','models-set-secret','models-clear-secret'].includes(c.op))
    eq(writeOps.length,0,'连接测试阶段不临时保存接口/密钥（不触发 models-save-interface / models-set-secret / models-clear-secret）')
    const draftCall=afterTest.filter(c=>c.op==='models-check-draft').pop()
    ok(!!draftCall,'连接测试走 models-check-draft')
    const draftPayload=JSON.parse(draftCall.args[0])
    ok(draftPayload.api_key===SECRET&&draftPayload.base_url==='https://api.new.test/v1'&&draftPayload.vendor==='custom'&&draftPayload.protocol==='openai-chat','draft 测试 payload 携带本次 Key/地址/协议')
    eq(await page.evaluate(()=>window.__mock.secrets),{},'测试不落盘：mock 密钥存储仍为空')
    const optIds=await wiz().locator('.mc-model-opt').evaluateAll(els=>els.map(e=>e.dataset.model))
    eq(optIds,['model-a','model-b','model-c'],'第 3 步候选模型来自 models-check-draft：model-a / model-b / model-c')
    await wiz().locator('.mc-model-opt[data-model="model-a"] input[type=checkbox]').check()
    await wiz().locator('.mc-model-opt[data-model="model-b"] input[type=checkbox]').check()
    eq(await wiz().locator('.mc-model-opt.selected').count(),2,'多选两个模型高亮计 2')
    eq(await txt(wiz().locator('.mc-selected > small')),'已选 2 个模型：','已选计数 2')
    eq(await wiz().locator('.mc-selected .mc-chip').evaluateAll(els=>els.map(e=>e.childNodes[0].textContent.trim())),['model-a','model-b'],'已选 chips：model-a / model-b')
    ok(await wiz().locator('.mc-model-opt[data-model="model-c"] input').isChecked()===false,'model-c 未选中')
    ok(await page.evaluate(s=>!document.documentElement.innerHTML.includes(s),SECRET),'页面 DOM 不含明文 Key')
    await checkOverflow('添加 API · 第 3 步多选模型')
    await shot('02-api-multiselect.png')
    for(const app of ['console','swarm','btfly']){
      const cb=wiz().locator('input[data-apply-app="'+app+'"]')
      ok(await cb.count()===1,'第 3 步有「保存并应用到 '+app+'」复选框')
      if(await cb.isChecked())await cb.uncheck()
    }
    ok(await wiz().locator('input[data-apply-app]:checked').count()===0,'测试关闭全部「保存并应用」勾选，仅保存接口')
    await wiz().locator('[data-step="3"] footer button.primary').click()
    await page.locator('dialog[open]').waitFor({state:'detached'})
    const saveCalls=(await calls()).filter(c=>c.op==='models-save-interface').map(c=>JSON.parse(c.args[0]))
    const finalApi=saveCalls[saveCalls.length-1]
    const secretCall=(await calls()).filter(c=>c.op==='models-set-secret'&&c.args[1]===SECRET).pop()
    ok(!!secretCall&&/^int-\d+$/.test(secretCall.args[0]),'保存时由后台生成接口 id 并经 models-set-secret 单独提交密钥：'+(secretCall?secretCall.args[0]:'无'))
    const tempId=secretCall?secretCall.args[0]:''
    eq(await page.evaluate(()=>window.__mock.secrets),{[tempId]:SECRET},'保存时才写入独立密钥存储')
    ok(finalApi.alias==='new-api'&&finalApi.base_url==='https://api.new.test/v1'&&finalApi.vendor==='custom'&&finalApi.protocol==='openai-chat'&&finalApi.preset==='generic','保存 payload：alias/base_url/vendor/protocol/preset 正确')
    eq([...(finalApi.enabled_models||[])].sort(),['model-a','model-b'],'保存 payload enabled_models=[model-a, model-b]')
    eq((finalApi.models||[]).map(m=>m.id).sort(),['model-a','model-b'],'保存 payload models 数组含 model-a / model-b')
    ok(!('has_secret' in finalApi)&&!JSON.stringify(finalApi).includes(SECRET),'保存 payload 不含 has_secret 与明文 Key')
    ok(await secretInStorage()===false,'保存后 localStorage/sessionStorage 不含 Key（无 secret/api_key 键）')
    ok(await page.locator('.mc-api-card').count()===2,'保存后 API 列表共 2 张接口卡')
    const newCard=page.locator('.mc-api-card[data-interface="'+tempId+'"]')
    const newCardText=await txt(newCard)
    ok(newCardText.includes('new-api')&&newCardText.includes('已启用模型（2）')&&newCardText.includes('model-a')&&newCardText.includes('model-b'),'新接口卡显示 new-api 与 2 个已启用模型')
    ok(newCardText.includes('密钥已保存'),'新接口卡显示密钥已保存')

    // ------------------------------------------------------------------
    console.log('3. 三端分配 Tabs')
    eq(await page.locator('.mc-tabs [role=tab]').allInnerTexts().then(list=>list.map(squish)),['中控台','蜂群','BTFLy'],'分配 Tabs：中控台 / 蜂群 / BTFLy')
    ok(await mcTab('中控台').getAttribute('aria-selected')==='true','默认选中中控台')
    eq(await roleRow('agent').locator('select[aria-label="Agent 接口"]').inputValue(),'int-test','中控台 Agent 初始接口 int-test')
    eq(await roleRow('agent').locator('select[aria-label="Agent 模型"]').inputValue(),'model-a','中控台 Agent 初始模型 model-a')
    eq(await roleRow('agent').locator('select[aria-label="Agent 思考深度"]').inputValue(),'off','中控台 Agent 初始思考深度 关')
    await roleRow('agent').locator('select[aria-label="Agent 模型"]').selectOption('model-b')
    await roleRow('agent').locator('select[aria-label="Agent 思考深度"]').selectOption('high')
    await roleRow('assistant').locator('select[aria-label="AI 调度建议 接口"]').selectOption('int-test')
    eq(await roleRow('assistant').locator('select[aria-label="AI 调度建议 模型"]').inputValue(),'model-a','选择接口后 AI 调度建议 自动带出收藏模型 model-a')
    await roleRow('assistant').locator('select[aria-label="AI 调度建议 模型"]').selectOption('model-b')
    await roleRow('assistant').locator('select[aria-label="AI 调度建议 思考深度"]').selectOption('medium')
    await roleRow('autopilot').locator('select[aria-label="AI 自动值守 接口"]').selectOption('int-test')
    await roleRow('autopilot').locator('select[aria-label="AI 自动值守 模型"]').selectOption('model-a')
    await roleRow('autopilot').locator('select[aria-label="AI 自动值守 思考深度"]').selectOption('low')
    ok((await txt(page.locator('.mc-dirty'))).includes('有未保存的分配修改'),'修改后出现「有未保存的分配修改」')
    ok(await page.locator('.mc-problems').count()===0,'中控台配置无校验问题')
    await checkOverflow('分配 · 中控台')
    await page.locator('.mc-assign').scrollIntoViewIfNeeded()
    await shot('03-assign-console.png')

    // 蜂群
    await mcTab('蜂群').click()
    await page.locator('#mc-panel-swarm').waitFor()
    ok(await page.locator('.mc-swarm-row').count()===0&&(await txt(page.locator('#mc-panel-swarm'))).includes('尚未配置并行模型'),'蜂群初始无并行模型行 + 空态提示')
    const addSwarm=page.locator('#mc-panel-swarm .mc-add-actions button',{hasText:'添加模型'})
    await addSwarm.click()
    eq(await page.locator('.mc-swarm-row').count(),1,'添加模型 → 1 行')
    eq(await swarmRow(0).locator('select[aria-label="蜂群并行模型 1 来源"]').inputValue(),'api:int-test','第 1 行默认来源 API · int-test')
    eq(await swarmRow(0).locator('select[aria-label="蜂群并行模型 1 模型"]').inputValue(),'model-a','第 1 行默认模型 model-a')
    eq(await swarmRow(0).locator('select[aria-label="蜂群并行模型 1 思考深度"]').inputValue(),'medium','第 1 行默认思考深度 中')
    eq(await swarmRow(0).locator('input[aria-label="蜂群并行模型 1 启用"]').isChecked(),true,'第 1 行默认启用')
    const srcOpts=await swarmRow(0).locator('select[aria-label="蜂群并行模型 1 来源"] option').evaluateAll(els=>els.map(e=>e.value))
    ok(srcOpts.includes('api:int-test')&&srcOpts.includes('api:'+tempId)&&srcOpts.includes('claude-sdk')&&srcOpts.includes('codex'),'来源选项含已接入 API（int-test / '+tempId+'）与 claude-sdk / codex：'+srcOpts.join(','))
    await swarmRow(0).locator('select[aria-label="蜂群并行模型 1 模型"]').selectOption('model-b')
    await swarmRow(0).locator('select[aria-label="蜂群并行模型 1 思考深度"]').selectOption('high')

    await addSwarm.click()
    eq(await page.locator('.mc-swarm-row').count(),2,'再次添加 → 2 行')
    await swarmRow(1).locator('select[aria-label="蜂群并行模型 2 来源"]').selectOption('claude-sdk')
    eq(await swarmRow(1).locator('input[aria-label="蜂群并行模型 2 模型"]').inputValue(),'claude-opus-4-6','第 2 行切 claude-sdk → 模型输入默认 claude-opus-4-6')
    ok(await swarmRow(1).locator('select[aria-label="蜂群并行模型 2 模型"]').count()===0,'claude-sdk 行模型为文本输入而非下拉')
    await swarmRow(1).locator('select[aria-label="蜂群并行模型 2 思考深度"]').selectOption('max')

    await addSwarm.click()
    eq(await page.locator('.mc-swarm-row').count(),3,'第三次添加 → 3 行')
    await swarmRow(2).locator('select[aria-label="蜂群并行模型 3 来源"]').selectOption('codex')
    eq(await swarmRow(2).locator('input[aria-label="蜂群并行模型 3 模型"]').inputValue(),'gpt-5.4','第 3 行切 codex → 模型输入默认 gpt-5.4')
    await swarmRow(2).locator('select[aria-label="蜂群并行模型 3 思考深度"]').selectOption('high')

    await addSwarm.click()
    eq(await page.locator('.mc-swarm-row').count(),4,'添加第 4 行（用于删除验证）')
    await swarmRow(3).locator('button[aria-label="删除并行模型 4"]').click()
    eq(await page.locator('.mc-swarm-row').count(),3,'删除第 4 行 → 回到 3 行')
    await swarmRow(2).locator('button[aria-label="上移并行模型 3"]').click()
    eq(await swarmRow(1).locator('select[aria-label="蜂群并行模型 2 来源"]').inputValue(),'codex','上移第 3 行 → codex 行变为第 2 行')
    await swarmRow(1).locator('button[aria-label="下移并行模型 2"]').click()
    eq(await swarmRow(1).locator('select[aria-label="蜂群并行模型 2 来源"]').inputValue(),'claude-sdk','下移第 2 行 → claude-sdk 行复位')

    const coordOpts=await page.locator('select[aria-label="蜂群协调器后端"] option').evaluateAll(els=>els.map(e=>({v:e.value,t:(e.textContent||'').trim()})))
    eq(coordOpts.map(o=>o.v),['api','basic','claude','codex','claude_code'],'协调器后端含 API 模型 / 基础规则 / Claude CLI / Codex CLI / Claude Code 国产模型')
    ok(coordOpts[0].t.includes('API 模型')&&coordOpts[0].t.includes('推荐'),'首选文案：API 模型（推荐）')
    ok(coordOpts.some(o=>o.t.includes('Claude CLI')&&o.t.includes('需登录'))&&coordOpts.some(o=>o.t.includes('Codex CLI')&&o.t.includes('需登录')),'旧 CLI 选项保留并标明需登录官方账号')
    eq(await page.locator('select[aria-label="蜂群协调器后端"]').inputValue(),'api','协调器默认 API 模型')
    await page.locator('select[aria-label="蜂群协调器接口"]').selectOption('int-test')
    eq(await page.locator('select[aria-label="蜂群协调器模型"]').inputValue(),'model-a','协调器选接口后默认收藏模型 model-a')
    await page.locator('select[aria-label="蜂群协调器模型"]').selectOption('model-b')
    eq(await page.locator('select[aria-label="蜂群协调器思考深度"]').inputValue(),'high','协调器思考深度 高')
    await page.locator('select[aria-label="蜂群协调器后端"]').selectOption('basic')
    ok(await page.locator('[aria-label="蜂群协调器接口"]').count()===0&&await page.locator('input[aria-label="蜂群协调器模型"]').count()===0&&await page.locator('select[aria-label="蜂群协调器模型"]').count()===0,'基础规则协调器不显示接口/模型')
    ok((await txt(page.locator('.mc-coord'))).includes('基础规则协调器不使用模型')&&(await txt(page.locator('.mc-coord'))).includes('不读 trace'),'基础规则说明可见')
    await page.locator('select[aria-label="蜂群协调器后端"]').selectOption('claude')
    eq(await page.locator('input[aria-label="蜂群协调器模型"]').inputValue(),'claude-opus-4-6','协调器切 claude → 默认模型 claude-opus-4-6')
    eq(await page.locator('input[aria-label="蜂群协调器模型"]').getAttribute('placeholder'),'默认 claude-opus-4-6','协调器切 claude → 占位提示 默认 claude-opus-4-6')
    await page.locator('select[aria-label="蜂群协调器后端"]').selectOption('codex')
    eq(await page.locator('input[aria-label="蜂群协调器模型"]').inputValue(),'gpt-5.4','协调器切 codex → 默认模型 gpt-5.4')
    eq(await page.locator('input[aria-label="蜂群协调器模型"]').getAttribute('placeholder'),'默认 gpt-5.4','协调器切 codex → 占位提示 默认 gpt-5.4')
    await page.locator('select[aria-label="蜂群协调器后端"]').selectOption('claude_code')
    eq(await page.locator('select[aria-label="蜂群协调器后端"]').inputValue(),'claude_code','协调器下拉选择 claude_code 生效（不再被提前 return 忽略）')
    eq(await page.locator('input[aria-label="蜂群协调器模型"]').inputValue(),'deepseek-flash','协调器切 claude_code → 默认模型 deepseek-flash')
    eq(await page.locator('input[aria-label="蜂群协调器模型"]').getAttribute('placeholder'),'默认 deepseek-flash','协调器切 claude_code → 占位提示 默认 deepseek-flash')
    ok(await page.locator('input[aria-label="蜂群协调器模型"]').isEditable(),'claude_code 协调器模型可手动编辑')
    const ccOpts=await page.locator('#mc-coordinator-models option').evaluateAll(els=>els.map(e=>e.value))
    ok(ccOpts.includes('deepseek-flash')&&ccOpts.includes('deepseek-chat')&&ccOpts.includes('deepseek-reasoner'),'claude_code 模型建议列表含 deepseek-flash / deepseek-chat / deepseek-reasoner：'+ccOpts.join(','))
    eq(await page.locator('select[aria-label="蜂群协调器思考深度"]').inputValue(),'high','切 claude_code 保留思考深度 高')
    ok((await txt(page.locator('.mc-coord'))).includes('已存国产模型端点与 Key'),'claude_code 说明显示独立注入已存国产模型端点与 Key')
    await page.locator('select[aria-label="蜂群协调器后端"]').selectOption('api')
    await page.locator('select[aria-label="蜂群协调器接口"]').selectOption('int-test')
    await page.locator('select[aria-label="蜂群协调器模型"]').selectOption('model-b')
    await page.locator('select[aria-label="蜂群协调器思考深度"]').selectOption('high')
    ok((await txt(page.locator('.mc-coord'))).includes('Pydantic AI')||(await txt(page.locator('.mc-coord'))).includes('不依赖 Claude'),'API 协调器说明可见（不依赖 Claude / Codex 账号）')
    ok(await page.locator('.mc-problems').count()===0,'蜂群配置无校验问题')
    await checkOverflow('分配 · 蜂群')
    await page.locator('.mc-assign').scrollIntoViewIfNeeded()
    await shot('04-assign-swarm.png')

    // BTFLy
    await mcTab('BTFLy').click()
    await page.locator('#mc-panel-btfly').waitFor()
    eq(await page.locator('.mc-btfly-row').count(),1,'BTFLy 初始 1 个档位（default）')
    const warnText=await txt(page.locator('.mc-btfly-warn'))
    ok(warnText.includes('BTFLy 1.3.1 无思考深度参数')&&warnText.includes('不支持'),'BTFLy 顶部提示：无思考深度参数、此项不支持')
    const noReason=btflyRow(0).locator('select[aria-label="BTFLy 档位 default 思考深度（不支持）"]')
    ok(await noReason.count()===1&&await noReason.isDisabled(),'档位行思考深度为禁用占位下拉')
    eq(await txt(noReason.locator('option')),'不支持（BTFLy 1.3.1 无此参数）','禁用下拉选项文案：不支持（BTFLy 1.3.1 无此参数）')
    eq(await btflyRow(0).locator('input[aria-label="BTFLy 档位 1 名称"]').inputValue(),'default','档位 1 名称 default')
    ok(await btflyRow(0).locator('input[type=radio]').isChecked(),'档位 1 为默认档位')
    await btflyRow(0).locator('select').nth(0).selectOption('int-test')
    eq(await btflyRow(0).locator('select').nth(1).inputValue(),'model-a','档位 default 选 int-test 后模型自动带出 model-a')

    const addBtfly=page.locator('#mc-panel-btfly .mc-add-actions button',{hasText:'添加档位'})
    await addBtfly.click()
    eq(await page.locator('.mc-btfly-row').count(),2,'添加档位 → 2 个档位')
    eq(await page.locator('.mc-btfly-row input[type=radio]:checked').count(),1,'新增档位后仍恰一个默认档位')
    ok(await btflyRow(1).locator('input[aria-label="BTFLy 档位 2 名称"]').inputValue()==='profile','新档位默认名称 profile')
    await btflyRow(1).locator('input[aria-label="BTFLy 档位 2 名称"]').fill('vision')
    eq(await btflyRow(1).locator('input[aria-label="BTFLy 档位 2 名称"]').inputValue(),'vision','档位 2 改名 vision')
    await btflyRow(1).locator('select').nth(0).selectOption('int-test')
    await btflyRow(1).locator('select').nth(1).selectOption('model-b')
    await btflyRow(1).locator('input[type=checkbox]').check()
    ok(await btflyRow(1).locator('select').nth(2).isDisabled(),'新档位思考深度同样禁用')
    await btflyRow(1).locator('input[type=radio]').check()
    ok(await page.locator('.mc-btfly-row input[type=radio]:checked').count()===1&&await btflyRow(1).locator('input[type=radio]').isChecked(),'切换默认档位到 vision：恰一个默认')
    await btflyRow(0).locator('input[type=radio]').check()
    ok(await page.locator('.mc-btfly-row input[type=radio]:checked').count()===1&&await btflyRow(0).locator('input[type=radio]').isChecked(),'切回 default：恰一个默认')
    await btflyRow(1).locator('input[aria-label="BTFLy 档位 2 名称"]').fill('default')
    ok((await txt(btflyRow(1).locator('.mc-warn-inline[role="alert"]'))).includes('档位名称重复'),'重复档位名给出即时告警')
    await btflyRow(1).locator('input[aria-label="BTFLy 档位 2 名称"]').fill('vision')
    ok(await btflyRow(1).locator('.mc-warn-inline[role="alert"]').count()===0,'改名唯一后告警消失')
    await addBtfly.click()
    eq(await page.locator('.mc-btfly-row').count(),3,'再次添加档位 → 3 个档位')
    await btflyRow(2).locator('button[aria-label="删除 BTFLy 档位 profile"]').click()
    eq(await page.locator('.mc-btfly-row').count(),2,'删除第 3 个档位 → 2 个档位')
    ok(await page.locator('.mc-problems').count()===0,'BTFLy 配置无校验问题')
    await checkOverflow('分配 · BTFLy')
    await page.locator('.mc-assign').scrollIntoViewIfNeeded()
    await shot('05-assign-btfly.png')

    // 保存并应用
    ok((await txt(page.locator('.mc-dirty'))).includes('有未保存的分配修改'),'保存前为 dirty 状态')
    await page.locator('.mc-savebar button.primary',{hasText:'保存分配'}).click()
    const confirmDialog=page.locator('dialog[open]')
    await confirmDialog.waitFor()
    ok((await txt(confirmDialog.locator('header h2'))).includes('确认保存模型分配'),'点击保存分配 → 确认弹窗（含脱敏摘要）')
    eq(await confirmDialog.locator('.mc-summary-sec').evaluateAll(els=>els.map(e=>e.querySelector('.mc-summary-head b').textContent)),['中控台','蜂群','BTFLy'],'摘要分三节：中控台 / 蜂群 / BTFLy')
    const summaryText=await txt(confirmDialog.locator('.mc-summary'))
    ok(summaryText.includes('已变更')&&summaryText.includes('不包含任何 API Key')&&summaryText.includes('思考深度：不支持（BTFLy 1.3.1 无此参数）'),'摘要显示变更标记、无 Key 声明与 BTFLy 不支持思考深度')
    await checkOverflow('保存确认弹窗')
    await shot('06-assign-confirm.png')
    await confirmDialog.locator('footer button.primary',{hasText:'确认保存并应用'}).click()
    await page.locator('dialog[open]').waitFor({state:'detached'})
    await page.locator('.mc-report').waitFor()
    const bindingCall=(await calls()).filter(c=>c.op==='models-binding-set').pop()
    ok(!!bindingCall,'点击确认保存并应用 → 调用 models-binding-set')
    eq(bindingCall.args.length,1,'models-binding-set 仅传 1 个 JSON 参数')
    const bp=JSON.parse(bindingCall.args[0])
    eq(bp.apply,true,'payload.apply=true')
    eq(bp.console,{
      agent:{interface:'int-test',model:'model-b',reasoning:'high'},
      assistant:{interface:'int-test',model:'model-b',reasoning:'medium'},
      autopilot:{interface:'int-test',model:'model-a',reasoning:'low'},
    },'payload.console 三用途（agent/assistant/autopilot）接口·模型·思考深度正确')
    eq(bp.swarm.models,[
      {backend:'api',interface:'int-test',model:'model-b',reasoning:'high',enabled:true},
      {backend:'claude-sdk',interface:null,model:'claude-opus-4-6',reasoning:'max',enabled:true},
      {backend:'codex',interface:null,model:'gpt-5.4',reasoning:'high',enabled:true},
    ],'payload.swarm.models 三行 api/claude-sdk/codex 正确')
    eq(bp.swarm.coordinator,{backend:'api',interface:'int-test',model:'model-b',reasoning:'high'},'payload.swarm.coordinator=api/int-test/model-b/high')
    eq(bp.btfly.profiles,[
      {name:'default',interface:'int-test',model:'model-a',supports_images:false,default:true},
      {name:'vision',interface:'int-test',model:'model-b',supports_images:true,default:false},
    ],'payload.btfly.profiles 两档位、恰一个默认、无思考深度字段')
    ok(!JSON.stringify(bp).includes(SECRET)&&!('reasoning' in bp.btfly),'payload 不含 Key，BTFLy 无 reasoning 字段')
    const reportText=await txt(page.locator('.mc-report'))
    ok(reportText.includes('已保存并应用')&&reportText.includes('中控台')&&reportText.includes('已应用'),'保存后显示成功报告与各端状态：'+reportText.slice(0,80))
    eq(await txt(page.locator('[data-sync-app="console"]')),'中控台：已应用（立即生效）','同步结果：中控台已应用（立即生效）')
    eq(await txt(page.locator('[data-sync-app="swarm"]')),'蜂群：已更新（运行中需重启生效）','同步结果：蜂群已更新（来自后端 results.applied）')
    eq(await txt(page.locator('[data-sync-app="btfly"]')),'BTFLy 1.3.1：已更新（运行中需重启生效）','同步结果：BTFLy 已更新（来自后端 results.applied）')
    ok(reportText.includes('需要重启后才会使用新配置')||reportText.includes('待重启'),'保存后出现需重启提示')
    ok((await txt(page.locator('.mc-restart'))).includes('需要重启'),'重启说明：运行中的蜂群/BTFLy 需重启后生效')
    const globalAfter=await txt(page.locator('.mc-global'))
    ok(globalAfter.includes('已保存并应用')&&globalAfter.includes('需要重启后才会使用新配置'),'全局状态条显示已保存并应用 + 重启提示')
    eq(await txt(card('console').locator('.mc-ov-head .mc-pill')),'已应用','总览中控台状态 → 已应用')
    eq(await txt(card('swarm').locator('.mc-ov-head .mc-pill')),'已保存 · 待重启','总览蜂群状态 → 已保存 · 待重启')
    eq(await txt(card('btfly').locator('.mc-ov-head .mc-pill')),'已保存 · 待重启','总览 BTFLy 状态 → 已保存 · 待重启')
    ok(await page.locator('.mc-dirty').count()===0&&(await txt(page.locator('.mc-savebar'))).includes('分配与已保存配置一致'),'保存后 dirty 清除、显示与已保存一致')
    const stateAfterSave=await mockState()
    eq(stateAfterSave.assignments,{console:bp.console,swarm:bp.swarm,btfly:bp.btfly},'mock 收到并回显 assignments（models-info 刷新后一致）')
    ok(await secretInStorage()===false,'保存分配后 localStorage/sessionStorage 仍无 Key')
    await checkOverflow('保存后')
    await page.locator('.mc-assign').scrollIntoViewIfNeeded()
    await shot('07-saved-restart.png')
    await page.evaluate(()=>window.scrollTo(0,0))
    await page.locator('.mc-overview').scrollIntoViewIfNeeded()
    await shot('07b-overview-after-save.png')

    // ------------------------------------------------------------------
    console.log('3b. 协调器 claude_code（Claude Code + 国产模型）可选、保存并回显往返')
    const coordBackendSel=page.locator('select[aria-label="蜂群协调器后端"]')
    await mcTab('蜂群').click()
    await page.locator('#mc-panel-swarm').waitFor()
    await coordBackendSel.selectOption('claude_code')
    eq(await coordBackendSel.inputValue(),'claude_code','协调器下拉可选 claude_code')
    const ccModelInput=page.locator('input[aria-label="蜂群协调器模型"]')
    eq(await ccModelInput.inputValue(),'deepseek-flash','切到 claude_code → 默认模型 deepseek-flash')
    eq(await ccModelInput.getAttribute('placeholder'),'默认 deepseek-flash','claude_code 占位提示默认 deepseek-flash')
    ok(await ccModelInput.isEditable(),'claude_code 可手动输入模型')
    const ccSuggestions=await page.locator('#mc-coordinator-models option').evaluateAll(els=>els.map(e=>e.value))
    ok(ccSuggestions.includes('deepseek-flash')&&ccSuggestions.includes('deepseek-chat'),'claude_code 模型建议列表含国产模型：'+ccSuggestions.join(','))
    eq(await page.locator('select[aria-label="蜂群协调器思考深度"]').inputValue(),'high','切 claude_code 保留思考深度 高')
    ok((await txt(page.locator('.mc-coord'))).includes('已存国产模型端点与 Key'),'claude_code 说明显示独立注入国产模型端点与 Key')
    await page.locator('select[aria-label="蜂群协调器思考深度"]').selectOption('max')
    ok(await page.locator('.mc-problems').count()===0,'claude_code 协调器无校验问题')
    await page.locator('.mc-savebar button.primary',{hasText:'保存分配'}).click()
    const ccDialog=page.locator('dialog[open]'); await ccDialog.waitFor()
    const ccSummary=await txt(ccDialog.locator('.mc-summary'))
    ok(ccSummary.includes('Claude Code + 国产模型')&&ccSummary.includes('deepseek-flash')&&ccSummary.includes('思考深度 最高'),'确认摘要显示 claude_code + deepseek-flash + 思考深度最高：'+ccSummary.slice(0,160))
    await ccDialog.locator('footer button.primary',{hasText:'确认保存并应用'}).click()
    await page.locator('dialog[open]').waitFor({state:'detached'})
    await page.waitForFunction(()=>window.__mock.calls.some(c=>c.op==='models-binding-set'&&c.args[0].includes('claude_code')))
    const ccBinding=(await calls()).filter(c=>c.op==='models-binding-set').pop()
    const ccPayload=JSON.parse(ccBinding.args[0])
    eq(ccPayload.swarm.coordinator,{backend:'claude_code',model:'deepseek-flash',reasoning:'max'},'保存 payload：swarm.coordinator=claude_code/deepseek-flash/max')
    eq((await mockState()).assignments.swarm.coordinator,{backend:'claude_code',model:'deepseek-flash',reasoning:'max'},'mock 已保存 claude_code 协调器')
    await page.locator('.mc-report').waitFor()
    eq(await txt(page.locator('[data-sync-app="swarm"]')),'蜂群：已更新（运行中需重启生效）','claude_code 保存后同步报告显示蜂群已更新')
    eq(await coordBackendSel.inputValue(),'claude_code','保存回显后协调器仍为 claude_code（coordinatorOf 正确识别往返）')
    eq(await ccModelInput.inputValue(),'deepseek-flash','保存回显后模型仍为 deepseek-flash')
    eq(await page.locator('select[aria-label="蜂群协调器思考深度"]').inputValue(),'max','保存回显后思考深度仍为最高')
    const ovSwarm=await txt(card('swarm'))
    ok(ovSwarm.includes('Claude Code + 国产模型')&&!ovSwarm.includes('需本机登录'),'总览显示 Claude Code + 国产模型，不误标需本机登录：'+ovSwarm.slice(0,140))

    // ------------------------------------------------------------------
    console.log('4. 重复接口提示与旧版界面已移除')
    eq(await page.locator('.mc-dups').count(),0,'无「发现 N 组同地址接口」提示块')
    eq(await page.locator('details.models-advanced').count(),0,'无「高级：接口档案与适配矩阵」折叠区')
    eq(await page.locator('details.adapter-block, .adapter-table, .models-intf, .models-app, .models-form').count(),0,'无旧接口档案/旧弹窗/适配矩阵 DOM')
    for(const name of ['按端精细设置（旧界面）','蜂群：预览与保存','BTFLy 1.3.1：预览与保存','清除蜂群旧连接','清除 BTFLy 旧连接','清除中控台旧连接','新增接口']){
      eq(await page.getByRole('button',{name,exact:true}).count(),0,'旧版按钮不存在：'+name)
    }
    const pageText=await txt(page.locator('section.models-v2'))
    ok(!pageText.includes('适配矩阵')&&!pageText.includes('按端精细设置')&&!pageText.includes('同地址接口')&&!pageText.includes('合并重复接口')&&!pageText.includes('发现 '),'页面无旧界面/重复合并过时文案：'+pageText.slice(0,120))
    const allOps=(await calls()).map(c=>c.op)
    ok(!allOps.includes('models-duplicates')&&!allOps.includes('models-merge')&&!allOps.includes('adapters-info')&&!allOps.includes('adapters-record'),'未发起 models-duplicates/models-merge/adapters-* 请求：'+allOps.join(','))

    // ------------------------------------------------------------------
    console.log('5. 溢出与控制台错误')
    await page.setViewportSize(VIEWPORT)
    const docOverflow=await page.evaluate(()=>({doc:document.documentElement.scrollWidth,win:window.innerWidth}))
    ok(docOverflow.doc<=docOverflow.win+1,'页面无横向滚动（'+docOverflow.doc+' <= '+docOverflow.win+'）')
    await checkOverflow('旧界面移除后设置页')
    await page.evaluate(()=>{const m=document.querySelector('main');if(m)m.scrollTop=0;window.scrollTo(0,0)})
    await shot('09-final-1280x800.png')
    const filtered=problems.filter(p=>!/Failed to load resource|favicon/.test(p))
    ok(filtered.length===0,'控制台/页面错误 0 条'+(filtered.length?'（'+filtered.join(' | ')+'）':''))
    // ------------------------------------------------------------------
    console.log('6. 仅中控台保存（未配置蜂群 / 未配置 BTFLy，payload 不带空段）')
    const p2=await context.newPage(); p2.setDefaultTimeout(12000); const problems2=[]
    p2.on('pageerror',e=>problems2.push('pageerror: '+e.message))
    p2.on('console',m=>{if(m.type()==='error')problems2.push('console: '+m.text())})
    await p2.addInitScript(mockTauri)
    try{
      await p2.goto(url,{waitUntil:'domcontentloaded'})
      await p2.locator('main h1').waitFor({timeout:15000})
      await p2.waitForFunction(()=>document.querySelectorAll('aside nav button').length===9)
      await p2.locator('aside nav button',{hasText:'设置'}).first().click()
      await p2.locator('main h1',{hasText:'设置'}).waitFor()
      await p2.locator('[data-testid=page-tabs] [role=tab]',{hasText:'模型中心'}).first().click()
      await p2.locator('section.models-v2 h2',{hasText:'模型与接口'}).waitFor()
      await p2.locator('.mc-overview').waitFor()
      await p2.locator('.mc-role[data-role="agent"] select[aria-label="Agent 思考深度"]').selectOption('low')
      await p2.locator('.mc-savebar button.primary',{hasText:'保存分配'}).click()
      const d2=p2.locator('dialog[open]'); await d2.waitFor()
      await d2.locator('footer button.primary',{hasText:'确认保存并应用'}).click()
      await p2.locator('dialog[open]').waitFor({state:'detached'})
      await p2.locator('.mc-report').waitFor()
      const calls2=await p2.evaluate(()=>window.__mock.calls)
      const bc2=calls2.filter(c=>c.op==='models-binding-set').pop()
      ok(!!bc2,'仅中控台保存 → 调用 models-binding-set')
      const bp2=JSON.parse(bc2.args[0])
      ok(!('swarm' in bp2)&&!('btfly' in bp2),'未配置的蜂群 / 空 BTFLy 占位未随 payload 提交：'+Object.keys(bp2).join(','))
      eq(bp2.console.agent,{interface:'int-test',model:'model-a',reasoning:'low'},'仅中控台保存 console.agent 生效')
      const st2=await p2.evaluate(()=>JSON.parse(JSON.stringify(window.__mock.state)))
      eq(st2.assignments.btfly.profiles,[],'mock 按后端语义保持 BTFLy 未配置（未写入空档位）')
      ok((await txt(p2.locator('.mc-report'))).includes('已保存并应用'),'仅中控台保存显示成功报告')
      eq(await txt(p2.locator('[data-sync-app="console"]')),'中控台：已应用（立即生效）','仅中控台保存同步结果：已应用（立即生效）')
      eq(await txt(p2.locator('[data-sync-app="swarm"]')),'蜂群：未同步（尚未配置蜂群模型）','未配置蜂群不伪造成功：显示未同步')
      eq(await txt(p2.locator('[data-sync-app="btfly"]')),'BTFLy 1.3.1：未同步（尚未配置 BTFLy 档位）','未配置 BTFLy 不伪造成功：显示未同步')
      ok(problems2.filter(p=>!/Failed to load resource|favicon/.test(p)).length===0,'仅中控台保存无控制台/页面错误')
      await p2.screenshot({path:path.join(out,'10-console-only.png')})
    }finally{await p2.close()}
  }finally{
    await browser.close()
    server.close()
  }
  console.log(`\n模型中心 v2 检查通过：${passed} 项；截图输出：${out}`)
}
main().catch(e=>{console.error('\n模型中心 v2 检查失败：',e&&e.message||e);process.exit(1)})
