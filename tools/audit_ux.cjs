// 第 11 批：中控台信息架构（8 页导航 + 二级子栏 + 独立 Agent 页 + 设置→Agent）静态/交互验收。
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

const auditOut=path.join(root,'target','ux-audit-20261225')
async function main(){
  fs.mkdirSync(auditOut,{recursive:true})
  const {chromium}=loadPlaywright()
  const {server,url}=await startServer()
  const browser=await chromium.launch({headless:true,executablePath:chromePath(),args:['--force-device-scale-factor=1']})
  const context=await browser.newContext({viewport:{width:1586,height:992}})
  const page=await context.newPage()
  const errors=[]
  page.on('pageerror',e=>errors.push('pageerror:'+e.message))
  page.on('console',m=>{if(m.type()==='error')errors.push('console:'+m.text())})
  await page.addInitScript(mockTauri)
  const metrics=[]
  const gotoPage=async label=>{
    await page.locator('aside nav button',{hasText:label}).first().click()
    await page.locator('main h1',{hasText:label}).waitFor()
    await page.waitForTimeout(200)
  }
  const collect=async(pageKey,tabKey)=>{
    const m=await page.evaluate(()=>{
      const vis=el=>{const r=el.getBoundingClientRect();const st=getComputedStyle(el);return r.width>1&&r.height>1&&st.display!=='none'&&st.visibility!=='hidden'}
      const t=el=>(el.innerText||el.textContent||'').replace(/\s+/g,' ').trim()
      const main=document.querySelector('main')
      const btns=[...document.querySelectorAll('button')].filter(vis).map(t).filter(Boolean)
      const counts={};for(const b of btns)counts[b]=(counts[b]||0)+1
      const dup=Object.entries(counts).filter(([k,v])=>v>1).map(([k,v])=>v+'×'+k)
      const hs=[...document.querySelectorAll('main h1,main h2,main h3')].filter(vis).map(t).filter(Boolean)
      const secs=[...document.querySelectorAll('main section')].filter(vis).length
      return {buttons:btns.length,dupButtons:dup,headings:hs,sections:secs,textLen:(main?.innerText||'').length,scrollH:main?.scrollHeight||0,clientH:main?.clientHeight||0,tabs:[...document.querySelectorAll('[data-testid=page-tabs] [role=tab]')].map(x=>t(x)),activeTab:document.querySelector('[data-testid=page-tabs] [role=tab][aria-selected=true]')?.textContent||''}
    })
    const name=`${String(metrics.length+1).padStart(2,'0')}-${pageKey}${tabKey?'-'+tabKey:'-main'}.png`
    await page.screenshot({path:path.join(auditOut,name)})
    metrics.push({page:pageKey,tab:tabKey||'',shot:name,...m})
    console.log(pageKey,tabKey||'',`buttons=${m.buttons} sections=${m.sections} len=${m.textLen} h=${m.scrollH}/${m.clientH}`,m.dupButtons.length?('DUP '+m.dupButtons.join('|')):'')
  }
  await page.goto(url,{waitUntil:'domcontentloaded'})
  await page.locator('main h1').waitFor({timeout:20000})
  await page.waitForFunction(()=>document.querySelectorAll('aside nav button').length>=8)
  const pages=[['总览','overview'],['屏幕墙','screens'],['人工复核','review'],['题目档案','archive'],['用量与费用','usage'],['比赛工具','tools'],['设置','settings']]
  for(const [label,key] of pages){
    await gotoPage(label)
    // 清掉之前子栏记忆，回到默认第一项
    await page.evaluate(k=>{try{Object.keys(localStorage).filter(x=>x.includes('.pagetab.')).forEach(x=>{if(x.endsWith('.'+k))localStorage.removeItem(x)})}catch(e){}},key)
    await page.reload({waitUntil:'domcontentloaded'})
    await page.locator('main h1').waitFor()
    await gotoPage(label)
    const tabs=await page.locator('[data-testid=page-tabs] [role=tab]').evaluateAll(els=>els.map(e=>({id:e.dataset.tab,label:(e.textContent||'').trim()})))
    for(const tab of tabs){
      await page.locator('[data-testid=page-tabs] [role=tab]',{hasText:tab.label}).first().click()
      await page.waitForTimeout(250)
      await collect(key,tab.id)
    }
  }
  await gotoPage('中控台 Agent')
  await page.waitForTimeout(400)
  await collect('agent','main')
  const agent=await page.evaluate(()=>({
    nav:[...document.querySelectorAll('aside nav button')].map(x=>(x.innerText||'').trim()),
    sessions:[...document.querySelectorAll('.agent-session')].map(x=>(x.innerText||'').replace(/\s+/g,' ').trim()),
    toolCards:document.querySelectorAll('.agent-tool,.agent-tools details,.agent-tools > *').length,
    inputHint:document.querySelector('.agent-composer textarea')?.getAttribute('placeholder')||'',
    text:(document.querySelector('.agent-page')?.innerText||'').slice(0,1200)
  }))
  fs.writeFileSync(path.join(auditOut,'metrics.json'),JSON.stringify({metrics,agent,errors},null,2),'utf8')
  await browser.close();server.close()
}
main().catch(e=>{console.error(e);process.exit(1)})
