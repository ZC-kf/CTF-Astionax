import {useEffect,useState} from 'react'
import {Database,FolderOpen,RefreshCw} from 'lucide-react'
import {api,time,pathName,type CacheClean,type MigratePreview,type MigrateResult,type Session,type StorageInfo} from './archive'
import {Modal} from './forms'
import {FolderPicker} from './folder-picker'
import './delivery.css'

const pretty=(n:number)=>n<1024?n+' B':n<1048576?(n/1024).toFixed(1)+' KiB':n<1073741824?(n/1048576).toFixed(2)+' MiB':(n/1073741824).toFixed(2)+' GiB'
type DirKind='recordings'|'exports'|'backups'
const dirLabels:Record<DirKind,string>={recordings:'录像',exports:'导出',backups:'备份'}
const kinds:DirKind[]=['recordings','exports','backups']
type PickState={title:string;initial:string;confirmLabel?:string;onPick:(path:string)=>void}

export function DataStorage({busy,error,session,offline,run,notify,onClosed,onMigrated}:{
 busy:boolean;error:string;session?:Session;offline:boolean;
 run:(fn:()=>Promise<void>)=>void;
 notify:(text:string)=>void;
 onClosed:()=>void;
 onMigrated:(message:string)=>void;
}){
 const [info,setInfo]=useState<StorageInfo>()
 const [problem,setProblem]=useState('')
 const [migrate,setMigrate]=useState<{mode:'move'|'default';target:string}>()
 const [preview,setPreview]=useState<MigratePreview>()
 const [picker,setPicker]=useState<PickState>()
 async function load(){
   try{setInfo(await api<StorageInfo>('storage-info'));setProblem('')}
   catch(e){setProblem(e instanceof Error?e.message:String(e))}
 }
 useEffect(()=>{void load()},[])
 const dirValue=(kind:DirKind)=>info?(kind==='recordings'?info.recordings_dir:kind==='exports'?info.exports_dir:info.backups_dir):''
 function applyDir(kind:DirKind,value:string){void run(async()=>{
   await api('storage-set-dir',kind,value)
   await load()
   notify(value?'已更新'+dirLabels[kind]+'目录：'+pathName(value):'已恢复默认'+dirLabels[kind]+'目录。')
 })}
 function chooseDir(kind:DirKind,current:string){
   setPicker({title:'选择'+dirLabels[kind]+'目录',initial:current,confirmLabel:'使用此文件夹',onPick:path=>{
     setPicker(undefined)
     applyDir(kind,path)
   }})
 }
 function checkTarget(value:string){void run(async()=>{
   const target=value.trim()
   if(!target)throw new Error('请选择目标文件夹。')
   setPreview(await api<MigratePreview>('migrate-preview',target))
 })}
 function openMigrate(mode:'move'|'default',target=''){
   setPreview(undefined);setMigrate({mode,target})
   if(target.trim())checkTarget(target)
 }
 function chooseMigrateTarget(){
   const initial=migrate?.target||info?.data_root||''
   setPicker({title:'选择新的数据位置',initial,confirmLabel:'使用此文件夹',onPick:path=>{
     setPicker(undefined);openMigrate('move',path)
   }})
 }
 function migrateNow(value:string){void run(async()=>{
   const target=value.trim()
   if(!target)throw new Error('请选择目标文件夹。')
   if(session){await api('shutdown');onClosed()}
   try{
     const v=await api<MigrateResult>('migrate-run',target)
     setMigrate(undefined);setPreview(undefined)
     if(v.state==='deferred'){
       await load()
       notify('当前正在录制，迁移已延后，将在录制结束后的下次启动时自动执行。')
       return
     }
     await load()
     onMigrated('迁移完成：已复制 '+v.files+' 个文件（'+pretty(v.bytes)+'），原数据未删除。已重新打开工作区。')
   }catch(e){await load();throw e}
 })}
 function cleanCache(){void run(async()=>{
   const v=await api<CacheClean>('cache-clean')
   await load()
   notify('已清理 '+v.removed_files+' 个可重建缓存文件，释放 '+pretty(v.freed_bytes)+'。')
 })}
 const mig=info?.migration
 // 备份列表由 storage-info 只读扫描得到（路径/名称/大小/时间；新版提供目录摘要 SHA-256；缺字段不臆造）。
 const backups=info?[...info.backups].sort((a,b)=>b.modified_ms-a.modified_ms):[]
 const latest=backups[0]
 const backupBytes=backups.reduce((n,b)=>n+b.bytes,0)
 const shaOf=(b:StorageInfo['backups'][number])=>{const v=(b as StorageInfo['backups'][number] & {sha256?: string}).sha256;return typeof v==='string'&&v.length===64?v:''}
 return <section className="storage">
  <h2>数据与存储</h2>
  <p>档案、录像、导出、备份与日志保存在数据目录中。首次启动会自动创建这些目录，不会覆盖已有文件。</p>
  {problem&&<p role="alert">读取存储信息失败：{problem}</p>}
  {!info&&!problem&&<p>正在读取存储信息…</p>}
  {info&&<>
    <div className="storagerow"><span>数据根目录</span><div>
      <span className="path">{pathName(info.data_root)}</span>
      <small>{info.redirected?'已重定向 · 默认位置 '+pathName(info.base_root):'默认位置（未重定向）'}</small>
    </div></div>
    <div className="storagerow"><span>当前工作区</span><div>
      {info.workspace?<><span className="path">{pathName(info.workspace)}</span><small>工作区编号 {info.workspace_id??'未知'}</small></>:<small>未选择工作区</small>}
    </div></div>
    <div className="storagerow"><span>磁盘可用空间</span><div>{info.free_bytes!=null?pretty(info.free_bytes):'未知'}</div></div>
    <div className="storagerow"><span>可重建缓存</span><div>{pretty(info.cache_bytes)} · {info.cache_files} 个文件</div></div>
    {mig&&<p className="storage-pending">
      <span>已登记迁移到 {pathName(mig.target)}（{mig.state==='deferred'?'录制结束后执行':'下次启动时执行'}）。</span>
      {!session&&<button disabled={busy} onClick={()=>openMigrate('move',mig.target)}>查看并继续</button>}
    </p>}
    <div className="actions">
      <button disabled={busy} onClick={chooseMigrateTarget}><FolderOpen/>修改数据位置</button>
      <button disabled={busy} onClick={()=>openMigrate('default',info.base_root)}><Database/>恢复默认位置</button>
      <button disabled={busy} onClick={cleanCache}><RefreshCw/>清理可重建缓存</button>
    </div>
    <details className="storage-retention" data-testid="storage-retention">
      <summary>数据分级留存（C44）</summary>
      <p className="hint">分级只说明保存位置与清理方式；除可重建缓存外，本应用不会自动删除档案、录像、导出、备份、日志或凭据。</p>
      <div className="storagerow"><span>凭据（最高敏感）</span><div>接口密钥仅存当前用户 DPAPI 密文或本机 .env；不写入快照/日志/导出，清除需在「模型中心」或对应 .env 手动操作。</div></div>
      <div className="storagerow"><span>临时/可重建</span><div>可重建缓存 {pretty(info.cache_bytes)} · {info.cache_files} 个文件；可用上方「清理可重建缓存」释放，不触碰档案与录像。</div></div>
      <div className="storagerow"><span>导出与诊断</span><div>导出与脱敏诊断包写入 <span className="path">{pathName(info.exports_dir)}</span>；仅本机保留，按需手动清理。</div></div>
      <div className="storagerow"><span>录像、备份、日志</span><div>保留在各自目录（{pathName(info.recordings_dir)}、{pathName(info.backups_dir)}、日志随数据目录）；不会自动清理原片或旧备份。</div></div>
    </details>
    <h3>最近备份</h3>
    {latest?<div className="dlv-backup" data-testid="storage-latest-backup">
      <div className="dlv-card">
        <strong>最近备份：{latest.name}</strong>
        <span>备份时间：{time(latest.modified_ms)}</span>
        <span>大小：{pretty(latest.bytes)}（{latest.bytes.toLocaleString('zh-CN')} 字节）</span>
        <span className="path">{pathName(latest.path)}</span>
        <span>摘要（SHA-256）：{shaOf(latest)?<code className="dlv-sha" data-testid="storage-backup-sha">{shaOf(latest)}</code>:<b className="dlv-muted">未随存储信息提供</b>}——本页只展示存储信息返回的目录摘要，不臆造。</span>
        <span>核验状态：{shaOf(latest)?<b>已提供摘要，可对照核验</b>:<b className="dlv-muted">未提供摘要</b>}（如需确认可恢复性，请用上方「核验整库备份」并输入摘要复核；恢复前请先关闭归档后台并断开）</span>
        <p className="hint">恢复提示：请先关闭归档后台并断开，再到上方「整库备份与迁移 → 恢复到新目录」选择该备份目录并输入单独保存的备份摘要。恢复只写入新目录，不覆盖原备份；本页与备份流程不会自动清理原片、录像或旧备份。</p>
      </div>
      <p className="hint">共 {backups.length} 个备份目录 · 合计 {pretty(backupBytes)}（按时间倒序，最新在前）。</p>
      <div className="storage-backups">{backups.map(b=><div key={b.path}>
        <div><strong>{b.name}</strong><small>{time(b.modified_ms)} · {pretty(b.bytes)}</small></div>
        <span className="path">{pathName(b.path)}</span>
        {shaOf(b)&&<span className="path">SHA-256 {shaOf(b)}</span>}
      </div>)}</div>
    </div>:<p className="hint">备份目录中暂无整库备份。可在上方「整库备份与迁移」中创建；本页只读展示，不会自动清理原片或旧备份。</p>}
    <details className="storage-adv">
      <summary>高级：录像、导出与备份目录</summary>
      <p className="hint">修改仅影响之后保存的位置，不会移动已有文件。目录必须在本机磁盘上，且不能位于当前工作区或程序目录内。</p>
      {kinds.map(kind=>{
        const custom=info.custom[kind]
        return <div className="storagerow" key={kind}>
          <span>{dirLabels[kind]}目录{custom&&<em className="storage-tag">已自定义</em>}</span>
          <div>
            <span className="path">{pathName(dirValue(kind))}</span>
            <div className="actions">
              <button disabled={busy} onClick={()=>chooseDir(kind,dirValue(kind))}><FolderOpen/>修改{dirLabels[kind]}目录</button>
              {custom&&<button disabled={busy} onClick={()=>applyDir(kind,'')}>恢复默认{dirLabels[kind]}目录</button>}
            </div>
          </div>
        </div>
      })}
    </details>
  </>}
  {migrate&&info&&<Modal title={migrate.mode==='default'?'恢复默认位置':'修改数据位置'} close={()=>{if(!busy)setMigrate(undefined)}}>
    <div className="storage-form">
      <p>迁移会复制工作区、录像、导出、备份、设置与日志到目标目录并切换位置指针，<strong>不删除原数据</strong>；可重建缓存不会复制。</p>
      <p>{session?(offline?'归档后台连接中断，确认迁移时会先尝试关闭当前会话。':'归档后台仍连接，确认迁移时会先关闭并断开。'):'归档后台未连接，可以直接迁移。'}</p>
      <div className="storage-target">
        <div>
          <small>目标目录（本机文件夹）</small>
          <span className="path">{migrate.target?pathName(migrate.target):'尚未选择目标文件夹'}</span>
        </div>
        {migrate.mode==='move'&&<button type="button" disabled={busy} onClick={chooseMigrateTarget}><FolderOpen/>{migrate.target?'重新选择文件夹':'选择目标文件夹'}</button>}
      </div>
      <p className="hint">点击「选择目标文件夹」会打开本机目录树小窗口，可浏览各磁盘并新建文件夹。</p>
      <div className="actions">
        <button disabled={busy||!migrate.target.trim()} onClick={()=>checkTarget(migrate.target)}>检查目标</button>
      </div>
      {preview&&<div className="storage-preview">
        {preview.problems.length>0&&<p role="alert">无法迁移：{preview.problems.join('；')}</p>}
        <p>目标目录：{pathName(preview.target)}</p>
        <p>待复制 {preview.total_files} 个文件，共 {pretty(preview.total_bytes)}；需要可用空间 {pretty(preview.required_bytes)}（含 64 MiB 余量），目标盘可用 {pretty(preview.free_bytes)}。</p>
        {preview.items.length>0&&<ul className="storage-items">{preview.items.map(it=><li key={it.name}>{it.name}：{it.files} 个文件，{pretty(it.bytes)}</li>)}</ul>}
        {preview.ok&&<p className="hint">{session?'确认迁移会先关闭归档后台并断开。':'目标检查通过，可以确认迁移。'}</p>}
      </div>}
      {error&&<p role="alert">{error}</p>}
      <footer>
        <button disabled={busy} onClick={()=>setMigrate(undefined)}>取消</button>
        {session&&<button disabled={busy} onClick={()=>void run(async()=>{await api('shutdown');onClosed();notify('归档后台已关闭并断开，可以开始迁移。')})}>关闭归档后台并断开</button>}
        <button className="primary" disabled={busy||!preview?.ok||!migrate.target.trim()} onClick={()=>migrateNow(migrate.target)}>确认迁移</button>
      </footer>
    </div>
  </Modal>}
  {picker&&<FolderPicker title={picker.title} initial={picker.initial} confirmLabel={picker.confirmLabel} busy={busy} onCancel={()=>{if(!busy)setPicker(undefined)}} onPick={picker.onPick}/>}
 </section>
}
