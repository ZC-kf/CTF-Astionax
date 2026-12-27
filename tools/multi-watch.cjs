// Offline throughput test with isolated UTF-8 inputs. No desktop capture or account access.
const fs=require('node:fs'),cp=require('node:child_process'),path=require('node:path'),os=require('node:os')
const assert=require('node:assert/strict')
const {setTimeout:delay}=require('node:timers/promises')
const bin=path.resolve(process.argv[2]||'target/portable/release')
const cli=path.join(bin,'ccb-archive-cli.exe'),exe=path.join(bin,'ccb-archive-host.exe')
const invoke=(p,...args)=>JSON.parse(cp.execFileSync(p,args,{windowsHide:true,encoding:'utf8',stdio:['ignore','pipe','pipe'],timeout:30000}))
const folder=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-fanout-'))
const root=path.join(folder,'本机 资料')
let id,host
const request=(...tail)=>invoke(exe,'request',id,...tail)
async function start(){
  const t=performance.now()
  host=cp.spawn(exe,['serve',root,id],{windowsHide:true,stdio:'ignore'})
  for(;;){
    try{request('ping');break}catch(e){if(performance.now()-t>30000||host.exitCode!==null)throw e}
    await delay(70)
  }
  const snap=request('snapshot')
  return {snap,ms:Math.round(performance.now()-t)}
}
async function close(){
  if(!host||host.exitCode!==null)return
  request('shutdown')
  for(let i=0;i<100&&host.exitCode===null;i++)await delay(50)
  assert.equal(host.exitCode,0)
}
async function main(){
  const count=8,rounds=5,batch=250
  const names=Array.from({length:count},(_,i)=>'t'+i)
  const file=t=>path.join(folder,t+'.log')
  id=invoke(cli,'init',root).workspace_id
  invoke(cli,'contest',root,'local','并发归档验收')
  for(const key of names){
    invoke(cli,'task',root,'local',key,'材料',key)
    fs.writeFileSync(file(key),'')
  }
  const cold=await start()
  assert.equal(cold.snap.tasks.length,count)
  for(const [n,key] of names.entries()){
    const v=request('watch','local',key,n%2?'note':'swarm','local',file(key))
    assert.equal(v.status.revision,0)
  }
  const timings=[]
  for(let n=1;n<=rounds;n++){
    const unseen=new Set(names),stamp=performance.now()
    for(const t of names){
      fs.appendFileSync(file(t),Array.from({length:batch},(_,i)=>t+' 记录 '+((n-1)*batch+i+1)+'\n').join(''))
    }
    while(unseen.size){
      await delay(130)
      const watchers=request('watch-status')
      assert(!watchers.some(w=>w.status.error))
      if(watchers.some(w=>unseen.has(w.task)&&w.status.revision===n)){
        const view=request('snapshot')
        for(const row of view.tasks){
          if(row.revision===n&&unseen.delete(row.task))timings.push(Math.round(performance.now()-stamp))
        }
      }
      assert(performance.now()-stamp<30000,'watch timeout')
    }
  }
  await close()
  const reopened=await start()
  assert.deepEqual(reopened.snap.watchers,[])
  for(const t of reopened.snap.tasks){
    assert.equal(t.revision,rounds)
    const list=request('timeline','local',t.task,'0').items.reverse()
    const body=Buffer.concat(list.map(v=>fs.readFileSync(path.join(root,t.path,v.path))))
    assert.deepEqual(body,fs.readFileSync(file(t.task)))
  }
  // Outside the latency sample: append a line that crosses the normal
  // block inside a UTF-8 code point. Reopen before the terminating CRLF.
  const largeFile=file(names[0])
  const big=Buffer.concat([Buffer.alloc(4*1024*1024-1,120),Buffer.from('中文边界')])
  fs.appendFileSync(largeFile,big)
  const attach=()=>request('watch','local',names[0],'swarm','local',largeFile).status
  const partial=attach()
  assert.equal(partial.pending_bytes,big.length)
  assert.equal(partial.revision,rounds)
  await close()
  fs.appendFileSync(largeFile,'\r\n下一行\n')
  const restart=await start()
  assert.deepEqual(restart.snap.watchers,[])
  const large=attach()
  assert.equal(large.revision,rounds+1)
  assert.equal(large.pending_bytes,Buffer.byteLength('下一行\n'))
  for(let i=0;i<80;i++){
    if(request('watch-status')[0].status.revision===rounds+2)break
    await delay(100)
  }
  const snap=request('snapshot')
  const task=snap.tasks.find(t=>t.task===names[0])
  assert.equal(task.revision,rounds+2)
  const history=request('timeline','local',task.task,'0').items.reverse()
  const all=Buffer.concat(history.map(v=>fs.readFileSync(path.join(root,task.path,v.path))))
  assert.equal(Buffer.compare(all,fs.readFileSync(largeFile)),0)
  await close()
  const sorted=timings.slice().sort((a,b)=>a-b)
  const p95=sorted[Math.ceil(sorted.length*0.95)-1]
  const report={sources:count,batches:rounds,total_lines:count*rounds*batch,first_snapshot_ms:cold.ms,
    reopen_ms:reopened.ms,ms:timings,p95_ms:p95,max_ms:sorted.at(-1),all_bytes_verified:true,large_record_bytes:big.length+2,partial_restart_verified:true}
  console.log(report)
  fs.mkdirSync('target/ui-qa',{recursive:true})
  fs.writeFileSync('target/ui-qa/multi-watch.json',JSON.stringify(report,null,2))
  assert(p95<=2000,'source-to-snapshot P95 exceeded 2 seconds')
}
main().catch(e=>{console.error(e);process.exitCode=1}).finally(async()=>{
  if(host&&host.exitCode===null){try{await close()}catch{host.kill()}}
  if(path.dirname(folder)===os.tmpdir()&&path.basename(folder).startsWith('ccb-fanout-'))
    fs.rmSync(folder,{recursive:true,force:true,maxRetries:5})
})
