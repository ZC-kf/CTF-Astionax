// R3 流式 Agent worker 基准：对比逐任务 spawn harness-job-worker 进程 vs core-serve 进程内常驻 worker 线程池。
// 用法: node tools/bench_stream_worker.cjs --bin <release dir> [--label old|new] [--n 4] [--delay 700] [--json out.json]
const cp=require('node:child_process');
const fs=require('node:fs');
const http=require('node:http');
const os=require('node:os');
const path=require('node:path');

const argv=process.argv.slice(2);
const opt=(name,fallback)=>{const i=argv.indexOf(name);return i>=0&&i+1<argv.length?argv[i+1]:fallback};
const BIN_DIR=path.resolve(opt('--bin','target/release'));
const LABEL=opt('--label',path.basename(BIN_DIR));
const N=Math.max(1,Number.parseInt(opt('--n','4'),10)||4);
const DELAY=Math.max(50,Number.parseInt(opt('--delay','700'),10)||700);
const JSON_OUT=opt('--json','');
const HOST=path.join(BIN_DIR,'ccb-archive-host.exe');
const CLI=path.join(BIN_DIR,'ccb-archive-cli.exe');
for(const exe of [HOST,CLI]){if(!fs.existsSync(exe)){console.error('missing binary: '+exe);process.exit(1)}}

const tempRoot=fs.mkdtempSync(path.join(process.env.CCB_BENCH_TMP||process.env.TMPDIR||os.tmpdir(),'ccb-bench-stream-'));
const dataRoot=path.join(tempRoot,'data');
const credRoot=path.join(tempRoot,'cred');
const modelSecretRoot=path.join(tempRoot,'model-secrets');
const ws=path.join(tempRoot,'workspace');
// 复制一份到临时目录运行：避免与正在运行的 ZC_ZKT 实例同名/同路径混淆进程统计，也避免锁文件。
const runBin=path.join(tempRoot,'bin');fs.mkdirSync(runBin,{recursive:true});
const RUN_HOST=path.join(runBin,'ccb-archive-host.exe');
const RUN_CLI=path.join(runBin,'ccb-archive-cli.exe');
fs.copyFileSync(HOST,RUN_HOST);fs.copyFileSync(CLI,RUN_CLI);
const env={...process.env,CCB_DATA_ROOT:dataRoot,CCB_CREDENTIAL_DIR:credRoot,CCB_MODELS_SECRET_DIR:modelSecretRoot,CCB_HANDOFF_TICK_MS:'3600000'};
const runSync=(file,args,input)=>cp.spawnSync(file,args,{input,encoding:'utf8',windowsHide:true,env,timeout:30000});
const since=t=>Number(process.hrtime.bigint()-t)/1e6;
const round=n=>Math.round(n*100)/100;
const stats=arr=>{const s=[...arr].sort((a,b)=>a-b);const q=p=>s[Math.min(s.length-1,Math.floor(s.length*p))];return{n:s.length,min_ms:round(s[0]),p50_ms:round(q(0.5)),max_ms:round(s[s.length-1])}};

