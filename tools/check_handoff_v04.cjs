// V-P0-04 自动交接闭环 E2E：真实 release archive-host/archive-cli + mock BTFLy/CTFd + 本地未解信号文件。
// 覆盖：就绪缺项→配置(复用平台地址与令牌，不重复录入)→就绪→蜂群信号自动 tool-report→
// 0 点击建单/投递/BTFLy 建题启动/轮询/收取/Solved 自动提交回执；retry_max 有限重试；
// timeout_minutes 默认关/开启后超时转交；BTFLy 离线未就绪→恢复清除；auto_start_btfly 尝试中文错误。
// 运行: CCB_QA_BIN=target/release node tools/check_handoff_v04.cjs
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),cp=require('node:child_process'),os=require('node:os'),http=require('node:http')
const NL=String.fromCharCode(10)
const bin=path.resolve(process.env.CCB_QA_BIN||'target/release')
const exeName=app=>'ccb-'+app+'.exe'
const FLAG='flag{auto_handoff_v04_ok}'
const BT_TOKEN='bt-token-v04-secret'
const CTFD_TOKEN='ctfd-token-v04-secret'
const wait=ms=>new Promise(r=>setTimeout(r,ms))

async function startMock(logPath){
 const code=String.raw`const http=require('node:http'),fs=require('node:fs')
const logPath=process.argv[2]||''
const FLAG='flag{auto_handoff_v04_ok}'
const BT_TOKEN='bt-token-v04-secret'
const CTFD_TOKEN='ctfd-token-v04-secret'
let seq=0
const tasks=new Map()
const send=(res,code,body)=>{res.writeHead(code,{'content-type':'application/json; charset=utf-8'});res.end(JSON.stringify(body))}
const server=http.createServer((req,res)=>{
 const chunks=[];req.on('data',c=>chunks.push(c));req.on('end',()=>{
  const u=new URL(req.url||'/','http://127.0.0.1')
  const raw=Buffer.concat(chunks).toString('utf8')
  let status=200,body={},note=''
  const auth=req.headers['authorization']||''
  if(req.method==='GET'&&u.pathname==='/api/system'){
   body={version:'mock-btfly-v04',daemon:{pid:process.pid,status:'ok'},modelGateway:{configured:true,models:[{id:'mock-profile'}]},docker:{available:false}}
  }else if(req.method==='POST'&&u.pathname==='/api/tasks'){
   seq+=1;const id='bt-'+String(seq).padStart(3,'0');const parsed=JSON.parse(raw||'{}')
   if(auth!=='Bearer '+BT_TOKEN){status=401;body={error:'bad btfly token'};note='unauthorized'}
   else{tasks.set(id,{title:parsed.title||'',status:'completed'});body={id,status:'queued'}}
  }else if(req.method==='GET'&&u.pathname==='/api/v1/challenges'){
   const page=Number(u.searchParams.get('page')||'1')
   const data=[...tasks.entries()].map(([id,t],i)=>({id:100+i+1,name:t.title}))
   if(auth!=='Token '+CTFD_TOKEN){status=403;body={success:false,error:'bad platform token'};note='bad platform token'}
   else body={success:true,data:page===1?data:[]}
  }else if(req.method==='POST'&&u.pathname==='/api/v1/challenges/attempt'){
   if(auth!=='Token '+CTFD_TOKEN){status=403;body={success:false,error:'bad platform token'};note='bad platform token'}
   else{const parsed=JSON.parse(raw||'{}');body={success:true,data:{status:'correct',challenge_id:parsed.challenge_id}}}
  }else{
   const m=u.pathname.match(/^\/api\/tasks\/([^/]+)(\/writeup|\/attachments|\/start|\/abort)?$/)
   if(m){
    const id=decodeURIComponent(m[1]),sub=m[2]||'';const t=tasks.get(id)||{title:'',status:'completed'}
    if(auth!=='Bearer '+BT_TOKEN){status=401;body={error:'bad btfly token'};note='unauthorized'}
    else if(sub===''&&req.method==='GET'){body={id,status:t.status,title:t.title,created_ms:Date.now()}}
    else if(sub==='/writeup'&&req.method==='GET'){
     if(t.title.includes('重试'))body={writeup:'分析完成但没有得到 flag。',content:'仅过程记录，未取得答案。'}
     else body={flag:FLAG,writeup:'## 最终 Flag\n'+String.fromCharCode(96,96,96)+'\n'+FLAG+'\n'+String.fromCharCode(96,96,96)+'\n'}
    }else if(sub==='/start'||sub==='/attachments'||sub==='/abort'){body={ok:true,id}}
    else body={ok:true}
   }else body={ok:true}
  }
  if(logPath)fs.appendFileSync(logPath,JSON.stringify({method:req.method,path:u.pathname,auth,body:raw,status,note})+'\n')
  send(res,status,body)
 })
})
server.listen(0,'127.0.0.1',()=>console.log('PORT '+server.address().port))
`
 const file=path.join(os.tmpdir(),'ccb-mock-v04-'+process.pid+'-'+Date.now()+'.cjs')
 fs.writeFileSync(file,code)
 const child=cp.spawn(process.execPath,[file,logPath],{stdio:['ignore','pipe','pipe'],windowsHide:true})
 let buf=''
 const port=await new Promise((resolve,reject)=>{
  const timer=setTimeout(()=>reject(new Error('mock server start timeout')),5000)
  child.stdout.on('data',d=>{buf+=d;let i;while((i=buf.indexOf(NL))>=0){const line=buf.slice(0,i).trim();buf=buf.slice(i+1);if(line.startsWith('PORT ')){clearTimeout(timer);resolve(Number(line.slice(5)))}}})
  child.on('exit',c=>{clearTimeout(timer);reject(new Error('mock server exited '+c))})
 })
 return {child,port,file}
}
function closedPort(){return new Promise((resolve,reject)=>{const s=http.createServer();s.listen(0,'127.0.0.1',()=>{const p=s.address().port;s.close(()=>resolve(p))});s.on('error',reject)})}

