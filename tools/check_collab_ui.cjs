// 解题协作页（V-P0-14）真实浏览器 E2E：ui/dist + Tauri mock。
// 覆盖：候选池分组/状态、选中题读取提示词、复制提示词、下载解题包、我来解/交回、错误 flag 保留、正确 flag 移出、同步、flag 不落 localStorage/sessionStorage、请求 args 不带多余敏感信息。
const fs=require('node:fs'),path=require('node:path'),http=require('node:http'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..'),dist=path.join(root,'ui','dist');
function loadPlaywright(){
  const tries=[];
  for(const m of ['playwright-core','playwright']){try{return require(m)}catch(e){tries.push(m)}}
  if(process.env.PW_CORE){try{return require(process.env.PW_CORE)}catch(e){tries.push(process.env.PW_CORE)}}
  throw new Error('未找到 playwright-core（尝试：'+tries.join(', ')+'）');
}
function chromePath(){
  if(process.env.CHROME_PATH&&fs.existsSync(process.env.CHROME_PATH))return process.env.CHROME_PATH;
  const base=path.join(process.env.LOCALAPPDATA||'','ms-playwright');
  if(fs.existsSync(base)){
    const dirs=fs.readdirSync(base).filter(d=>/^chromium-\d+$/.test(d)).sort().reverse();
    for(const d of dirs){const exe=path.join(base,d,'chrome-win64','chrome.exe');if(fs.existsSync(exe))return exe}
  }
  return undefined;
}
const MIME={'.html':'text/html; charset=utf-8','.js':'text/javascript; charset=utf-8','.css':'text/css; charset=utf-8','.svg':'image/svg+xml','.png':'image/png','.json':'application/json','.woff2':'font/woff2'};
function startServer(){
  return new Promise(resolve=>{
    const server=http.createServer((req,res)=>{
      const u=new URL(req.url,'http://127.0.0.1');
      if(u.pathname==='/favicon.ico'){res.writeHead(204);return res.end()}
      const rel=u.pathname==='/'?'index.html':u.pathname.replace(/^\/+/,'');
      const file=path.join(dist,rel);
      if(!file.startsWith(dist)||!fs.existsSync(file)){res.writeHead(404);return res.end('not found')}
      res.writeHead(200,{'content-type':MIME[path.extname(file)]||'application/octet-stream'});
      fs.createReadStream(file).pipe(res);
    });
    server.listen(0,'127.0.0.1',()=>resolve({server,url:`http://127.0.0.1:${server.address().port}/`}));
  });
}
function mockTauri(){
  const now=Date.now();
  const session={instance:'inst-collab',root:'C:\\\\Mock 工作区',workspace_id:'W-C',pid:4242};
  const contest={id:'C1',name:'2026 协作测试赛',created_ms:now-7200000,event_revision:1,started_ms:now-3600000,equipment:[],wallets:[],handoff_config:{bridge:'',platform:'',auto:false,event_revision:0}};
  const snap=()=>({timeline:{first_hash:null,items:[],revision:0,head:'h'},watchers:[],contests:[contest],tasks:[{id:'hard-1',task:'困难隐写',title:'困难隐写',score:500,category:'Misc',solved_by_me:false}],workspace_id:'W-C',as_of_ms:Date.now()});
  const baseEntries=[
    {task_id:'hard-1',title:'困难隐写',difficulty:'困难',score:500,source:'hard_start',status:'active',attempts:1,enqueued_ms:now-600000,started_ms:now-300000,prompt_version:1},
    {task_id:'med-1',title:'中等逆向',difficulty:'中等',score:300,source:'pool',status:'queued',attempts:0,enqueued_ms:now-400000,prompt_version:1},
    {task_id:'med-2',title:'中等杂项',difficulty:'中等',score:250,source:'pool',status:'human_working',attempts:0,enqueued_ms:now-300000,prompt_version:1},
    {task_id:'easy-1',title:'简单签到',difficulty:'简单',score:100,source:'pool',status:'returned',attempts:2,enqueued_ms:now-200000,prompt_version:1},
  ];
  let entries=baseEntries.map(e=>({...e}));
  const solved=[];
  const pool=()=>({ok:true,contest:'C1',updated_ms:Date.now(),active_task:entries.find(e=>e.status==='active')?.task_id??null,entries:entries.map(e=>({...e})),solved_recent:solved.map(e=>({...e}))});
  const mock={ops:[],calls:[],clipboard:[],probePlatform:0};
  window.__mock=mock;
  const callbacks={};let nextCb=1;
  window.__TAURI_INTERNALS__={
    invoke:async(cmd,payload)=>{
      if(cmd==='plugin:event|listen'){callbacks['listen_'+(payload&&payload.event)]=payload&&payload.handler;return 1}
      if(cmd==='plugin:event|unlisten')return null;
      if(cmd==='archive'){
        const op=payload.op,args=payload.args||[];
        mock.ops.push(op);
        if(op.startsWith('collab-')||op==='platform-status')mock.calls.push({op,args});
        switch(op){
          case 'boot':return {state:'opened',session,workspace:session.root,created:false,external:false,last_contest:'C1',notices:[]};
          case 'snapshot':return snap();
          case 'ping':return session;
          case 'control-status':return {ok:true,at_ms:Date.now(),systems:{console:{running:true,pid:4242,workspace:session.root},platform:{configured:false,auto_sync:false,last_sync_ms:null,last_error:null,swarm_direct:false},swarm:{running:false,processes:[],state:'stopped'},btfly:{daemon:false,desktop:false,running:false,tasks:{total:0,running:0,paused:0,done:0},state:'idle'}},actions:[],notes:[]};
          case 'usage-summary':return {contest:'C1',budgets:[],breakdown:[],tasks:{},conflicts:[],requests:0,tokens:0,actual_micros:{},estimated_micros:{},unknown_cost:0,unstructured:0,rates:[]};
          case 'collab-pool':return pool();
          case 'collab-sync':entries[3].status='queued';return pool();
          case 'collab-prompt':{
            const tid=args[1];
            const e=entries.find(x=>x.task_id===tid)||{task_id:tid,title:tid};
            return {ok:true,prompt:'# 解题协作提示词\n题目：'+e.title+'\n只使用本题材料与知识参考，禁止读取其他题目/令牌。',prompt_version:1,prompt_sha256:'abc123def4567890abcdef1234567890abcdef1234567890abcdef1234567890',archive_dir:'02-Control\\\\collab\\\\C1\\\\'+tid,package_name:'解题包-'+tid+'.zip',task:{task_id:tid,title:e.title,description:'这是 '+e.title+' 的题面摘要，用于验证只读展示。',category:'Misc',score:e.score,attachments:[{name:'challenge.zip',size:2048}]}};
          }
          case 'collab-package':{
            const tid=args[1];
            return {ok:true,path:'C:\\\\Mock\\\\下载\\\\collab-packages\\\\C1\\\\解题包-'+tid+'.zip',bytes:4096,sha256:'feedface12345678',prompt_version:1,manifest:{schema:'ccb-collab-package/1',files:['提示词.md','题目/题面.md','回传留档/']}};
          }
          case 'collab-human':{
            const tid=args[1],action=args[2];
            if(action==='take'){entries=entries.map(e=>e.task_id===tid?{...e,status:'human_working'}:e);}
            if(action==='release'){entries=entries.map(e=>e.task_id===tid?{...e,status:'queued'}:e);}
            return {ok:true,message:action==='take'?'已接管':'已交回',pool:pool()};
          }
          case 'collab-claim':{
            const tid=args[1],flag=args[2];
            if(flag.includes('correct')){
              const done=entries.find(e=>e.task_id===tid);
              entries=entries.filter(e=>e.task_id!==tid);
              if(done)solved.unshift({...done,status:'solved',last_flag_result:'correct',finished_ms:Date.now()});
              return {ok:true,result:'correct',message:'通过，已移出候选池',pool:pool()};
            }
            if(flag==='flag{duplicate_test}')return {ok:true,result:'duplicate',message:'该 flag 已提交过',pool:pool()};
            entries=entries.map(e=>e.task_id===tid?{...e,attempts:(e.attempts||0)+1,last_flag_result:'incorrect'}:e);
            return {ok:true,result:'incorrect',message:'flag 不通过',flag_result:{status:'incorrect',message:'flag 不通过'},pool:pool()};
          }
          case 'platform-status':mock.probePlatform++;return {ok:true,contest:'C1',configured:false,auto_sync:false,gate:{status:'unchecked'}};
          default:return {ok:true};
        }
      }
      if(cmd==='recording_panel')return {state:'idle'};
      return null;
    },
    transformCallback:(cb,once)=>{const id=nextCb++;callbacks['cb_'+id]=cb;return id},
    unregisterCallback:()=>{},
    metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}},
  };
  window.isTauri=true;
  try{Object.defineProperty(navigator,'clipboard',{configurable:true,value:{writeText:async t=>{mock.clipboard.push(String(t))}}})}catch{}
}
(async()=>{
  assert.ok(fs.existsSync(path.join(dist,'index.html')),'缺少 ui/dist/index.html');
  const {chromium}=loadPlaywright();
  const {server,url}=await startServer();
  const browser=await chromium.launch({headless:true,executablePath:chromePath(),args:['--force-device-scale-factor=1']});
  try{
    const context=await browser.newContext({viewport:{width:1440,height:950}});
    await context.addInitScript(mockTauri);
    const page=await context.newPage();
    const errors=[];
    page.on('pageerror',e=>errors.push(String(e)));
    await page.goto(url,{waitUntil:'domcontentloaded'});
    await page.locator('main h1',{hasText:'总览'}).waitFor({timeout:15000});
    await page.locator('aside nav button',{hasText:'解题协作'}).click();
    await page.locator('section.collab-panel h2',{hasText:'解题协作'}).waitFor();
    await page.locator('.collab-item').first().waitFor();
    assert.equal(await page.locator('.collab-item').count(),4,'候选池 4 个条目');
    // C23 本机负责人 / 协作备注：仅本机 localStorage（工作区+赛事维度）
    await page.locator('[data-testid=collab-owner]').waitFor();
    assert.ok((await page.locator('.collab-owner-line').innerText()).includes('尚未设置本机负责人'),'初始未设置本机负责人');
    assert.ok((await page.locator('.collab-owner').innerText()).includes('草稿保护'),'显示草稿保护提示');
    await page.locator('#collab-owner-input').fill('张工');
    await page.locator('#collab-owner-note').fill('我在处理 hard-1');
    await page.locator('button',{hasText:'保存负责人'}).click();
    await page.locator('.collab-owner-line',{hasText:'本机负责人：张工'}).waitFor();
    const ownerStore=await page.evaluate(()=>{try{return JSON.parse(localStorage.getItem('ccb.collab.owner.v1')||'null')}catch{return null}});
    assert.ok(ownerStore&&ownerStore.workspaces&&ownerStore.workspaces['W-C']&&ownerStore.workspaces['W-C'].C1,'本机负责人按 工作区(W-C)+赛事(C1) 维度写入 localStorage：'+JSON.stringify(ownerStore));
    assert.equal(ownerStore.workspaces['W-C'].C1.name,'张工');
    assert.equal(ownerStore.workspaces['W-C'].C1.note,'我在处理 hard-1');
    assert.ok((await page.locator('.collab-owner-line').innerText()).includes('协作备注：我在处理 hard-1'),'显示已保存的协作备注');
    // 未保存草稿：标记 dirty，后续候选池同步不得清空
    await page.locator('#collab-owner-input').fill('张工-草稿');
    await page.locator('.collab-owner-dirty').waitFor();
    const poolText=await page.locator('.collab-pool').innerText();
    for(const s of ['进行中','排队中','人工处理中','已返回']) assert.ok(poolText.includes(s),'候选池含状态 '+s);
    assert.ok(poolText.includes('hard-1')&&poolText.includes('困难隐写'),'候选池显示题目编号与标题');
    assert.ok(poolText.includes('BTFLy 正在进行')&&poolText.includes('hard-1'),'显示 BTFLy 当前 active 题');

    // 选中 active 题 → 详情/提示词
    await page.locator('.collab-item',{hasText:'hard-1'}).click();
    await page.locator('.collab-claim').waitFor();
    await page.waitForFunction(()=>window.__mock.calls.some(c=>c.op==='collab-prompt'));
    const promptCall=await page.evaluate(()=>window.__mock.calls.filter(c=>c.op==='collab-prompt').pop());
    assert.deepEqual(promptCall.args,['C1','hard-1'],'collab-prompt 只传赛事与题目编号');
    await page.locator('h4',{hasText:'中枢 AI 提示词'}).waitFor();
    assert.ok((await page.locator('.collab-panel').innerText()).includes('挑战摘要')===false);
    assert.ok((await page.locator('.collab-statement').innerText()).includes('这是 困难隐写 的题面摘要'),'题面摘要只读显示');
    assert.ok((await page.locator('.collab-attach').innerText()).includes('challenge.zip'),'附件列表显示');
    await page.locator('button',{hasText:'展开预览'}).click();
    const preview=await page.locator('pre.collab-prompt').innerText();
    assert.ok(preview.includes('# 解题协作提示词')&&preview.includes('困难隐写'),'提示词预览正确');
    assert.ok(!/token|api[_-]?key|sk-[a-z0-9]/i.test(preview),'提示词预览不含 token/API Key');

    // 复制提示词
    await page.locator('button',{hasText:'一键复制提示词'}).click();
    await page.waitForFunction(()=>window.__mock.clipboard.length>0);
    const clip=await page.evaluate(()=>window.__mock.clipboard[0]);
    assert.ok(clip.includes('# 解题协作提示词')&&clip.includes('困难隐写'),'复制到剪贴板的是提示词全文');
    assert.ok((await page.locator('.collab-copy-msg').innerText()).includes('已复制'),'显示已复制状态');

    // 下载解题包
    await page.locator('button',{hasText:'一键下载解题包'}).click();
    await page.locator('.collab-pkg').waitFor();
    const pkgText=await page.locator('.collab-pkg').innerText();
    assert.ok(pkgText.includes('解题包已保存')&&pkgText.includes('解题包-hard-1.zip'),'显示解题包保存路径');
    const pkgCall=await page.evaluate(()=>window.__mock.calls.filter(c=>c.op==='collab-package').pop());
    assert.deepEqual(pkgCall.args,['C1','hard-1',''],'collab-package 传空 dest 由后端选默认下载目录');

    // 接管/交回
    await page.locator('button',{hasText:'我来解这道题'}).click();
    await page.locator('.collab-note',{hasText:'本题已由你接管'}).waitFor();
    assert.ok((await page.locator('button',{hasText:'交回自动队列'}).count())===1,'接管后显示交回按钮');
    let humanCall=await page.evaluate(()=>window.__mock.calls.filter(c=>c.op==='collab-human').pop());
    assert.deepEqual(humanCall.args,['C1','hard-1','take'],'collab-human take 参数正确');
    await page.locator('button',{hasText:'交回自动队列'}).click();
    await page.waitForFunction(()=>window.__mock.calls.filter(c=>c.op==='collab-human').length>=2);
    humanCall=await page.evaluate(()=>window.__mock.calls.filter(c=>c.op==='collab-human').pop());
    assert.deepEqual(humanCall.args,['C1','hard-1','release'],'collab-human release 参数正确');

    // 错误 flag 保留输入、不落存储
    const wrongFlag='flag{local_test_wrong}';
    await page.locator('#collab-flag-input').fill(wrongFlag);
    await page.locator('button',{hasText:'提交 flag'}).click();
    await page.locator('.collab-banner.bad',{hasText:'flag 不通过'}).waitFor();
    assert.equal(await page.locator('#collab-flag-input').inputValue(),wrongFlag,'错误 flag 保留输入便于修改');
    let claimCall=await page.evaluate(()=>window.__mock.calls.filter(c=>c.op==='collab-claim').pop());
    assert.deepEqual(claimCall.args,['C1','hard-1',wrongFlag,'manual'],'collab-claim 参数为 赛事/题号/flag/manual');
    const storedWrong=await page.evaluate(()=>JSON.stringify({l:{...localStorage},s:{...sessionStorage}}));
    assert.ok(!storedWrong.includes(wrongFlag),'错误 flag 不写入 localStorage/sessionStorage');

    // 正确 flag → 通过移出
    const rightFlag='flag{local_test_correct}';
    await page.locator('#collab-flag-input').fill(rightFlag);
    await page.locator('button',{hasText:'提交 flag'}).click();
    await page.locator('.collab-banner.ok, .collab-notice, [role=status]').filter({hasText:'通过，已移出候选池'}).first().waitFor({timeout:5000});
    await page.waitForFunction(()=>document.querySelectorAll('.collab-item:not(.is-solved)').length===3);
    assert.equal(await page.locator('#collab-flag-input').inputValue(),'','通过后清空 flag 输入');
    const headerText=await page.locator('.collab-pool').innerText();
    assert.ok(headerText.includes('3 活跃')&&headerText.includes('1 已解决'),'通过后候选池计数 3 活跃/1 已解决');
    const activeText=(await page.locator('.collab-item:not(.is-solved)').allInnerTexts()).join(' ');
    assert.ok(activeText.includes('困难隐写')===false,'通过题移出活跃候选列表');
    const solvedText=await page.locator('details.collab-solved').evaluate(el=>el.textContent||'');
    assert.ok(solvedText.includes('最近已解决（1）')&&solvedText.includes('困难隐写'),'通过题进入已解决区');
    const storedAfter=await page.evaluate(()=>JSON.stringify({l:{...localStorage},s:{...sessionStorage}}));
    assert.ok(!storedAfter.includes(rightFlag),'正确 flag 不写入 localStorage/sessionStorage');

    // 同步候选池
    const before=await page.evaluate(()=>window.__mock.calls.filter(c=>c.op==='collab-sync').length);
    await page.locator('button',{hasText:'同步候选池'}).click();
    await page.waitForFunction(n=>window.__mock.calls.filter(c=>c.op==='collab-sync').length>n,before);
    const syncCall=await page.evaluate(()=>window.__mock.calls.filter(c=>c.op==='collab-sync').pop());
    assert.deepEqual(syncCall.args,['C1'],'collab-sync 只传赛事编号');
    await page.waitForFunction(()=>!/排队中/.test('')&&document.querySelectorAll('.collab-item:not(.is-solved)').length===3);
    assert.ok((await page.locator('.collab-updated').innerText()).includes('候选池更新'),'同步后刷新候选池更新时间');
    // C23 草稿保护：候选池同步/他人变更不覆盖未保存草稿与已保存负责人，只给变更提示
    assert.equal(await page.locator('#collab-owner-input').inputValue(),'张工-草稿','候选池同步后未保存的负责人草稿保留');
    assert.ok((await page.locator('.collab-owner-line').innerText()).includes('本机负责人：张工'),'已保存的本机负责人不被候选池刷新覆盖');
    await page.locator('.collab-change-note').waitFor();
    const changeText=await page.locator('.collab-change-note').innerText();
    assert.ok(changeText.includes('候选池已变化')&&changeText.includes('仅提示')&&changeText.includes('不覆盖'),'候选池变化只提示不覆盖本机输入：'+changeText);

    assert.equal(errors.length,0,'页面无 pageerror：'+errors.join('|'));
    const summary=await page.evaluate(()=>({ops:window.__mock.ops.filter(o=>o.startsWith('collab-')),clicks:window.__mock.clipboard.length}));
    console.log('PASS 解题协作页 E2E：4 条候选池/提示词复制/解题包/接管交回/错误 flag 保留/正确 flag 移出/同步；collab ops='+summary.ops.join(',')+'；无 pageerror，flag 未落存储');
    // C23：刷新页面后本机负责人从 localStorage 恢复（工作区/赛事维度），且存储中仍不含任何 flag
    errors.length=0;
    await page.reload({waitUntil:'domcontentloaded'});
    await page.locator('main h1',{hasText:'总览'}).waitFor({timeout:15000});
    await page.locator('aside nav button',{hasText:'解题协作'}).click();
    await page.locator('section.collab-panel h2',{hasText:'解题协作'}).waitFor();
    await page.locator('.collab-owner-line',{hasText:'本机负责人：张工'}).waitFor();
    assert.equal(await page.locator('#collab-owner-input').inputValue(),'张工','刷新后从 localStorage 恢复本机负责人');
    assert.ok((await page.locator('.collab-owner-line').innerText()).includes('协作备注：我在处理 hard-1'),'刷新后恢复协作备注');
    const storedAfterReload=await page.evaluate(()=>JSON.stringify({l:{...localStorage},s:{...sessionStorage}}));
    assert.ok(!storedAfterReload.includes('flag{'),'localStorage/sessionStorage 仍不含任何 flag');
    assert.equal(errors.length,0,'刷新后页面无 pageerror：'+errors.join('|'));
    console.log('PASS C23 本机负责人：保存→localStorage（工作区+赛事维度）→刷新恢复→草稿保护与变更只提示不覆盖');
  }finally{
    await browser.close();
    server.close();
  }
})().catch(e=>{console.error('FAILED:',e&&e.stack||e);process.exit(1)});