let mockServer=null,core=null,sampler=null;
(async()=>{
 const init=runSync(RUN_CLI,['init',ws]);
 if(init.status!==0)throw new Error('init failed: '+(init.stderr||init.stdout));
 const wid=JSON.parse(init.stdout).workspace_id;
 const root=fs.realpathSync(ws);
 const mockKey='mock-key-stream-bench';
 mockServer=http.createServer((req,res)=>{
  const chunks=[];req.on('data',c=>chunks.push(c));
  req.on('end',()=>{
   const u=new URL(req.url||'/','http://127.0.0.1');
   const auth=req.headers['authorization']||'';
   if(req.method==='GET'&&u.pathname==='/v1/models'){
    res.writeHead(auth==='Bearer '+mockKey?200:401,{'content-type':'application/json'});
    res.end(JSON.stringify(auth==='Bearer '+mockKey?{object:'list',data:[{id:'mock-pro',owned_by:'mock'}]}:{error:{message:'bad key'}}));return;
   }
   if(req.method==='POST'&&u.pathname==='/v1/chat/completions'){
    if(auth!=='Bearer '+mockKey){res.writeHead(401,{'content-type':'application/json'});res.end(JSON.stringify({error:{message:'bad key'}}));return;}
    let body={};try{body=JSON.parse(Buffer.concat(chunks).toString('utf8'))}catch{}
    const content='收到，这是流式延迟基准回复。';
    const respond=()=>{
     if(body.stream===true){
      const c1={id:'chatcmpl-bench',object:'chat.completion.chunk',choices:[{index:0,delta:{content},finish_reason:null}]};
      const c2={id:'chatcmpl-bench',object:'chat.completion.chunk',choices:[{index:0,delta:{},finish_reason:'stop'}]};
      res.writeHead(200,{'content-type':'text/event-stream; charset=utf-8'});
      res.end('data: '+JSON.stringify(c1)+'\n\ndata: '+JSON.stringify(c2)+'\n\ndata: [DONE]\n\n');
     }else{
      res.writeHead(200,{'content-type':'application/json; charset=utf-8'});
      res.end(JSON.stringify({id:'chatcmpl-bench',object:'chat.completion',choices:[{index:0,message:{role:'assistant',content},finish_reason:'stop'}]}));
     }
    };
    setTimeout(respond,DELAY);return;
   }
   res.writeHead(404,{'content-type':'application/json'});res.end('{}');
  });
 });
 await new Promise(r=>mockServer.listen(0,'127.0.0.1',r));
 const mockBase='http://127.0.0.1:'+mockServer.address().port+'/v1';
 const local=(op,args)=>{
  const r=runSync(RUN_HOST,['local-request',op],JSON.stringify(args.map(String)));
  if(r.status!==0)throw new Error('local '+op+' failed: '+((r.stderr||'')+(r.stdout||'')).slice(0,400));
  return JSON.parse(r.stdout);
 };
 const saved=local('models-save-interface',[JSON.stringify({alias:'mock-api',vendor:'custom',protocol:'openai-chat',base_url:mockBase,models:[{id:'mock-pro'}],enabled_models:['mock-pro'],enabled:true})]);
 if(!saved||!saved.ok||!saved.interface||!saved.interface.id)throw new Error('save interface failed: '+JSON.stringify(saved).slice(0,300));
 const ifaceId=saved.interface.id;
 local('models-set-secret',[ifaceId,mockKey]);
 const bound=local('models-binding-set',[JSON.stringify({console:{agent:{interface:ifaceId,model:'mock-pro'}},apply:true})]);
 if(!bound||bound.ok!==true)throw new Error('binding failed: '+JSON.stringify(bound).slice(0,400));

 // PowerShell 采样器：在任务期间统计 ccb-archive-host 进程峰值/线程峰值/累计 CPU 秒
 const samplerPath=path.join(tempRoot,'sample.ps1');
 fs.writeFileSync(samplerPath,`param([string]$TargetPath)
$ErrorActionPreference='SilentlyContinue'
$deadline=(Get-Date).AddMilliseconds(4500)
$maxc=0;$maxth=0;$cpu=@{};$total=0.0;$peakInfo='';$seen=@{}
while((Get-Date) -lt $deadline){
 $ps=@(Get-Process -Name 'ccb-archive-host' -ErrorAction SilentlyContinue | Where-Object { $_.Path -and ([IO.Path]::GetFullPath($_.Path) -ieq [IO.Path]::GetFullPath($TargetPath)) })
 foreach($p in $ps){ if(-not $seen.ContainsKey([string]$p.Id)){ $cl=(Get-CimInstance Win32_Process -Filter ("ProcessId=" + $p.Id) -ErrorAction SilentlyContinue); $seen[[string]$p.Id]=("" + $p.Id + " start=" + $cl.CreationDate + " cmd=" + $cl.CommandLine) } }
 if($ps.Count -gt 0){
  if($ps.Count -gt $maxc){$maxc=$ps.Count; $peakInfo=(($ps | ForEach-Object { $cl=(Get-CimInstance Win32_Process -Filter ("ProcessId=" + $_.Id) -ErrorAction SilentlyContinue).CommandLine; ("" + $_.Id + ":" + $cl) }) -join ' || ')}
  $th=0
  foreach($p in $ps){
   if($p.Threads){$th += @($p.Threads).Count}
   $c=$p.CPU
   if($null -ne $c){
    $k=[string]$p.Id
    if($cpu.ContainsKey($k)){ $d=$c-$cpu[$k]; if($d -gt 0){$total += $d} }
    $cpu[$k]=$c
   }
  }
  if($th -gt $maxth){$maxth=$th}
 }
 Start-Sleep -Milliseconds 25
}
Write-Output ("BENCH_SAMPLER max_processes=" + $maxc + " max_threads=" + $maxth + " cpu_seconds=" + [math]::Round($total,3) + " seen=" + (($seen.Values) -join ' || '))
`);
 sampler=cp.spawn(process.env.PWSH||'pwsh',['-NoProfile','-File',samplerPath,'-TargetPath',RUN_HOST],{windowsHide:true,stdio:['ignore','pipe','pipe']});
 let samplerOut='';sampler.stdout.on('data',c=>samplerOut+=c.toString());
 await new Promise(r=>setTimeout(r,450));

 core=cp.spawn(RUN_HOST,['core-serve',ws,wid],{env,windowsHide:true,stdio:['pipe','pipe','pipe']});
 let nextId=0;const pending=new Map();let buffer='';let coreErr='';
 core.stderr.on('data',c=>coreErr+=c.toString());
 core.stdout.setEncoding('utf8');
 core.stdout.on('data',chunk=>{
  buffer+=chunk;let idx;
  while((idx=buffer.indexOf('\n'))>=0){
   const line=buffer.slice(0,idx);buffer=buffer.slice(idx+1);
   if(!line.trim())continue;
   let msg;try{msg=JSON.parse(line)}catch{continue}
   const w=pending.get(msg.id);if(!w)continue;pending.delete(msg.id);
   if(msg.error!=null)w.reject(new Error(String(msg.error)));else w.resolve(msg.result);
  }
 });
 const rpc=(kind,op,args)=>{
  const id=++nextId;const t=process.hrtime.bigint();
  return new Promise((resolve,reject)=>{
   pending.set(id,{resolve:result=>resolve({result,ms:since(t)}),reject});
   core.stdin.write(JSON.stringify({id,kind,op,args})+'\n');
  });
 };
 const t0=process.hrtime.bigint();
 const ping=await rpc('request','ping',[]);
 const startupMs=since(t0);
 if(ping.result.workspace_id!==wid)throw new Error('workspace mismatch');
 // 并发发起 N 个流式任务（每个 mock 模型延迟 DELAY ms）
 const startT=process.hrtime.bigint();
 const started=await Promise.all(Array.from({length:N},(_,i)=>rpc('local','harness-chat-start',[JSON.stringify({text:`流式延迟基准 ${i}`,max_steps:1,approval:'confirm'})]).then(({result,ms})=>({result,ms}))));
 const startMs=started.map(x=>x.ms);
 if(started.some(x=>!x.result||x.result.ok!==true||!x.result.job))throw new Error('start failed: '+JSON.stringify(started).slice(0,600));
 const jobs=started.map(x=>x.result.job);
 const states={};const doneAt={};const errors={};
 const deadline=Date.now()+20000;
 while(Object.keys(doneAt).length<jobs.length && Date.now()<deadline){
  for(const job of jobs){
   if(doneAt[job])continue;
   try{
    const {result}=await rpc('local','harness-job-poll',[JSON.stringify({job,after:0})]);
    states[job]=result&&result.state;
    if(result&&result.state==='error')errors[job]=result.error||(result.result&&result.result.error)||JSON.stringify(result).slice(0,300);
    if(result&&(result.state==='done'||result.state==='error'))doneAt[job]=since(startT);
   }catch{}
  }
  if(Object.keys(doneAt).length<jobs.length)await new Promise(r=>setTimeout(r,40));
 }
 const totalMs=since(startT);
 const results={ok:true,label:LABEL,binary:HOST,bin_copy:RUN_HOST,n:N,mock_delay_ms:DELAY,startup_ms:round(startupMs),start_latency:stats(startMs),jobs_total_ms:round(totalMs),job_states:states,error_text:errors,all_done:Object.values(states).every(s=>s==='done'),error_states:Object.entries(states).filter(([,s])=>s!=='done').map(([j,s])=>({job:j,state:s})),core_stderr_tail:coreErr.slice(-500)};
 // 等采样器结束
 const samplerText=await new Promise(resolve=>{let out=samplerOut;sampler.once('exit',()=>setTimeout(()=>resolve(samplerOut),100));setTimeout(()=>resolve(samplerOut),5000)});
 results.sampler_raw=samplerText.trim();
 const m=/max_processes=(\d+)\s+max_threads=(\d+)\s+cpu_seconds=([0-9.]+)/.exec(samplerText);
 if(m){results.peak_host_processes=Number(m[1]);results.peak_host_threads=Number(m[2]);results.cpu_seconds=Number(m[3]);}
 try{await rpc('request','shutdown',[])}catch{}
 await new Promise(r=>{const t=setTimeout(()=>{try{core.kill()}catch{}r()},1500);if(core.exitCode!==null)r();else core.once('exit',()=>{clearTimeout(t);r()})});
 console.log(`[${LABEL}] n=${N} start p50=${results.start_latency.p50_ms}ms max=${results.start_latency.max_ms}ms jobs_total=${results.jobs_total_ms}ms all_done=${results.all_done} peak_processes=${results.peak_host_processes} peak_threads=${results.peak_host_threads} cpu_s=${results.cpu_seconds}`);
 if(!results.all_done)console.log('states',JSON.stringify(states),'errors',JSON.stringify(errors),'stderr',results.core_stderr_tail);
 if(JSON_OUT){fs.writeFileSync(path.resolve(JSON_OUT),JSON.stringify(results,null,2)+'\n');console.log('wrote',path.resolve(JSON_OUT));}
 if(!results.all_done)process.exitCode=2;
})().catch(e=>{console.error('FAILED:',e&&e.stack||e);process.exitCode=1}).finally(()=>{
 try{mockServer&&mockServer.close()}catch{}
 try{core&&core.kill()}catch{}
 try{sampler&&sampler.kill()}catch{}
 try{fs.rmSync(tempRoot,{recursive:true,force:true})}catch{}
});
