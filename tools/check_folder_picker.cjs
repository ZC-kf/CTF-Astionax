// 目录选择器 UI 验收：真实 archive-host fs-browse/fs-mkdir + 构建后的 ui/dist。
const {chromium}=require(process.env.PW_CORE||'playwright'),fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),cp=require('node:child_process'),os=require('node:os')
const dist=path.resolve('ui/dist'),out=path.resolve('target/ui-qa/folder-picker')
fs.mkdirSync(out,{recursive:true})
const bin=path.resolve(process.env.CCB_QA_BIN||'target/release')
const hostExe=path.join(bin,'ccb-archive-host.exe')
assert.ok(fs.existsSync(hostExe),'缺少 archive-host：'+hostExe)
const local=(op,...args)=>JSON.parse(cp.execFileSync(hostExe,['local-request',op],{input:JSON.stringify(args.map(String)),encoding:'utf8',windowsHide:true,stdio:['pipe','pipe','pipe']}))
async function test(){
 const browser=await chromium.launch({channel:'chrome',headless:true})
 const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'ccb-folder-picker-'))
 const base=path.join(tmp,'本机资料')
 const docs=path.join(base,'资料')
 fs.mkdirSync(path.join(docs,'子目录'),{recursive:true})
 fs.mkdirSync(path.join(base,'空文件夹'),{recursive:true})
 fs.mkdirSync(path.join(tmp,'导出目录'),{recursive:true})
 fs.writeFileSync(path.join(base,'题面.txt'),'hello')
 const info={
  data_root:base,install_root:tmp,base_root:base,redirected:false,default_workspace:path.join(tmp,'workspace','default'),
  workspace:null,workspace_id:null,free_bytes:123456789000,
  recordings_dir:path.join(tmp,'导出目录'),exports_dir:path.join(tmp,'导出目录'),backups_dir:path.join(tmp,'导出目录'),
  custom:{recordings:false,exports:false,backups:false},backups:[],cache_bytes:0,cache_files:0,migration:null
 }
 const calls=[]
 try{
  const page=await browser.newPage({viewport:{width:1586,height:992}})
  page.setDefaultTimeout(15000)
  const errors=[];page.on('pageerror',e=>errors.push(e.message))
  await page.route('**/*',route=>{
   const u=new URL(route.request().url())
   if(u.hostname!=='ccb.local')return route.abort()
   if(u.pathname==='/favicon.ico')return route.fulfill({status:204})
   return route.fulfill({path:path.join(dist,u.pathname==='/'?'index.html':u.pathname)})
  })
  await page.exposeFunction('archiveBridge',async(cmd,payload)=>{
   try{
    if(cmd==='recording_panel')return {state:'idle'}
    if(cmd!=='archive')return {state:'idle'}
    const {op,args=[]}=payload||{}
    calls.push([op,...args])
    if(op==='boot')return {state:'error',reason:'test',message:'测试环境未启用自动打开'}
    if(op==='fs-browse'||op==='fs-mkdir')return local(op,...args)
    if(op==='storage-info')return info
    if(op==='storage-set-dir'){
      if(args[0]==='exports'){info.exports_dir=args[1];info.custom={...info.custom,exports:true}}
      return {ok:true}
    }
    if(op==='migrate-preview')return {ok:true,problems:[],target:args[0],items:[{name:'工作区',files:2,bytes:2048}],total_files:2,total_bytes:2048,free_bytes:90000000000,required_bytes:2048+64*1024*1024}
    if(op==='prefs-last-contest')return {ok:true}
    return {}
   }catch(e){console.error('BRIDGE-ERR',payload&&payload.op,e);throw e}
  })
  await page.addInitScript(()=>{window.isTauri=true;window.__pickerCalls=[];window.__TAURI_INTERNALS__={invoke:(cmd,args)=>window.archiveBridge(cmd,args)}})
  // 记录 storage-set-dir 调用便于断言
  const orig=await page.evaluateHandle(()=>window.archiveBridge)
  const click=name=>page.getByRole('button',{name,exact:true}).click()
  const tab=label=>page.locator('[data-testid=page-tabs] [role=tab]',{hasText:label}).first().click()
  await page.goto('https://ccb.local/')
  await page.getByText('打开比赛档案').waitFor()
  await click('设置')
  await page.getByRole('heading',{name:'设置',exact:true}).waitFor()
  await tab('本机工作区与存储')
  await page.getByRole('heading',{name:'数据与存储'}).waitFor()

  // 1) 修改数据位置：直接打开目录树选择器
  await click('修改数据位置')
  const dlg=page.locator('dialog.folder-picker-dialog')
  await dlg.waitFor()
  await dlg.getByRole('heading',{name:'选择新的数据位置'}).waitFor()
  await dlg.locator('.fp-entry.dir',{hasText:'空文件夹'}).waitFor()
  await dlg.getByRole('treeitem',{name:/本地磁盘 \(C:\)/}).first().waitFor()
  assert.ok(await dlg.locator('.fp-entry.file',{hasText:'题面.txt'}).count()>0,'应显示当前文件夹中的文件')
  const before=await dlg.locator('.fp-target .path').innerText()
  await dlg.locator('.fp-entry.file',{hasText:'题面.txt'}).click()
  assert.equal(await dlg.locator('.fp-target .path').innerText(),before,'点击文件不应改变目标文件夹')
  const box=await dlg.boundingBox()
  assert.ok(box&&box.x>=0&&box.y>=0&&box.x+box.width<=1586&&box.y+box.height<=992,'选择器应完全位于视口内')
  await page.screenshot({path:path.join(out,'01-picker-initial.png')})

  // 2) 新建文件夹并验证真实落盘
  await dlg.getByRole('button',{name:'新建文件夹',exact:true}).click()
  await dlg.getByLabel('新文件夹名称').fill('导航测试目录')
  await dlg.getByRole('button',{name:'创建',exact:true}).click()
  await page.waitForFunction(()=>document.querySelector('.fp-target .path')?.textContent?.includes('导航测试目录'))
  assert.ok(fs.existsSync(path.join(base,'导航测试目录')),'新建文件夹应真实创建')
  assert.equal(local('fs-browse',path.join(base,'导航测试目录')).files,0)

  // 3) 路径栏跳转 + 目录树懒加载 + 选择子目录
  await dlg.getByLabel('当前文件夹路径').fill(base)
  await dlg.getByRole('button',{name:'前往',exact:true}).click()
  await dlg.locator('.fp-entry.dir',{hasText:'资料'}).waitFor()
  await dlg.getByRole('button',{name:'展开 资料'}).click()
  await dlg.getByRole('treeitem',{name:'子目录'}).waitFor()
  await dlg.locator('.fp-tree-label',{hasText:'子目录'}).first().click()
  await page.waitForFunction(()=>document.querySelector('.fp-pathform input')?.value?.endsWith('资料\\子目录'))
  assert.ok((await dlg.locator('.fp-target .path').innerText()).endsWith('资料\\子目录'))
  await page.screenshot({path:path.join(out,'02-picker-selected.png')})
  await dlg.getByRole('button',{name:'使用此文件夹',exact:true}).click()
  await dlg.waitFor({state:'hidden'})
  await page.getByRole('heading',{name:'修改数据位置'}).waitFor()
  await page.getByText('目标检查通过，可以确认迁移').waitFor()
  assert.ok((await page.locator('.storage-target .path').innerText()).endsWith('资料\\子目录'))
  assert.ok(calls.some(c=>c[0]==='migrate-preview'&&c[1].endsWith('资料\\子目录')),'应自动检查所选目标')
  await page.screenshot({path:path.join(out,'03-migrate-confirm.png')})
  await page.locator('dialog').filter({hasText:'迁移会复制'}).getByRole('button',{name:'取消',exact:true}).click()

  // 4) 高级目录（导出目录）复用同一选择器并保存
  await page.locator('details.storage-adv summary').click()
  await page.getByRole('button',{name:'修改导出目录',exact:true}).click()
  const dlg2=page.locator('dialog.folder-picker-dialog')
  await dlg2.waitFor()
  await dlg2.getByRole('heading',{name:'选择导出目录'}).waitFor()
  await dlg2.getByLabel('当前文件夹路径').fill(docs)
  await dlg2.getByRole('button',{name:'前往',exact:true}).click()
  await dlg2.locator('.fp-entry.dir',{hasText:'子目录'}).waitFor()
  await dlg2.locator('.fp-entry.dir',{hasText:'子目录'}).click()
  await dlg2.getByRole('button',{name:'使用此文件夹',exact:true}).click()
  await dlg2.waitFor({state:'hidden'})
  await page.waitForFunction(()=>document.querySelector('.notice')?.textContent?.includes('已更新导出目录'))
  assert.ok(calls.some(c=>c[0]==='storage-set-dir'&&c[1]==='exports'&&c[2].endsWith('资料\\子目录')),'应调用 storage-set-dir(exports, 所选目录)')

  // 5) 1280x800 视口下再次打开检查布局与溢出
  await page.setViewportSize({width:1280,height:800})
  await page.getByRole('button',{name:'修改导出目录',exact:true}).click()
  const dlg3=page.locator('dialog.folder-picker-dialog')
  await dlg3.waitFor()
  await dlg3.locator('.fp-main-head').waitFor()
  assert.ok((await dlg3.getByLabel('当前文件夹路径').inputValue()).endsWith('资料\\子目录'),'应定位到当前导出目录')
  const box3=await dlg3.boundingBox()
  assert.ok(box3&&box3.x>=0&&box3.y>=0&&box3.x+box3.width<=1280&&box3.y+box3.height<=800,'1280x800 下应完全位于视口内：'+JSON.stringify(box3))
  const overflow=await page.evaluate(()=>{const d=document.querySelector('dialog.folder-picker-dialog');return d?d.scrollWidth>d.clientWidth+1:false})
  assert.equal(overflow,false,'选择器内部不应横向溢出')
  await page.screenshot({path:path.join(out,'04-picker-1280x800.png')})
  await dlg3.getByRole('button',{name:'取消',exact:true}).click()
  await dlg3.waitFor({state:'hidden'})

  // 6) 非法路径错误分支
  await page.getByRole('button',{name:'修改导出目录',exact:true}).click()
  const dlg4=page.locator('dialog.folder-picker-dialog');await dlg4.waitFor()
  await dlg4.getByLabel('当前文件夹路径').fill(path.join(base,'不存在目录'))
  await dlg4.getByRole('button',{name:'前往',exact:true}).click()
  await dlg4.getByRole('alert').filter({hasText:'无法访问目录'}).waitFor()
  await dlg4.getByRole('button',{name:'取消',exact:true}).click()
  await dlg4.waitFor({state:'hidden'})

  assert.deepEqual(errors,[],'不应有页面错误：'+errors.join(' | '))
  console.log('PASS 目录选择器：树/文件/新建/跳转/选择/复用/错误分支/1280x800 全部通过')
  console.log('FOLDER PICKER UI CHECK PASSED')
 }finally{
  await browser.close();try{fs.rmSync(tmp,{recursive:true,force:true})}catch{}
 }
}
test().catch(e=>{console.error('FAILED:',e.stack||e);process.exit(1)})
