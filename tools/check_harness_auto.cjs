// 第 10 批后端 E2E：harness-auto-tick 难题 → BTFLy 全链路（真实 archive-host / archive-cli + mock BTFLy daemon 子进程）。
// 覆盖：
// 1) 自动 tick：swarm-unresolved + 交接自动值守 → 建交接单并投递 → POST /api/tasks（Bearer 鉴权、标题/分类/描述）→ start；
// 2) daemon 终态 completed + writeup 含 flag → outbox solved（协议字段齐全）→ handoff-tick 收取归档（returned/solved，handoff-view 带回传源）；
// 3) 幂等：再次 force tick 不重复建题（POST /api/tasks 仍为 1）；
// 4) 失败路径：第二题无 flag → outbox unsolved 且无 flag 字段，handoff returned/unsolved；
// 5) daemon 不可达：另一题 tick 不抛异常、ok=true、无 outbox、state.json 记 last_error；
// 6) 间隔守护：不带 force 立即再 tick 返回 skipped=interval。
// 运行: CCB_QA_BIN=target/release node tools/check_harness_auto.cjs
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),cp=require('node:child_process'),os=require('node:os'),http=require('node:http')
const NL=String.fromCharCode(10)
const bin=path.resolve(process.env.CCB_QA_BIN||'target/release')
const exeName=app=>'ccb-'+app+'.exe'
const walk=d=>fs.readdirSync(d,{withFileTypes:true}).flatMap(e=>e.isDirectory()?walk(path.join(d,e.name)):[path.join(d,e.name)])
const FLAG='flag{harness_test_1}'
const BT_TOKEN='bt-secret-token'
const wait=ms=>new Promise(r=>setTimeout(r,ms))

async function startMockBtfly(logPath){
 const code=String.raw`const http=require('node:http')
const fs=require('node:fs')
const logPath=process.argv[2]||''
const FLAG='flag{harness_test_1}'
let created=0
const send=(res,code,body)=>{res.writeHead(code,{'content-type':'application/json; charset=utf-8'});res.end(JSON.stringify(body))}
const server=http.createServer((req,res)=>{
 const chunks=[]
 req.on('data',c=>chunks.push(c))
 req.on('end',()=>{
  const u=new URL(req.url||'/','http://127.0.0.1')
  const raw=Buffer.concat(chunks).toString('utf8')
  let status=200, body={}
  const m=u.pathname.match(/^\/api\/tasks\/([^/]+)(\/writeup|\/attachments|\/start|\/abort)?$/)
  if(req.method==='GET'&&u.pathname==='/api/system'){
   body={version:'mock-btfly-1.0',daemon:{pid:process.pid,status:'ok'},modelGateway:{configured:true,models:[{id:'mock-profile'},{id:'mock-lite'}]},docker:{available:false}}
  }else if(req.method==='POST'&&u.pathname==='/api/tasks'){
   created+=1
   const id='bt-'+String(created).padStart(3,'0')
   body={id,status:'queued'}
  }else if(m){
   const id=decodeURIComponent(m[1]), sub=m[2]||''
   if(sub===''&&req.method==='GET'){
    body={id,status:'completed',title:'mock',created_ms:Date.now()}
   }else if(sub==='/writeup'&&req.method==='GET'){
    if(id==='bt-001'){const fence=String.fromCharCode(96,96,96);body={flag:FLAG,writeup:'## 最终 Flag\n'+fence+'\n'+FLAG+'\n'+fence+'\n'}}
    else body={writeup:'分析完成但没有得到 flag。',content:'仅过程记录，未取得答案。'}
   }else if(sub==='/attachments'||sub==='/start'||sub==='/abort'){
    body={ok:true,id}
   }
  }else{
   body={ok:true}
  }
  if(logPath)fs.appendFileSync(logPath,JSON.stringify({method:req.method,path:u.pathname,auth:req.headers['authorization']||'',content_type:req.headers['content-type']||'',body:raw,status})+'\n')
  send(res,status,body)
 })
})
server.listen(0,'127.0.0.1',()=>console.log('PORT '+server.address().port))
`
 const file=path.join(os.tmpdir(),'ccb-mock-btfly-'+process.pid+'-'+Date.now()+'.cjs')
 fs.writeFileSync(file,code)
 const child=cp.spawn(process.execPath,[file,logPath],{stdio:['ignore','pipe','pipe'],windowsHide:true})
 let buf=''
 const port=await new Promise((resolve,reject)=>{
  const timer=setTimeout(()=>reject(new Error('mock BTFLy server start timeout')),5000)
  child.stdout.on('data',d=>{
   buf+=d
   let i
   while((i=buf.indexOf(NL))>=0){
    const line=buf.slice(0,i).trim();buf=buf.slice(i+1)
    if(line.startsWith('PORT ')){clearTimeout(timer);resolve(Number(line.slice(5)))}
   }
  })
  child.on('exit',c=>{clearTimeout(timer);reject(new Error('mock BTFLy server exited '+c))})
 })
 return {child,port,file}
}
function closedPort(){
 return new Promise((resolve,reject)=>{
  const s=http.createServer()
  s.listen(0,'127.0.0.1',()=>{const p=s.address().port;s.close(()=>resolve(p))})
  s.on('error',reject)
 })
}