async function test(){
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-handoff-v04-'))
 const install=path.join(tmp,'安装 根')
 const control=path.join(install,'02-Control')
 const appDir=path.join(control,'app')
 const dataRoot=control
 const ws=path.join(dataRoot,'workspace','default')
 fs.mkdirSync(appDir,{recursive:true});fs.mkdirSync(ws,{recursive:true})
 for(const app of ['archive-host','archive-cli']){
  const src=path.join(bin,exeName(app));assert.ok(fs.existsSync(src),'缺少 release 程序：'+src)
  fs.copyFileSync(src,path.join(appDir,exeName(app)))
 }
 const hostExe=path.join(appDir,'ccb-archive-host.exe')
 const cliExe=path.join(appDir,'ccb-archive-cli.exe')
 const secretDir=path.join(tmp,'models-secrets')
 const env={...process.env,CCB_DATA_ROOT:dataRoot,CCB_EXE_DIR:appDir,CCB_MODELS_SECRET_DIR:secretDir,CCB_CREDENTIAL_DIR:path.join(tmp,'凭据'),LOCALAPPDATA:path.join(tmp,'本机应用数据')}
 const run=(file,args,opt={})=>cp.execFileSync(file,args,{encoding:'utf8',windowsHide:true,stdio:['pipe','pipe','pipe'],env,...opt})
 const local=(op,...args)=>{const out=run(hostExe,['local-request',op],{input:JSON.stringify(args.map(String))});try{return JSON.parse(out)}catch(e){throw new Error('local '+op+' 返回非 JSON: '+String(out).slice(-400))}}
 let id=''
 const request=(op,...args)=>JSON.parse(run(hostExe,['request-stdin',id,op],{input:JSON.stringify(args.map(String)),env:{...env,CCB_EXPECT_ROOT:fs.realpathSync(ws)}}))
 const pingOk=()=>{try{request('ping');return true}catch{return false}}
 const init=JSON.parse(run(cliExe,['init',ws]));id=init.workspace_id
 const host=cp.spawn(hostExe,['serve',ws,id],{windowsHide:true,stdio:'ignore',env})
 let mock=null,mockFile=null
 try{
  for(let n=0;n<120;n++){if(pingOk())break;await wait(80)}
  assert.ok(pingOk(),'archive host did not start')
  const root=fs.realpathSync(ws)
  const snap=()=>request('snapshot')
  const row=(s,c,t)=>s.tasks.find(x=>x.contest===c&&x.task===t)
  const revOf=(c,t)=>{const r=row(snap(),c,t);assert.ok(r,'未找到题目 '+c+'/'+t);return r.revision}
  const bridge=path.join(tmp,'btfly-bridge');fs.mkdirSync(bridge,{recursive:true})
  const btRoot=path.join(install,'03-BTFly','workspace');fs.mkdirSync(btRoot,{recursive:true})
  const logPath=path.join(tmp,'mock-requests.jsonl')
  mock=await startMock(logPath);mockFile=mock.file
  const platform='http://127.0.0.1:'+mock.port
  const daemonFile=path.join(btRoot,'daemon.json')
  fs.writeFileSync(daemonFile,JSON.stringify({baseUrl:platform,token:BT_TOKEN}))
  const readLog=()=>fs.existsSync(logPath)?fs.readFileSync(logPath,'utf8').split(NL).map(s=>s.trim()).filter(Boolean).map(s=>JSON.parse(s)):[]
  const posts=()=>readLog().filter(r=>r.method==='POST'&&r.path==='/api/tasks')
  const attempts=()=>readLog().filter(r=>r.method==='POST'&&r.path==='/api/v1/challenges/attempt')
  const newestFirst=xs=>xs.slice().sort((a,b)=>b.revision-a.revision)

  // 平台配置：保存地址+平台令牌（DPAPI，放在 CCB_MODELS_SECRET_DIR）
  const ps=local('platform-save',root,id,JSON.stringify({kind:'ctfd',base_url:platform,token:CTFD_TOKEN,auto_sync:false,apply_swarm:false}))
  assert.equal(ps.ok,true,'platform-save 应成功')
  assert.equal(ps.config.has_token,true,'平台令牌应已保存（不回显令牌）')
  assert.ok(!JSON.stringify(ps).includes(CTFD_TOKEN),'platform-save 返回值不得包含令牌')
  const pinfo=local('platform-info',root,id,JSON.stringify({}))
  assert.equal(pinfo.config.base_url,platform)
  assert.equal(pinfo.config.has_token,true)
  console.log('PASS 1 平台配置已保存：base_url='+platform+' token=[REDACTED]')

  // 赛事与题：c1 普通自动交接 + 重试；c3 用于手动 tool-report 保留验证
  request('contest','c1','自动交接验收赛')
  request('task','c1','t1','web','自动交接题')
  request('task','c1','t2','pwn','重试题')
  request('contest','c3','手动入口赛')
  request('task','c3','tm','misc','人工自报题')
  const manualLog=path.join(tmp,'人工自报.txt');fs.writeFileSync(manualLog,'人工自报未解决（保留入口验证）。'+NL,'utf8')
  request('tool-report','c3','tm','swarm','run-manual','stage1','unresolved',manualLog,'tr-manual-'+Date.now(),String(revOf('c3','tm')))
  assert.ok(row(snap(),'c3','tm'),'手动 tool-report 后 c3/tm 应存在')
  // 旧 6 参 handoff-config 兼容：auto=false，新选项默认全关
  const c3rev=snap().contests.find(c=>c.id==='c3').event_revision
  request('handoff-config','c3',bridge,platform,'false','cfg-c3-legacy',String(c3rev))
  const v3=request('handoff-view','c3','tm')
  assert.equal(v3.config.auto,false,'旧 6 参配置 auto=false 应保持')
  assert.equal(v3.config.auto_start_btfly,true,'第 9 条：新保存交接默认开启自动启动 BTFLy')
  assert.equal(v3.config.timeout_minutes,0,'旧配置 timeout_minutes 默认关')
  assert.equal(v3.config.retry_max,0,'旧配置 retry_max 默认 0')
  assert.equal(v3.config.retry_backoff_seconds,0,'旧配置 retry_backoff_seconds 默认 0')
  assert.equal(v3.token_source,'platform','旧配置同样复用平台令牌')

  // 就绪检查：未配置交接 → 黄色未就绪、缺目录/地址；令牌复用平台配置，不列为缺项
  const ready0=local('handoff-ready',root,id,JSON.stringify({contest:'c1'}))
  assert.equal(ready0.ok,true)
  assert.equal(ready0.configured,false)
  assert.equal(ready0.ready,false,'未配置时不得 ready')
  assert.equal(ready0.state,'blocked','未配置应为 blocked（黄色）')
  assert.ok(ready0.missing.some(x=>x.includes('未配置交接目录')),'缺目录应列出：'+JSON.stringify(ready0.missing))
  assert.ok(ready0.missing.some(x=>x.includes('未配置平台地址')),'缺地址应列出：'+JSON.stringify(ready0.missing))
  assert.equal(ready0.token_source,'platform','应复用平台已存令牌：'+ready0.token_source)
  assert.ok(!ready0.missing.some(x=>x.includes('未保存平台令牌')),'已存平台令牌不应列为缺项')
  assert.equal(ready0.btfly.reachable,true,'mock BTFLy 应可达')
  console.log('PASS 2 就绪检查(未配置)：blocked + 缺项+令牌复用平台配置，不假绿')

  // 保存 7 参赛事级配置（复用平台地址；不录入手动 handoff 令牌）
  let c1rev=snap().contests.find(c=>c.id==='c1').event_revision
  const extra={auto_start_btfly:false,timeout_minutes:0,retry_max:1,retry_backoff_seconds:0}
  request('handoff-config','c1',bridge,platform,'true','cfg-c1-1',String(c1rev),JSON.stringify(extra))
  const v1=request('handoff-view','c1','t1')
  assert.equal(v1.config.auto,true)
  assert.equal(v1.config.timeout_minutes,0)
  assert.equal(v1.config.retry_max,1)
  assert.equal(v1.config.retry_backoff_seconds,0)
  assert.equal(v1.config.auto_start_btfly,false)
  assert.equal(v1.has_token,true,'复用平台令牌后 has_token 应为 true')
  assert.equal(v1.token_source,'platform')
  const ready1=local('handoff-ready',root,id,JSON.stringify({contest:'c1'}))
  assert.equal(ready1.configured,true)
  assert.equal(ready1.ready,true,'配置齐全应 ready=true：'+JSON.stringify(ready1.missing))
  assert.equal(ready1.state,'ready')
  assert.equal(ready1.missing.length,0,'就绪时 missing 应为空：'+JSON.stringify(ready1.missing))
  assert.equal(ready1.counts.total,2,'c1 应有 2 题')
  console.log('PASS 3 赛事级配置：7 参保存/旧字段兼容；平台地址与 DPAPI 令牌复用；就绪=ready 无缺项')

  // 真实信号文件输入（蜂群扩展默认路径），不调用 tool-report
  const sigDir=path.join(install,'01-Swarm','extension','handoff-signals');fs.mkdirSync(sigDir,{recursive:true})
  const writeSignal=(name,challenge,run)=>fs.writeFileSync(path.join(sigDir,name),JSON.stringify({schema:'ccb-handoff-signal/1',source:'swarm',challenge,run,stage:'swarm-finished',status:'gave_up',reason:'swarm-finished-no-flag',created_ms:Date.now()}))
  writeSignal('sig-t1.json','自动交接题','swarm-v04-t1')
  writeSignal('sig-t2.json','重试题','swarm-v04-t2')
  const tick1=local('harness-auto-tick',root,id,JSON.stringify({force:true}))
  assert.equal(tick1.ok,true)
  assert.equal(tick1.enabled,true)
  assert.ok(Array.isArray(tick1.actions)&&tick1.actions.filter(a=>a.tool==='swarm_signal'&&a.ok).length===2,'应摄取 2 个未解信号：'+JSON.stringify(tick1.actions.filter(a=>a.tool==='swarm_signal')))
  assert.ok(fs.existsSync(path.join(sigDir,'ingested')),'信号文件应移入 ingested')
  assert.equal(fs.readdirSync(sigDir).filter(n=>n.endsWith('.json')).length,0,'信号目录不应残留 json')
  const t1=row(snap(),'c1','t1')
  assert.ok(t1&&t1.handoff,'t1 应自动建单：'+JSON.stringify(t1))
  assert.equal(t1.handoff.state,'submitted','t1 Solved 应自动提交回执：'+JSON.stringify(t1.handoff))
  assert.equal(t1.handoff.outcome,'correct','t1 平台回执应为 correct')
  assert.equal(attempts().length,1,'t1 应提交平台 1 次')
  assert.equal(attempts()[0].auth,'Token '+CTFD_TOKEN,'提交必须使用复用的平台令牌')
  assert.ok(attempts()[0].body.includes(FLAG),'提交应包含 BTFLy 回传 flag')
  assert.equal(posts().length,2,'tick1 应建 2 个 BTFLy 题（t1 + 重试试跑）：'+posts().length)
  assert.ok(posts().every(p=>p.auth==='Bearer '+BT_TOKEN),'BTFLy 请求应使用 daemon 令牌')
  assert.ok(readLog().filter(r=>r.path==='/api/tasks').every(r=>r.method==='POST'),'无异常请求')
  const t2=row(snap(),'c1','t2')
  assert.ok(t2.handoff,'t2 应有交接单')
  assert.equal(t2.handoff.state,'dispatched','t2 未解后应在 tick1 触发首次重试单 h0002：'+JSON.stringify(t2.handoff))
  assert.equal(t2.handoff.id,'h0002')
  const stateText=fs.readFileSync(path.join(control,'settings','harness','state.json'),'utf8')
  assert.ok(!stateText.includes(CTFD_TOKEN)&&!stateText.includes(BT_TOKEN),'state.json 不得写入任何令牌')
  console.log('PASS 4 信号→0点击闭环：自动 tool-report→建单投递→BTFLy建题启动→轮询→收取→Solved自动提交回执(correct)')

  const tick2=local('harness-auto-tick',root,id,JSON.stringify({force:true}))
  assert.equal(tick2.ok,true)
  assert.equal(posts().length,3,'tick2 应为重试单建 1 个 BTFLy 题（累计 3）：'+posts().length)
  const t2b=row(snap(),'c1','t2')
  assert.equal(t2b.handoff.id,'h0002')
  assert.equal(t2b.handoff.state,'returned')
  assert.equal(t2b.handoff.status,'unsolved')
  assert.equal(attempts().length,1,'未解不得向平台提交')
  const tick3=local('harness-auto-tick',root,id,JSON.stringify({force:true}))
  assert.equal(tick3.ok,true)
  assert.equal(posts().length,3,'重试达 retry_max=1 后不得再建单/建题：'+posts().length)
  const v2=request('handoff-view','c1','t2')
  assert.equal(v2.handoffs.length,2,'t2 应恰有 2 张交接单（初始+1次重试）：'+v2.handoffs.length)
  console.log('PASS 5 未解有限重试：retry_max=1 只重试 1 次，随后停止且不向平台提交')

  // 超时转交：默认 0 关；c2 开赛 10 分钟前 + timeout_minutes=1 → 无蜂群信号也自动转交
  const c2start=Date.now()-10*60*1000
  const c2res=request('contest-create','超时验收赛',String(c2start));const c2=c2res.contest
  request('task',c2,'tq','misc','超时题')
  const c2rev=snap().contests.find(c=>c.id===c2).event_revision
  request('handoff-config',c2,bridge,platform,'true','cfg-c2-1',String(c2rev),JSON.stringify({auto_start_btfly:false,timeout_minutes:1,retry_max:0,retry_backoff_seconds:0}))
  const tick4=local('harness-auto-tick',root,id,JSON.stringify({force:true}))
  assert.equal(tick4.ok,true)
  const tq=row(snap(),c2,'tq')
  assert.ok(tq&&tq.handoff,'超时题应自动建单：'+JSON.stringify(tq))
  assert.equal(tq.handoff.reason,'timeout-unresolved','超时原因应为 timeout-unresolved')
  assert.equal(tq.handoff.state,'submitted','超时题 Solved 后应自动提交')
  assert.equal(tq.handoff.outcome,'correct')
  assert.equal(attempts().length,2,'超时题应第二次平台提交')
  console.log('PASS 6 超时转交：timeout_minutes=1 且无进行中交接的未解题按开赛时间自动建单/提交')

  // 失败/离线与恢复：BTFLy 不可达 → handoff-ready/automation-status 未就绪（黄）并给出缺项；恢复后清除
  const dead=await closedPort()
  fs.writeFileSync(daemonFile,JSON.stringify({baseUrl:'http://127.0.0.1:'+dead,token:BT_TOKEN}))
  const tickDown=local('harness-auto-tick',root,id,JSON.stringify({force:true}))
  assert.equal(tickDown.ok,true)
  assert.equal(tickDown.btfly.reachable,false,'BTFLy 应不可达')
  assert.ok(String(tickDown.btfly.error||'').length>0,'不可达应带中文原因')
  const readyDown=local('handoff-ready',root,id,JSON.stringify({contest:'c1'}))
  assert.equal(readyDown.ready,false,'BTFLy 离线时不得 ready')
  assert.equal(readyDown.state,'blocked')
  assert.ok(readyDown.missing.some(x=>x.includes('BTFLy 守护进程未启动')),'缺项应列 BTFLy 未启动：'+JSON.stringify(readyDown.missing))
  const statusDown=local('automation-status',root,id,JSON.stringify({}))
  const ruleDown=statusDown.rules.find(r=>r.id==='auto_handoff_btfly')
  assert.equal(ruleDown.enabled,true)
  assert.equal(ruleDown.ready,false)
  assert.equal(ruleDown.state,'blocked','离线应 blocked 不显示绿色：'+JSON.stringify(ruleDown))
  assert.ok(ruleDown.missing.some(x=>x.includes('BTFLy')),'automation-status missing 应列 BTFLy')
  assert.ok(statusDown.warnings.some(x=>x.includes('自动交接未就绪')),'应有未就绪告警：'+JSON.stringify(statusDown.warnings))
  fs.writeFileSync(daemonFile,JSON.stringify({baseUrl:platform,token:BT_TOKEN}))
  const tickUp=local('harness-auto-tick',root,id,JSON.stringify({force:true}))
  assert.equal(tickUp.ok,true);assert.equal(tickUp.btfly.reachable,true,'BTFLy 应恢复可达')
  const statusUp=local('automation-status',root,id,JSON.stringify({}))
  const ruleUp=statusUp.rules.find(r=>r.id==='auto_handoff_btfly')
  assert.ok(['ok','waiting'].includes(ruleUp.state),'恢复后规则应为 ok/waiting：'+JSON.stringify(ruleUp))
  assert.equal(ruleUp.missing.some(x=>x.includes('BTFLy')),false,'恢复后 BTFLy 缺项应清除')
  assert.equal(statusUp.warnings.some(x=>x.includes('自动交接未就绪')),false,'恢复后未就绪告警应清除')
  console.log('PASS 7 离线/失败告警与恢复清除：blocked+missing+warnings → 恢复 ok/waiting 无缺项无告警')

  // auto_start_btfly 开关：开启且 BTFLy 离线时自动启动尝试（测试环境无 BTFLy 程序 → 中文失败记录，不静默）
  const revNow=snap().contests.find(c=>c.id==='c1').event_revision
  request('handoff-config','c1',bridge,platform,'true','cfg-c1-auto-start',String(revNow),JSON.stringify({auto_start_btfly:true,timeout_minutes:0,retry_max:1,retry_backoff_seconds:0}))
  const readyCur=local('handoff-ready',root,id,JSON.stringify({contest:'c1'}))
  assert.equal(readyCur.config.auto_start_btfly,true)
  assert.ok(!readyCur.missing.some(x=>x==='BTFLy 守护进程未启动'),'允许自动启动时 missing 文案应区分')
  fs.writeFileSync(daemonFile,JSON.stringify({baseUrl:'http://127.0.0.1:'+dead,token:BT_TOKEN}))
  const tickAuto=local('harness-auto-tick',root,id,JSON.stringify({force:true}))
  const autoAct=(tickAuto.actions||[]).find(a=>a.tool==='btfly_auto_start')
  assert.ok(autoAct,'应记录 btfly_auto_start 尝试：'+JSON.stringify(tickAuto.actions))
  assert.equal(autoAct.ok,false,'测试环境无 BTFLy 程序应失败')
  assert.ok(String(autoAct.error||'').includes('BTFLy')||String(autoAct.error||'').includes('未找到'),'失败原因应为中文：'+autoAct.error)
  fs.writeFileSync(daemonFile,JSON.stringify({baseUrl:platform,token:BT_TOKEN}))
  console.log('PASS 8 auto_start_btfly：允许自动启动时文案区分，离线时记录中文失败不静默')
  console.log('HANDOFF V04 E2E PASSED install='+install)
 } finally {
  try{fs.writeFileSync(path.join(ws,'.shutdown-test'),'1')}catch{}
  try{mock&&mock.child.kill()}catch{}
  try{localShutdown()}catch{}
  try{mockFile&&fs.unlinkSync(mockFile)}catch{}
  try{fs.rmSync(tmp,{recursive:true,force:true})}catch{}
 }
 function localShutdown(){try{run(hostExe,['request',id,'shutdown'])}catch{}}
}
test().catch(e=>{console.error('FAIL',e&&e.stack||e);process.exit(1)})
