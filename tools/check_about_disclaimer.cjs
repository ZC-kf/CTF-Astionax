// 开源合规页、启动免责声明与更新接口验收：真实构建产物 ui/dist，mock Tauri，不依赖网络与归档后台。
// 用法：PW_CORE=<playwright-core 目录> node tools/check_about_disclaimer.cjs
const fs=require('node:fs'),path=require('node:path'),http=require('node:http'),assert=require('node:assert/strict')
const root=path.resolve(__dirname,'..'),dist=path.join(root,'ui','dist'),out=path.join(root,'target','ui-qa')
fs.mkdirSync(out,{recursive:true})
function loadPlaywright(){for(const m of ['playwright-core','playwright']){try{return require(m)}catch{}}if(process.env.PW_CORE)return require(process.env.PW_CORE);throw new Error('playwright-core not found')}
function chromePath(){if(process.env.CHROME_PATH&&fs.existsSync(process.env.CHROME_PATH))return process.env.CHROME_PATH;const base=path.join(process.env.LOCALAPPDATA||'','ms-playwright');if(fs.existsSync(base)){for(const d of fs.readdirSync(base).filter(x=>/^chromium-\d+$/.test(x)).sort().reverse()){const exe=path.join(base,d,'chrome-win64','chrome.exe');if(fs.existsSync(exe))return exe}}return undefined}
const MIME={'.html':'text/html; charset=utf-8','.js':'text/javascript; charset=utf-8','.css':'text/css; charset=utf-8','.png':'image/png'}
function startServer(){return new Promise(resolve=>{const server=http.createServer((req,res)=>{const u=new URL(req.url,'http://127.0.0.1');if(u.pathname==='/favicon.ico'){res.writeHead(204);return res.end()}const rel=u.pathname==='/'?'index.html':u.pathname.slice(1);const file=path.join(dist,rel);if(!file.startsWith(dist)||!fs.existsSync(file)){res.writeHead(404);return res.end('not found')}res.writeHead(200,{'content-type':MIME[path.extname(file)]||'application/octet-stream'});fs.createReadStream(file).pipe(res)});server.listen(0,'127.0.0.1',()=>resolve({server,url:`http://127.0.0.1:${server.address().port}/`}))})}
function mockTauri(){
  const now=Date.now(),session={instance:'inst-mock',root:'C:\\\\Mock',workspace_id:'W-MOCK',pid:4242}
  const release={
    ok:true,state:'update_available',current:'2026.12.28.2',latest:'2026.12.28.99',tag:'v2026.12.28.99',
    name:'CTF-Astionax中枢 v2026.12.28.99',notes:'- 测试更新说明：优化关于页与免责声明',
    html_url:'https://github.com/ZC-kf/CTF-Astionax/releases/tag/v2026.12.28.99',
    published_at:'2026-12-28T00:00:00Z',checked_ms:now,
    assets:[{name:'CTF-Astionax中枢-Setup-2026.12.28.99.exe',size:12345678,download_url:'https://github.com/ZC-kf/CTF-Astionax/releases/download/v2026.12.28.99/CTF-Astionax中枢-Setup-2026.12.28.99.exe',checksum_url:'https://github.com/ZC-kf/CTF-Astionax/releases/download/v2026.12.28.99/CTF-Astionax中枢-Setup-2026.12.28.99.exe.sha256'}],
    recommended:{name:'CTF-Astionax中枢-Setup-2026.12.28.99.exe',size:12345678,download_url:'https://github.com/ZC-kf/CTF-Astionax/releases/download/v2026.12.28.99/CTF-Astionax中枢-Setup-2026.12.28.99.exe',checksum_url:'https://github.com/ZC-kf/CTF-Astionax/releases/download/v2026.12.28.99/CTF-Astionax中枢-Setup-2026.12.28.99.exe.sha256'}
  }
  window.isTauri=true
  window.__TAURI_INTERNALS__={metadata:{currentWindow:{label:'main'}},transformCallback:()=>1,invoke:async(cmd,payload)=>{
    if(cmd==='plugin:event|listen')return 1
    if(cmd==='recording_panel')return {state:'idle'}
    if(cmd==='archive'&&payload&&payload.op==='boot')return {state:'opened',session,workspace:session.root,created:false,external:false,last_contest:'',notices:[]}
    if(cmd==='archive'&&payload&&payload.op==='snapshot')return {timeline:{first_hash:null,items:[],revision:0,head:'h'},watchers:[],contests:[],tasks:[],workspace_id:'W-MOCK',as_of_ms:now}
    if(cmd==='archive'&&payload&&payload.op==='usage-summary')return {contest:'',budgets:[],breakdown:[],tasks:{},conflicts:[],requests:0,tokens:0,actual_micros:{},estimated_micros:{},unknown_cost:0,unstructured:0,rates:[]}
    if(cmd==='archive')return null
    if(cmd==='update_check'){
      const mode=window.__MOCK_UPDATE_MODE__||'available'
      await new Promise(r=>setTimeout(r,40))
      if(mode==='error')throw new Error('模拟网络不可用')
      if(mode==='no_release')return {ok:true,state:'no_release',current:payload.current,latest:null,checked_ms:now,message:'仓库暂未发布 Release'}
      if(mode==='latest')return {...release,state:'latest',latest:payload.current,tag:'v'+payload.current,current:payload.current}
      return {...release,current:payload.current}
    }
    if(cmd==='update_download')return {ok:true,path:'X:\\\\Mock\\\\CCB-ZC\\\\updates\\\\2026.12.28.99\\\\'+payload.name,name:payload.name,version:payload.version,bytes:12345678,sha256:'a'.repeat(64),verified:true}
    if(cmd==='update_install')return {ok:true,kind:String(payload.path).toLowerCase().endsWith('.zip')?'archive':'installer',launched:true,path:payload.path}
    if(cmd==='update_open_release')return {ok:true,opened:payload.url}
    return null
  }}
}
async function pageWith(){
  const {chromium}=loadPlaywright();const browser=await chromium.launch({headless:true,executablePath:chromePath()})
  const ctx=await browser.newContext({viewport:{width:1440,height:960}});const page=await ctx.newPage()
  await page.addInitScript(mockTauri)
  const srv=await startServer();await page.goto(srv.url);await page.waitForTimeout(600)
  return {browser,page,srv}
}
async function enterApp(page){
  await page.locator('.disclaimer-screen').waitFor({timeout:5000})
  await page.locator('.disclaimer-check input').check()
  await page.getByRole('button',{name:'确认并进入'}).click()
  await page.locator('.disclaimer-screen').waitFor({state:'detached'})
  await page.locator('.shell aside nav button').first().waitFor({timeout:5000})
}
async function openAbout(page){
  await page.locator('aside button[title="关于 CTF-Astionax中枢"]').click()
  await page.locator('.about-screen').waitFor()
}
async function closeAbout(page){
  await page.locator('.about-top button').click()
  await page.locator('.about-screen').waitFor({state:'detached'})
}
;(async()=>{
  // 启动免责声明：无头自动化(webdriver=true)同样必须确认，不存在跳过入口。
  {
    const {browser,page,srv}=await pageWith()
    await page.locator('.disclaimer-screen').waitFor({timeout:5000})
    assert.equal(await page.evaluate(()=>navigator.webdriver),true,'无头环境也应触发启动确认')
    const txt=await page.locator('.disclaimer-screen').innerText()
    assert(txt.includes('免责声明与使用须知')&&txt.includes('CTF 竞赛解题学习')&&txt.includes('当地法律法规'),'免责声明文案完整')
    assert(txt.includes('注意')&&txt.includes('不可跳过'),'包含注意标识与不可跳过提示')
    assert(txt.includes('凛枫 (Linfeng)')&&txt.includes('GPL-3.0-or-later'),'免责声明含作者与许可')
    assert.equal(await page.locator('.disclaimer-alert').count(),1,'注意标识横幅存在')
    assert.equal(await page.locator('.disclaimer-lock').count(),1,'不可跳过标签存在')
    assert.equal(await page.getByRole('button',{name:/跳过|稍后|以后再说/}).count(),0,'不存在跳过按钮')
    const btn=page.getByRole('button',{name:'确认并进入'})
    assert(await btn.isDisabled(),'未勾选时确认按钮禁用')
    assert.equal(await page.locator('.shell').count(),0,'未确认前主界面不可见')
    await page.keyboard.press('Escape');await page.waitForTimeout(120)
    assert(await page.locator('.disclaimer-screen').isVisible(),'Escape 不能关闭免责声明')
    await page.mouse.click(20,20);await page.waitForTimeout(120)
    assert(await page.locator('.disclaimer-screen').isVisible(),'点击遮罩不能关闭免责声明')
    await page.screenshot({path:path.join(out,'disclaimer-page.png')})
    await page.locator('.disclaimer-check input').check()
    assert(await btn.isEnabled(),'勾选后可进入')
    assert((await btn.getAttribute('class')||'').includes('ready'),'勾选后确认按钮进入 ready 状态')
    assert((await page.locator('.disclaimer-check-state').innerText()).includes('已同意'),'勾选后显示已同意状态')
    await page.screenshot({path:path.join(out,'disclaimer-page-checked.png')})
    await btn.click()
    await page.locator('.disclaimer-screen').waitFor({state:'detached'})
    await page.locator('.shell aside nav button').first().waitFor({timeout:5000})
    assert.equal(await page.locator('aside nav button').count(),9,'主导航仍为 9 项')
    assert((await page.locator('.bottom small').innerText()).includes('© 凛枫'),'侧栏底部显示作者版权')
    await page.reload();await page.locator('.disclaimer-screen').waitFor({timeout:5000})
    assert.equal(await page.locator('.shell').count(),0,'每次启动/刷新都重新要求确认')
    await browser.close();srv.server.close()
    console.log('PASS 启动免责声明：webdriver=true 必显、注意标识/不可跳过、无跳过按钮、未勾选禁用、Escape/遮罩无效、刷新重新确认')
  }
  // 关于页：核心组件致谢、项目名称/仓库、369 项清单与更新接口完整流程。
  {
    const {browser,page,srv}=await pageWith()
    await enterApp(page)
    await openAbout(page)
    await page.locator('.about-update-available').waitFor({timeout:5000})
    await page.screenshot({path:path.join(out,'about-page-top.png')})
    const txt=await page.locator('.about-screen').innerText()
    assert(txt.includes('CTF-Astionax中枢'),'项目名称为 CTF-Astionax中枢')
    assert(txt.includes('凛枫 (Linfeng)')&&txt.includes('Astrionax 星冽（AX）'),'关于页包含作者信息')
    assert(txt.includes('GPL-3.0-or-later'),'关于页显示 GPL-3.0-or-later')
    assert(txt.includes('署名要求')&&txt.includes('显眼位置'),'关于页显示署名要求')
    assert(txt.includes('CTF')&&txt.includes('当地法律法规'),'关于页显示使用范围与法律提示')
    assert(txt.includes('ZC-kf/CTF-Astionax'),'关于页显示仓库地址')
    assert(txt.includes('蜂群（ctf-agent）')&&txt.includes('Veria Labs, Inc.')&&txt.includes('https://github.com/VeriaLabs/ctf-agent'),'关于页突出致谢蜂群并引用来源')
    assert(txt.includes('CTF-BTFly 1.3.1')&&txt.includes('drulong')&&txt.includes('AGPL-3.0')&&txt.includes('https://github.com/drulong/CTF-BTFly'),'关于页突出致谢 BTFLy 并引用来源')
    assert(txt.includes('引用格式'),'包含正式引用格式')
    assert.equal(await page.locator('.about-credit').count(),2,'核心协作组件引用卡片 2 张')
    await page.locator('.about-citations').scrollIntoViewIfNeeded()
    await page.screenshot({path:path.join(out,'about-credits.png')})
    assert(txt.includes('React')&&txt.includes('Tauri')&&txt.includes('rusqlite'),'关于页致谢主要开源项目')
    assert(txt.includes('369 项'),'关于页含完整第三方清单条目数')
    await page.locator('.about-deps summary').click()
    assert((await page.locator('.about-deps tbody tr').count())===369,'完整清单表格 369 行')
    await page.locator('.about-deps').scrollIntoViewIfNeeded()
    await page.screenshot({path:path.join(out,'about-page-deps.png')})
    // 更新界面：自动检查 → 发现新版本 → 下载 → 校验 → 启动安装
    const up=page.locator('.about-updater')
    assert((await up.innerText()).includes('v2026.12.28.2'),'显示当前版本')
    assert((await up.innerText()).includes('v2026.12.28.99'),'自动检查显示最新版本')
    await up.scrollIntoViewIfNeeded()
    await page.screenshot({path:path.join(out,'about-updater-available.png')})
    await page.getByRole('button',{name:'下载并安装更新'}).click()
    await page.getByRole('button',{name:'运行安装包并退出'}).waitFor({timeout:5000})
    const done=await up.innerText()
    assert(done.includes('SHA-256 校验通过')&&done.includes('a'.repeat(64)),'下载后显示 SHA-256 校验')
    await page.screenshot({path:path.join(out,'about-updater-downloaded.png')})
    await page.getByRole('button',{name:'运行安装包并退出'}).click()
    await page.waitForTimeout(150)
    assert((await up.innerText()).includes('安装程序已启动'),'启动安装后给出提示')
    // 其他更新状态
    await closeAbout(page)
    await page.evaluate(()=>{window.__MOCK_UPDATE_MODE__='latest'})
    await openAbout(page)
    await page.locator('.about-update-status').getByText('当前已是最新版本').waitFor({timeout:5000})
    await closeAbout(page)
    await page.evaluate(()=>{window.__MOCK_UPDATE_MODE__='no_release'})
    await openAbout(page)
    await page.locator('.about-update-status').getByText('暂未发布 Release').waitFor({timeout:5000})
    await closeAbout(page)
    await page.evaluate(()=>{window.__MOCK_UPDATE_MODE__='error'})
    await openAbout(page)
    await page.locator('.about-update-error').getByText('检查更新失败').waitFor({timeout:5000})
    await closeAbout(page)
    assert(await page.locator('.shell').count()===1,'返回主界面')
    await browser.close();srv.server.close()
    console.log('PASS 关于页：项目名/仓库/核心组件致谢引用/369 项；更新接口自动检查、下载校验安装与 latest/no_release/error 状态')
  }
})().catch(e=>{console.error('FAIL',e.stack||e);process.exit(1)})