async function test(){
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-harness-auto-'))
 const install=path.join(tmp,'安装 根')
 const control=path.join(install,'02-Control')
 const appDir=path.join(control,'app')
 const dataRoot=control
 const ws=path.join(dataRoot,'workspace','default')
 const harnessDir=path.join(dataRoot,'settings','harness')
 fs.mkdirSync(appDir,{recursive:true})
 fs.mkdirSync(ws,{recursive:true})
 for(const app of ['archive-host','archive-cli']){
  const src=path.join(bin,exeName(app))
  assert.ok(fs.existsSync(src),'缺少 release 程序：'+src+'（先构建 Rust 或用 CCB_QA_BIN 指定）')
  fs.copyFileSync(src,path.join(appDir,exeName(app)))
 }
 const hostExe=path.join(appDir,'ccb-archive-host.exe')
 const cliExe=path.join(appDir,'ccb-archive-cli.exe')
 const env={...process.env,CCB_DATA_ROOT:dataRoot,CCB_EXE_DIR:appDir,CCB_MODELS_SECRET_DIR:path.join(tmp,'models-secrets'),CCB_CREDENTIAL_DIR:path.join(tmp,'凭据'),LOCALAPPDATA:path.join(tmp,'本机应用数据')}
 const run=(file,args,opt={})=>cp.execFileSync(file,args,{encoding:'utf8',windowsHide:true,stdio:['pipe','pipe','pipe'],env,...opt})
 const local=(op,...args)=>{const out=run(hostExe,['local-request',op],{input:JSON.stringify(args.map(String))});try{return JSON.parse(out)}catch(e){throw new Error('local '+op+' 返回非 JSON: '+String(out).slice(-400))}}
 let id=''
 const request=(op,...args)=>JSON.parse(run(hostExe,['request-stdin',id,op],{input:JSON.stringify(args.map(String)),env:{...env,CCB_EXPECT_ROOT:fs.realpathSync(ws)}}))
 const pingOk=()=>{try{request('ping');return true}catch{return false}}
 const init=JSON.parse(run(cliExe,['init',ws]))
 id=init.workspace_id
 const host=cp.spawn(hostExe,['serve',ws,id],{windowsHide:true,stdio:'ignore',env})
 let mock=null,mockFile=null
 try{
  for(let n=0;n<120;n++){if(pingOk())break;await wait(80)}
  assert.ok(pingOk(),'archive host did not start')
  const root=fs.realpathSync(ws)
  const snap=()=>request('snapshot')
  const row=(snapshot,c,t)=>snapshot.tasks.find(x=>x.contest===c&&x.task===t)
  const revOf=(c,t)=>{
   const r=row(snap(),c,t)
   assert.ok(r,'未找到题目 '+c+'/'+t)
   return r.revision
  }

  const bridge=path.join(tmp,'btfly-bridge')
  fs.mkdirSync(bridge,{recursive:true})
  const btRoot=path.join(install,'03-BTFly','workspace')
  fs.mkdirSync(btRoot,{recursive:true})
  const logPath=path.join(tmp,'mock-btfly-requests.jsonl')
  mock=await startMockBtfly(logPath)
  mockFile=mock.file
  const platform='http://127.0.0.1:'+mock.port
  const daemonFile=path.join(btRoot,'daemon.json')
  fs.writeFileSync(daemonFile,JSON.stringify({baseUrl:platform,token:BT_TOKEN}))
  const readLog=()=>fs.existsSync(logPath)?fs.readFileSync(logPath,'utf8').split(NL).map(s=>s.trim()).filter(Boolean).map(s=>JSON.parse(s)):[]
  const posts=()=>readLog().filter(r=>r.method==='POST'&&r.path==='/api/tasks')
  const safeReq=r=>({method:r.method,path:r.path,status:r.status})

  // ---- 夹具：赛事 c1、题 t1（swarm unresolved）、交接配置（auto=true）
  request('contest','c1','内置 Agent 验收赛')
  request('task','c1','t1','web','自动流转题')
  const report=path.join(tmp,'蜂群自报未解.txt')
  fs.writeFileSync(report,'五路解题全部耗尽预算，自报未解决。'+NL,'utf8')
  request('tool-report','c1','t1','swarm','run1','stage1','unresolved',report,'tr-t1-'+Date.now(),String(revOf('c1','t1')))
  const c1=snap().contests.find(c=>c.id==='c1')
  assert.ok(c1&&typeof c1.event_revision==='number','夹具应生成赛事 c1')
  request('handoff-config','c1',bridge,platform,'true','cfg-auto-1',String(c1.event_revision))
  const cfgView=request('handoff-view','c1','t1')
  assert.ok(cfgView.config&&cfgView.config.auto===true,'夹具交接配置应自动值守开启')
  assert.equal(cfgView.has_token,false,'夹具不应保存平台令牌')
  const autoSet=local('automation-set',root,id,JSON.stringify({patch:{auto_handoff_btfly:true,tick_seconds:5,max_steps:6}}))
  assert.equal(autoSet.ok,true,'automation-set 应成功')
  assert.equal(autoSet.automation.auto_handoff_btfly,true)
  assert.ok(snap().tasks.some(x=>x.task==='t1'&&x.title==='自动流转题'),'夹具 t1 应存在且标题正确')
  console.log('PASS 0 夹具：临时安装布局 + archive-host serve + mock BTFLy(http '+mock.port+') + 赛事/题目/交接配置/自动化已就绪')

  // ---- 1/2) 首次 force tick：handoff-tick 建单投递 → 建 BTFLy 题 → 启动 → 轮询 completed+flag → 写 outbox solved → 收取返回
  const tick1=local('harness-auto-tick',root,id,JSON.stringify({force:true}))
  assert.equal(tick1.ok,true,'首次 auto-tick 应返回 ok=true')
  assert.equal(tick1.enabled,true,'auto_handoff_btfly 开启后 tick 应 enabled=true')
  assert.equal(tick1.btfly&&tick1.btfly.reachable,true,'mock BTFLy /api/system 应可达')
  const log1=readLog()
  const createPosts=log1.filter(r=>r.method==='POST'&&r.path==='/api/tasks')
  assert.equal(createPosts.length,1,'首次 tick 应恰好建 1 个 BTFLy 题：'+JSON.stringify(createPosts.map(safeReq)))
  const created=createPosts[0]
  assert.equal(created.auth,'Bearer '+BT_TOKEN,'POST /api/tasks 应携带 Bearer 令牌（不打印令牌）')
  const createdBody=JSON.parse(created.body)
  assert.equal(createdBody.title,'自动流转题','建题标题应为题目名：'+JSON.stringify(createdBody.title))
  assert.equal(createdBody.category,'web','web 分类应映射为 web：'+JSON.stringify(createdBody.category))
  assert.ok(typeof createdBody.description==='string'&&createdBody.description.length>0,'建题描述应非空')
  assert.ok(createdBody.description.includes('自动流转题'),'建题描述应来自交接 prompt：'+createdBody.description.slice(0,120))
  assert.equal(createdBody.modelProfile,'mock-profile','modelProfile 应取 /api/system 的首个模型')
  const startPosts=log1.filter(r=>r.method==='POST'&&r.path==='/api/tasks/bt-001/start')
  assert.equal(startPosts.length,1,'应调用 POST /api/tasks/bt-001/start 一次')
  assert.equal(startPosts[0].auth,'Bearer '+BT_TOKEN,'start 请求应携带 Bearer 令牌')
  const pollGets=log1.filter(r=>r.method==='GET'&&r.path==='/api/tasks/bt-001')
  assert.ok(pollGets.length>=1,'应轮询 GET /api/tasks/bt-001：'+JSON.stringify(log1.map(safeReq)))
  assert.ok(pollGets[0].auth==='Bearer '+BT_TOKEN,'轮询也应携带 Bearer 令牌')
  const writeupGets=log1.filter(r=>r.method==='GET'&&r.path==='/api/tasks/bt-001/writeup')
  assert.ok(writeupGets.length>=1,'应读取 writeup：'+JSON.stringify(log1.map(safeReq)))
  console.log('PASS 1 auto-tick 建题：POST /api/tasks（Bearer、title=自动流转题、category=web、非空 description、modelProfile）→ start → 轮询 → writeup 全链请求正确')

  const outbox1=path.join(bridge,'outbox','c1-t1-h0001.json')
  assert.ok(fs.existsSync(outbox1),'应写出 outbox c1-t1-h0001.json')
  const ob1=JSON.parse(fs.readFileSync(outbox1,'utf8'))
  assert.equal(ob1.handoff,'h0001');assert.equal(ob1.contest,'c1');assert.equal(ob1.task,'t1')
  assert.equal(ob1.status,'solved','outbox 状态应为 solved：'+JSON.stringify(ob1))
  assert.equal(ob1.flag,FLAG,'outbox flag 应为 mock 返回的 flag')
  assert.equal(ob1.solver,'CTF-BTFly','outbox solver 应为 CTF-BTFly')
  assert.ok(typeof ob1.data==='string'&&ob1.data.includes('bt-001')&&ob1.data.includes('completed'),'outbox data 应记录 BTFLy 任务号与状态：'+ob1.data)
  console.log('PASS 2 outbox 协议：c1-t1-h0001.json 含 handoff/contest/task/status=solved/flag/solver=CTF-BTFly/data')

  const after1=snap()
  const t1=row(after1,'c1','t1')
  assert.ok(t1&&t1.handoff,'t1 应有交接单')
  assert.equal(t1.handoff.state,'returned','收取回传后 t1.handoff.state 应为 returned：'+JSON.stringify(t1.handoff))
  assert.equal(t1.handoff.status,'solved','收取回传后 t1.handoff.status 应为 solved：'+JSON.stringify(t1.handoff))
  assert.equal(t1.handoff.flag,FLAG,'t1.handoff.flag 应为 flag')
  const view1=request('handoff-view','c1','t1')
  assert.ok(view1.result&&typeof view1.result==='object','handoff-view 应带回传结果 result：'+JSON.stringify(Object.keys(view1)))
  assert.equal(view1.result.flag,FLAG,'handoff-view.result.flag 应为 flag：'+JSON.stringify(view1.result))
  assert.equal(view1.result.solver,'CTF-BTFly','handoff-view.result 应保留回传源 CTF-BTFly：'+JSON.stringify(view1.result))
  const handoffRow=Array.isArray(view1.handoffs)?view1.handoffs[view1.handoffs.length-1]:null
  assert.ok(handoffRow&&handoffRow.state==='returned'&&handoffRow.status==='solved','handoff-view.handoffs 应显示 returned/solved：'+JSON.stringify(handoffRow))
  assert.ok(t1.origins&&Object.entries(t1.origins).some(([k,v])=>/btfly/i.test(k)&&v>=1),'t1 origins 应记录 BTFLy 回传来源：'+JSON.stringify(t1.origins))
  console.log('PASS 3 收取归档：snapshot t1.handoff returned/solved/flag，handoff-view 含 BtflyResult 回传源 CTF-BTFly，origins 含 btfly')

  // ---- 幂等：再次 force tick 不重复建题
  const tick1b=local('harness-auto-tick',root,id,JSON.stringify({force:true}))
  assert.equal(tick1b.ok,true,'重复 tick 应 ok=true')
  assert.equal(posts().length,1,'重复 force tick 不应重复建题（POST /api/tasks 计数应仍为 1）：'+posts().length)
  assert.equal(readLog().filter(r=>r.method==='POST'&&r.path==='/api/tasks/bt-001/start').length,1,'重复 tick 不应重复启动已运行任务')
  console.log('PASS 4 幂等：再次 force tick 后 POST /api/tasks 仍为 1，不重复建题/启动')

  // ---- 失败路径：第二题 t2（writeup 无 flag + completed → unsolved）
  request('task','c1','t2','pwn','无解流转题')
  const r2=path.join(tmp,'蜂群自报未解-t2.txt')
  fs.writeFileSync(r2,'第二题同样自报未解决。'+NL,'utf8')
  request('tool-report','c1','t2','swarm','run2','stage1','unresolved',r2,'tr-t2-'+Date.now(),String(revOf('c1','t2')))
  const tick2=local('harness-auto-tick',root,id,JSON.stringify({force:true}))
  assert.equal(tick2.ok,true,'第二题 tick 应 ok=true')
  assert.equal(posts().length,2,'第二题应新建 1 个 BTFLy 任务（累计 2）：'+posts().length)
  const created2=posts()[1]
  const body2=JSON.parse(created2.body)
  assert.equal(body2.title,'无解流转题','第二题建题标题应为 无解流转题：'+JSON.stringify(body2.title))
  assert.equal(body2.category,'pwn','pwn 分类应映射为 pwn：'+JSON.stringify(body2.category))
  assert.equal(created2.auth,'Bearer '+BT_TOKEN,'第二题建题同样应携带 Bearer 令牌')
  assert.ok(readLog().some(r=>r.method==='POST'&&r.path==='/api/tasks/bt-002/start'),'第二题应调用 /api/tasks/bt-002/start')
  const outbox2=path.join(bridge,'outbox','c1-t2-h0001.json')
  assert.ok(fs.existsSync(outbox2),'应写出第二题 outbox c1-t2-h0001.json')
  const ob2=JSON.parse(fs.readFileSync(outbox2,'utf8'))
  assert.equal(ob2.status,'unsolved','无 flag 时 outbox 状态应为 unsolved：'+JSON.stringify(ob2))
  assert.ok(!Object.prototype.hasOwnProperty.call(ob2,'flag'),'unsolved outbox 不得包含 flag 字段：'+JSON.stringify(ob2))
  assert.equal(ob2.solver,'CTF-BTFly');assert.equal(ob2.handoff,'h0001');assert.equal(ob2.task,'t2')
  const t2=row(snap(),'c1','t2')
  assert.equal(t2.handoff.state,'returned','第二题收取后 handoff.state 应为 returned：'+JSON.stringify(t2.handoff))
  assert.equal(t2.handoff.status,'unsolved','第二题 handoff.status 应为 unsolved：'+JSON.stringify(t2.handoff))
  console.log('PASS 5 无 flag 失败路径：第二题 outbox status=unsolved 且无 flag 字段，handoff returned/unsolved')

  // ---- daemon 不可达路径：第三题 t3，daemon 指向无监听端口
  request('task','c1','t3','misc','离线流转题')
  const r3=path.join(tmp,'蜂群自报未解-t3.txt')
  fs.writeFileSync(r3,'第三题自报未解决，但守护进程不可达。'+NL,'utf8')
  request('tool-report','c1','t3','swarm','run3','stage1','unresolved',r3,'tr-t3-'+Date.now(),String(revOf('c1','t3')))
  const dead=await closedPort()
  fs.writeFileSync(daemonFile,JSON.stringify({baseUrl:'http://127.0.0.1:'+dead,token:BT_TOKEN}))
  let tick3=null,tick3Err=null
  try{tick3=local('harness-auto-tick',root,id,JSON.stringify({force:true}))}catch(e){tick3Err=e}
  assert.equal(tick3Err,null,'daemon 不可达时 tick 不应抛异常：'+(tick3Err&&tick3Err.message))
  assert.equal(tick3.ok,true,'daemon 不可达时 tick 仍应返回 ok=true')
  assert.equal(tick3.enabled,true)
  assert.equal(tick3.btfly&&tick3.btfly.reachable,false,'daemon 不可达时 btfly.reachable 应为 false：'+JSON.stringify(tick3.btfly))
  assert.ok(typeof tick3.btfly.error==='string'&&tick3.btfly.error.length>0,'应返回中文不可达原因：'+JSON.stringify(tick3.btfly))
  const outbox3=path.join(bridge,'outbox','c1-t3-h0001.json')
  assert.equal(fs.existsSync(outbox3),false,'daemon 不可达时不得写出 outbox')
  assert.equal(posts().length,2,'daemon 不可达时不得向 /api/tasks 发建题请求')
  const stateFile=path.join(harnessDir,'state.json')
  assert.ok(fs.existsSync(stateFile),'应写出 state.json')
  const st=JSON.parse(fs.readFileSync(stateFile,'utf8'))
  const entries=Object.entries(st.btfly||{}).map(([k,v])=>Object.assign({key:k},v))
  const e3=entries.find(e=>e.contest==='c1'&&e.task==='t3')
  assert.ok(e3,'state.json 应保留 c1/t3 的映射记录（含 last_error）：'+JSON.stringify(entries.map(e=>({key:e.key,task:e.task,status:e.status,err:!!e.last_error}))))
  assert.ok(typeof e3.last_error==='string'&&e3.last_error.length>0,'state.json c1/t3 记录应包含 last_error：'+JSON.stringify(e3))
  assert.ok(!e3.last_error.includes(BT_TOKEN),'last_error 不得包含令牌')
  const actions3=JSON.stringify(tick3.actions||[])
  assert.ok(actions3.includes('btfly_create')&&actions3.includes('"ok":false'),'tick actions 应记录 btfly_create 失败：'+actions3.slice(0,400))
  console.log('PASS 6 daemon 不可达：tick ok=true/reachable=false，无 outbox、无建题请求，state.json 记 last_error 且不含令牌')

  // ---- 间隔守护：不带 force 立即再 tick 应 skipped=interval
  const tick4=local('harness-auto-tick',root,id,'{}')
  assert.equal(tick4.ok,true,'间隔内 tick 应 ok=true')
  assert.equal(tick4.skipped,'interval','tick_seconds 间隔内应返回 skipped=interval：'+JSON.stringify(tick4))
  console.log('PASS 7 间隔守护：不带 force 立即 tick 返回 skipped=interval')
  console.log('HARNESS AUTO CHECK PASSED')
 }finally{
  try{mock&&mock.child.kill()}catch{}
  try{mockFile&&fs.existsSync(mockFile)&&fs.unlinkSync(mockFile)}catch{}
  try{host&&host.kill()}catch{}
  try{fs.rmSync(tmp,{recursive:true,force:true})}catch{}
 }
}
test().catch(e=>{console.error('FAILED:',e&&e.message||e);process.exit(1)})
