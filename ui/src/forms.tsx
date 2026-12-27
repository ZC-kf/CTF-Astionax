import {useState,useRef,useEffect,type ReactNode} from 'react'
import {X,FolderOpen} from 'lucide-react'
import {sources} from './archive'
// 第 37 条：取消手工钱包/预算/设备核验表单入口；保留题目登记、复核、回执、用量等既有表单。
export type FormName='verify-review'|'verify-media'|'link-video'|'backup'|'restore-backup'|'verify-backup'|'verify-logs'|'watch'|'start'|'end'|'contest'|'task'|'import'|'review'|'tool-report'|'receipt'|'usage'|'verify-export'|'verify-contest'
function localDateTime(d=new Date()){
 const p=(n:number)=>String(n).padStart(2,'0')
 return `${d.getFullYear()}-${p(d.getMonth()+1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}`
}
const titles:Record<FormName,string>={'verify-review':'核验复核材料','verify-media':'校验含原片副本','link-video':'关联录像区间',backup:'备份整个工作区','restore-backup':'恢复到新目录','verify-backup':'核验整库备份','verify-logs':'核验日志副本',watch:'关联本地日志',start:'开始本场计时',end:'结束本场计时',contest:'新建赛事',task:'登记题目',import:'导入材料',review:'登记复核','tool-report':'登记工具自报',receipt:'登记回执',usage:'登记用量','verify-export':'校验单题副本','verify-contest':'校验全场副本'}
export function Modal({title,close,children,className}:{title:string;close:()=>void;children:ReactNode;className?:string}){
 const ref=useRef<HTMLDialogElement>(null)
 useEffect(()=>{ref.current?.showModal()},[])
 return <dialog ref={ref} className={className} onCancel={e=>{e.preventDefault();close()}}>
  <header><h2>{title}</h2><button className="plain" aria-label="关闭" onClick={close}><X/></button></header>
  {children}</dialog>
}
export function RecordForm({form,close,submit,busy,error,subject}:{form:FormName;close:()=>void;submit:(args:string[])=>void;busy:boolean;error:string;subject?:string}){
 const [key]=useState(()=>crypto.randomUUID())
 const text=(label:string,id=false,initial='')=><label>{label}<input defaultValue={initial} name={label} required pattern={id?'[a-z0-9_\\-]{1,48}':'.*\\S.*'} title={id?'1–48 位小写字母、数字、短横线或下划线':'请填写内容'} maxLength={id?48:160} autoComplete="off"/></label>
 const select=(name:string,list:Record<string,string>,initial?:string)=><label>{name}<select name={name} defaultValue={initial}>{Object.entries(list).map(([id,label])=><option key={id} value={id}>{label}</option>)}</select></label>
 const file=['import','review','tool-report','receipt','usage'].includes(form)
 return <Modal title={titles[form]} close={close}><form onSubmit={e=>{
   e.preventDefault()
   const fields=Array.from(new FormData(e.currentTarget).values()).map(v=>String(v).trim())
   if(form==='contest'){
    const [name,start]=fields
    const startMs=new Date(start).getTime()
    if(!start||!Number.isFinite(startMs)){
      const input=e.currentTarget.elements.namedItem('开始时间') as HTMLInputElement
      input.setCustomValidity('请选择有效的开始时间')
      input.reportValidity()
      return
    }
    submit([name,String(startMs)]);return
  }
  if(form==='receipt'){
      const [stage,outcome,origin,stamp]=fields
      submit([stage,outcome,origin,stamp?String(new Date(stamp).getTime()):'-',key]);return
   }
   if(form==='link-video'){
     const micros=fields.map(v=>{const [h,m,s]=v.split(':').map(Number);return String(Math.round((h*3600+m*60+s)*1000000))})
     submit([...micros,key]);return
   }
   submit(form==='start'||form==='end'?[form,key]:file?[...fields,key]:fields)}}>
  {file&&<p>{subject}</p>}
  {(form==='start'||form==='end')&&<p>确认{form==='start'?'从现在开始记录':'结束'}「{subject}」的本地计时？该时间将写入档案，独立录制与外部程序不受影响。</p>}
  {form==='contest'&&<>
    <label>赛事名称<input name="赛事名称" required pattern={'.*\\S.*'} title="请填写赛事名称" maxLength={160} autoComplete="off" placeholder="例如：2026 冬季 CTF 校内赛"/></label>
    <label>开始时间<input name="开始时间" type="datetime-local" required defaultValue={localDateTime()} min="2000-01-01T00:00" max="2100-12-31T23:59"/></label>
    <p className="hint">赛事编号由 CTF-Astionax中枢 自动创建并管理；开始时间会写入本场比赛的开始记录。</p>
  </>}
  {form==='task'&&<>{text('题号',true)}{text('分类')}{text('题名')}</>}
  {form==='link-video'&&<>
   <p>{subject} · 从本次录像开头计时，输入时:分:秒，可带三位毫秒。结束位置不计入区间。</p>
   {['开始位置','结束位置'].map((label,i)=><label key={label}>{label}<input name={'position'+i} placeholder={i?'01:00:05':'00:59:50'} pattern="[0-9]{2}:[0-5][0-9]:[0-5][0-9]([.][0-9]{1,3})?" title="如 00:12:36.500" required/></label>)}
   <p>选择原始 CCB-recording 目录，核对覆盖该区间的已封存原片。只保存定位和摘要。画面及录制缺口仍需人工核对。</p>
  </>}
  {form==='watch'&&<>
   {select('来源',{note:'人工记录',swarm:'蜂群记录',btfly:'BTFly 记录'})}
   {text('运行编号',true)}
   <p>只选择属于本题的 UTF-8 文本文件。归档后台持续读取该路径下的完整行，包括文件轮转后的新内容。关闭界面仍会继续。解除关联或退出后台后停止，历史原件保留。</p>
  </>}
  {form==='import'&&select('材料类型',sources)}
  {form==='review'&&select('人工复核',{pending:'待复核','in-review':'复核中',deferred:'暂缓',done:'队员已结束'})}
  {form==='tool-report'&&<>
    {select('报告来源',{swarm:'蜂群',btfly:'BTFly'})}
    {text('运行编号',true)}{text('阶段编号',true)}
    {select('工具自报状态',{unknown:'未知','in-progress':'处理中',unresolved:'未解决',confirmed:'成功'})}
    <p>选择该次运行留存的文件。工具自报单独留档，不会变更回执或人工复核状态。</p>
  </>}
  {form==='receipt'&&<>{text('阶段编号',true)}{select('观察到的结果',{unknown:'结果未知',correct:'本次正确','already-solved':'此前已解',incorrect:'本次错误'})}
    {select('凭证来源',{other:'其他凭证','platform-export':'平台导出','platform-screenshot':'平台截图'})}
    <label>凭证时间（可选，按本机时区）<input name="official" type="datetime-local" step="0.001" min="1970-01-02T00:00" max="9999-12-30T23:59"/></label>
    <p>时间或时区不明时请留空。无法确认归属时，到「导入材料」选择「未分类回执」。</p>
  </>}
  {form==='usage'&&<p>只选本题的最终用量记录，可用单条 JSON、JSON 数组或每行一条的 JSONL，每批最多 500 条。任一条格式无效时整批退回。没有可靠请求编号时，请改为导入未对账用量文件。</p>}
  {form==='backup'&&<p>请先保存并关闭档案内的文件。将复制所选工作区内所有普通文件和目录，包含原始材料、未登记文件与本机审计记录。外部录像需另存。备份未经脱敏，请保存在私有目录。</p>}
  {form==='restore-backup'&&<p>仅恢复自己信任的备份。会先核对备份，随后在新目录内重建索引，原库与备份保持原样。恢复后请只使用一份档案。</p>}
  {(form.startsWith('verify-')||form==='restore-backup')&&<label>单独保存的清单 SHA-256<input name="hash" pattern={form.endsWith('backup')?'[a-fA-F0-9]{64}':'[a-f0-9]{64}'} required maxLength={64}/></label>}
  {file&&<p>选择已保存的原件。人工登记不代表平台核验。</p>}
  {form==='task'&&<p>编号仅用小写字母、数字、短横线和下划线。</p>}
  {error&&<p role="alert">{error}</p>}
  <footer><button type="button" onClick={close} disabled={busy}>取消</button><button className="primary" disabled={busy}>{form==='link-video'?(busy?'正在核验原片…':'选择录像目录并关联'):file?<><FolderOpen/>选择文件并保存</>:form.startsWith('verify-')?'选择目录并校验':form==='backup'?'选择工作区和保存位置':form==='restore-backup'?'选择备份和恢复位置':form==='watch'?'选择日志并持续读取':form==='contest'?'创建赛事':'保存'}</button></footer>
 </form></Modal>
}
