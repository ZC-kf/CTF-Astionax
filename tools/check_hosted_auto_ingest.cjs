// 根因回归：archive-host serve 独占工作区锁期间，harness-auto-tick 的自动拉题必须经后台转发并成功入档。
// 运行: CCB_QA_BIN=target/debug node tools/check_hosted_auto_ingest.cjs
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),cp=require('node:child_process'),os=require('node:os'),http=require('node:http')
const NL=String.fromCharCode(10)
const bin=path.resolve(process.env.CCB_QA_BIN||'target/debug')
const wait=ms=>new Promise(r=>setTimeout(r,ms))

async function test(){
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-hosted-ingest-'))
 const install=path.join(tmp,'安装 根'), control=path.join(install,'02-Control'), appDir=path.join(control,'app')
 const dataRoot=control, ws=path.join(dataRoot,'workspace','default'), harnessDir=path.join(dataRoot,'settings','harness')
 fs.mkdirSync(appDir,{recursive:true}); fs.mkdirSync(ws,{recursive:true})
 for(const app of ['archive-host','archive-cli']){
  const src=path.join(bin,'ccb-'+app+'.exe')
  assert.ok(fs.existsSync(src),'缺少程序：'+src)
  fs.copyFileSync(src,path.join(appDir,'ccb-'+app+'.exe'))
 }
 const hostExe=path.join(appDir,'ccb-archive-host.exe'), cliExe=path.join(appDir,'ccb-archive-cli.exe')
 const env={...process.env,CCB_DATA_ROOT:dataRoot,CCB_EXE_DIR:appDir,CCB_MODELS_SECRET_DIR:path.join(tmp,'models-secrets'),CCB_CREDENTIAL_DIR:path.join(tmp,'凭据'),LOCALAPPDATA:path.join(tmp,'本机应用数据')}
 const run=(file,args,opt={})=>cp.execFileSync(file,args,{encoding:'utf8',windowsHide:true,stdio:['pipe','pipe','pipe'],env,...opt})
 const local=(op,...args)=>{const out=run(hostExe,['local-request',op],{input:JSON.stringify(args.map(String))});try{return JSON.parse(out)}catch(e){throw new Error('local '+op+' 返回非 JSON: '+out)}}
 let id=''
 const request=(op,...args)=>JSON.parse(run(hostExe,['request-stdin',id,op],{input:JSON.stringify(args.map(String)),env:{...env,CCB_EXPECT_ROOT:fs.realpathSync(ws)}}))
 const pingOk=()=>{try{request('ping');return true}catch{return false}}
 id=JSON.parse(run(cliExe,['init',ws])).workspace_id
 const hits=[]
 const srv=http.createServer((req,res)=>{
  const u=new URL(req.url||'/','http://127.0.0.1')
  hits.push(req.method+' '+u.pathname+'?'+u.search)
  const send=(code,body)=>{res.writeHead(code,{'content-type':'application/json; charset=utf-8'});res.end(JSON.stringify(body))}
  if(u.pathname==='/api/v1/challenges') return send(200,{success:true,data:[{id:1,name:'托管同步题',category:'web',value:100,type:'standard',solved_by_me:false}]})
  if(u.pathname==='/api/v1/challenges/1') return send(200,{success:true,data:{id:1,name:'托管同步题',category:'web',value:100,type:'standard',description:'<p>托管同步题干：从平台归档。</p>',connection_info:'',files:[]}})
  if(u.pathname==='/api/v1/users/me/solves') return send(200,{success:true,data:[]})
  return send(200,{success:true,data:[]})
 })
 await new Promise(r=>srv.listen(0,'127.0.0.1',r))
 const ctfdPort=srv.address().port
 const localAsync=(op,...args)=>new Promise((resolve,reject)=>{
  const child=cp.execFile(hostExe,['local-request',op],{encoding:'utf8',windowsHide:true,env,maxBuffer:8*1024*1024},(err,stdout,stderr)=>{
   if(err) return reject(new Error('local '+op+' failed: '+String(stderr||err.message).slice(-400)))
   try{resolve(JSON.parse(stdout))}catch(e){reject(new Error('local '+op+' 返回非 JSON: '+stdout))}
  })
  child.stdin.end(JSON.stringify(args.map(String)))
 })
 const host=cp.spawn(hostExe,['serve',ws,id],{windowsHide:true,stdio:'ignore',env})
 try{
  for(let n=0;n<120;n++){if(pingOk())break;await wait(80)}
  assert.ok(pingOk(),'archive host did not start')
  const root=fs.realpathSync(ws)
  request('contest','c1','托管同步赛')
  const saved=local('platform-save',root,id,JSON.stringify({kind:'ctfd',base_url:'http://127.0.0.1:'+ctfdPort,token:'ctfd-test-token',contest:'c1',auto_sync:true,apply_swarm:false}))
  assert.equal(saved.ok,true,'platform-save 应成功')
  const auto=local('automation-set',root,id,JSON.stringify({patch:{auto_handoff_btfly:false,tick_seconds:5}}))
  assert.equal(auto.ok,true,'automation-set 应成功')
  const tick=await localAsync('harness-auto-tick',root,id,JSON.stringify({force:true}))
  assert.equal(tick.ok,true,'auto-tick 应返回 ok')
  const snap=request('snapshot')
  const task=snap.tasks.find(x=>x.contest==='c1'&&x.title==='托管同步题')
  assert.ok(task,'自动拉题应经托管后台入档（找不到 托管同步题）；tick='+JSON.stringify(tick)+' hits='+JSON.stringify(hits))
  const pcfg=JSON.parse(fs.readFileSync(path.join(dataRoot,'settings','platform.json'),'utf8'))
  assert.equal(pcfg.auto_ingest&&pcfg.auto_ingest.ok,true,'auto_ingest.ok 应为 true：'+JSON.stringify(pcfg.auto_ingest))
  assert.ok((pcfg.last_sync_ms||0)>0,'last_sync_ms 应 > 0')
  assert.ok(!String(pcfg.last_error||'').includes('互斥锁'),'不应出现工作区锁错误：'+pcfg.last_error)
  assert.ok(hits.some(h=>h.includes('/api/v1/challenges?')),'应请求题目列表')
  assert.ok(hits.some(h=>h.includes('/api/v1/challenges/1')),'应请求题目详情')
  const status=local('automation-status',root,id,'{}')
  const rule=(status.rules||[]).find(r=>r.id==='platform_auto_sync')
  assert.equal(rule&&rule.state,'ok','automation-status 平台规则应为 ok：'+JSON.stringify(rule))
  console.log('HOSTED AUTO INGEST PASSED task='+task.task+' http_hits='+hits.length+' rule='+JSON.stringify({state:rule.state,detail:rule.detail}))
 } finally {
  try{request('shutdown')}catch(e){}
  host.kill(); srv.close(); await wait(200)
  try{fs.rmSync(tmp,{recursive:true,force:true})}catch(e){}
 }
}
test().catch(e=>{console.error('FAILED',e&&e.stack||e);process.exit(1)})
