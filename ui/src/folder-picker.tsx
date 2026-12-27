import {useEffect,useRef,useState} from 'react'
import {ArrowUp,ChevronDown,ChevronRight,File,Folder,FolderPlus,HardDrive,Home,Monitor,RefreshCw} from 'lucide-react'
import {api,pathName} from './archive'
import {Modal} from './forms'
import './folder-picker.css'

export type FolderPickerEntry={name:string;path:string;kind:'dir'|'file';bytes?:number|null;modified_ms?:number|null}
type FolderPickerRoot={path:string;label:string}
type FolderPickerBrowse={path:string|null;parent:string|null;home?:string|null;roots?:FolderPickerRoot[];entries:FolderPickerEntry[];dirs:number;files:number;truncated:boolean;free_bytes?:number|null}
type TreeEntry={loading?:boolean;loaded?:boolean;error?:string;dirs:FolderPickerEntry[]}
type TreeMap=Record<string,TreeEntry>

const errText=(e:unknown)=>e instanceof Error?e.message:String(e)
const pathKey=(p:string)=>p.replace(/\//g,'\\').replace(/\\+$/,'').toLowerCase()
const fmtBytes=(n:number|null|undefined)=>{
 if(n==null)return ''
 if(n<1024)return n+' B'
 if(n<1048576)return (n/1024).toFixed(1)+' KiB'
 if(n<1073741824)return (n/1048576).toFixed(1)+' MiB'
 return (n/1073741824).toFixed(2)+' GiB'
}
const ancestors=(p:string):string[]=>{
 const norm=pathName(p).replace(/\//g,'\\').replace(/\\+$/,'')
 if(/^[A-Za-z]:$/.test(norm))return [norm+'\\']
 if(!/^[A-Za-z]:\\/.test(norm))return []
 const drive=norm.slice(0,2)+'\\'
 const rest=norm.slice(3).split('\\').filter(Boolean)
 const out=[drive]
 let cur=drive
 for(const seg of rest){cur=cur.endsWith('\\')?cur+seg:cur+'\\'+seg;out.push(cur)}
 return out
}

function TreeNode({path,name,level,isDrive,expanded,currentKey,selectedKey,tree,onToggle,onOpen}:{
 path:string;name:string;level:number;isDrive?:boolean;
 expanded:Set<string>;currentKey:string;selectedKey:string;tree:TreeMap;
 onToggle:(path:string)=>void;onOpen:(path:string)=>void;
}){
 const key=pathKey(path)
 const open=expanded.has(key)
 const node=tree[key]
 const dirs=node?.dirs??[]
 const current=currentKey===key
 const selected=selectedKey===key
 const loading=open&&!node?.loaded&&!node?.error
 const indent=6+level*14
 return <div className="fp-tree-node" role="treeitem" aria-expanded={open} aria-label={name}>
  <div className={'fp-tree-row'+(current?' current':'')+(selected?' selected':'')} style={{paddingLeft:indent}}>
   <button type="button" className="fp-twist" tabIndex={-1} aria-label={(open?'收起 ':'展开 ')+name} onClick={()=>onToggle(path)}>
    {open?<ChevronDown/>:<ChevronRight/>}
   </button>
   <button type="button" className="fp-tree-label" title={path} onClick={()=>onOpen(path)}>
    {isDrive?<HardDrive/>:<Folder/>}<span>{name}</span>
   </button>
  </div>
  {open&&<div role="group">
   {(loading||node?.loading)&&<div className="fp-tree-note" style={{paddingLeft:indent+22}}>正在读取…</div>}
   {node?.error&&<div className="fp-tree-note fp-err" style={{paddingLeft:indent+22}}>{node.error}</div>}
   {node?.loaded&&!dirs.length&&<div className="fp-tree-note" style={{paddingLeft:indent+22}}>无子文件夹</div>}
   {dirs.map(d=><TreeNode key={d.path} path={d.path} name={d.name} level={level+1} expanded={expanded} currentKey={currentKey} selectedKey={selectedKey} tree={tree} onToggle={onToggle} onOpen={onOpen}/>)}
  </div>}
 </div>
}

export function FolderPicker({title,initial='',confirmLabel='选择此文件夹',busy=false,onCancel,onPick}:{
 title:string;initial?:string;confirmLabel?:string;busy?:boolean;
 onCancel:()=>void;onPick:(path:string)=>void;
}){
 const alive=useRef(true)
 const [roots,setRoots]=useState<FolderPickerRoot[]>([])
 const [home,setHome]=useState('')
 const [current,setCurrent]=useState<FolderPickerBrowse>()
 const [selected,setSelected]=useState('')
 const [tree,setTree]=useState<TreeMap>({})
 const [expanded,setExpanded]=useState<Set<string>>(new Set())
 const [pathEdit,setPathEdit]=useState('')
 const [loading,setLoading]=useState(true)
 const [error,setError]=useState('')
 const [newOpen,setNewOpen]=useState(false)
 const [newName,setNewName]=useState('')
 const [newError,setNewError]=useState('')
 const [creating,setCreating]=useState(false)

 async function loadTree(path:string,ignoreCache=false){
   const key=pathKey(path)
   if(!ignoreCache&&tree[key]?.loaded)return
   setTree(t=>({...t,[key]:{...t[key],loading:true,error:undefined,dirs:t[key]?.dirs??[]}}))
   try{
     const b=await api<FolderPickerBrowse>('fs-browse',path)
     if(!alive.current)return
     setTree(t=>({...t,[key]:{loading:false,loaded:true,error:undefined,dirs:b.entries.filter(e=>e.kind==='dir')}}))
   }catch(e){
     if(!alive.current)return
     setTree(t=>({...t,[key]:{loading:false,loaded:false,error:errText(e),dirs:[]}}))
   }
 }
 async function expandPath(path:string){
   const chain=ancestors(path)
   for(const anc of chain){if(!alive.current)return;await loadTree(anc)}
   if(!alive.current||!chain.length)return
   setExpanded(prev=>{const next=new Set(prev);for(const anc of chain)next.add(pathKey(anc));return next})
 }
 async function navigate(path:string,selectTarget=true){
   if(!path.trim()){setError('请输入文件夹路径');return}
   setLoading(true);setError('')
   try{
     const b=await api<FolderPickerBrowse>('fs-browse',path.trim())
     if(!alive.current)return
     const next=b.path??path.trim()
     setCurrent(b);setPathEdit(next)
     if(selectTarget)setSelected(next)
     await expandPath(next)
   }catch(e){if(alive.current)setError(errText(e))}
   finally{if(alive.current)setLoading(false)}
 }
 function toggleTree(path:string){
   const key=pathKey(path)
   if(expanded.has(key)){
     setExpanded(prev=>{const next=new Set(prev);next.delete(key);return next})
     return
   }
   setExpanded(prev=>{const next=new Set(prev);next.add(key);return next})
   if(!tree[key]?.loaded)void loadTree(path)
 }
 useEffect(()=>{
   alive.current=true
   void (async()=>{
     setLoading(true)
     try{
       const rootInfo=await api<FolderPickerBrowse>('fs-browse','')
       if(!alive.current)return
       const list=rootInfo.roots??[]
       setRoots(list);setHome(rootInfo.home??'')
       const seen=new Set<string>()
       const candidates=[pathName(initial).trim(),rootInfo.home??'',list[0]?.path??''].filter(Boolean)
       for(const candidate of candidates){
         const key=pathKey(candidate)
         if(seen.has(key))continue
         seen.add(key)
         try{
           const b=await api<FolderPickerBrowse>('fs-browse',candidate)
           if(!alive.current)return
           const next=b.path??candidate
           setCurrent(b);setPathEdit(next);setSelected(next);setError('')
           await expandPath(next)
           if(alive.current)setLoading(false)
           return
         }catch{/* 尝试下一个起始位置 */ }
       }
       throw new Error('未能读取本机目录，请检查路径')
     }catch(e){if(alive.current){setError(errText(e));setLoading(false)}}
   })()
   return()=>{alive.current=false}
 },[])

 async function createFolder(){
   if(!current?.path||creating)return
   const name=newName.trim()
   if(!name){setNewError('请输入文件夹名称');return}
   setCreating(true);setNewError('');setError('')
   try{
     const made=await api<{ok:boolean;path:string}>('fs-mkdir',current.path,name)
     if(!alive.current)return
     setNewOpen(false);setNewName('')
     await navigate(made.path,true)
   }catch(e){if(alive.current)setNewError(errText(e))}
   finally{if(alive.current)setCreating(false)}
 }
 const noClose=busy||creating
 const currentKey=pathKey(current?.path??'')
 const selectedKey=pathKey(selected)
 const rootDirs=current?.entries.filter(e=>e.kind==='dir')??[]
 const rootFiles=current?.entries.filter(e=>e.kind==='file')??[]
  const free=current?.free_bytes
 return <Modal title={title} className="folder-picker-dialog" close={()=>{if(!noClose)onCancel()}}>
  <div className="folder-picker">
   <div className="fp-bar">
    <button type="button" className="plain fp-iconbtn" aria-label="上一级" title="上一级" disabled={!current?.parent||loading} onClick={()=>{if(current?.parent)void navigate(current.parent,true)}}><ArrowUp/></button>
    <form className="fp-pathform" onSubmit={e=>{e.preventDefault();void navigate(pathEdit,true)}}>
     <input aria-label="当前文件夹路径" value={pathEdit} spellCheck={false} onChange={e=>setPathEdit(e.target.value)} placeholder="输入或粘贴本机文件夹路径" autoComplete="off"/>
     <button type="submit" disabled={loading||!pathEdit.trim()}>前往</button>
    </form>
    <button type="button" className="plain fp-iconbtn" aria-label="刷新目录" title="刷新目录" disabled={loading||!current?.path} onClick={()=>{if(current?.path)void navigate(current.path,false)}}><RefreshCw/></button>
   </div>
   <div className="fp-panes">
    <div className="fp-tree" role="tree" aria-label="本机目录树">
     <div className="fp-pane-title"><Monitor/>此电脑</div>
     {home&&<button type="button" className={'fp-shortcut'+(currentKey===pathKey(home)?' current':'')} title={home} onClick={()=>void navigate(home,true)}><Home/><span>主目录</span></button>}
     {roots.map(root=><TreeNode key={root.path} path={root.path} name={root.label} isDrive level={0} expanded={expanded} currentKey={currentKey} selectedKey={selectedKey} tree={tree} onToggle={toggleTree} onOpen={p=>void navigate(p,true)}/>)}
     {!roots.length&&!loading&&<div className="fp-tree-note">未找到本机磁盘</div>}
    </div>
    <div className="fp-main">
     <div className="fp-main-head">
      <div className="fp-main-title"><Folder/><b title={pathName(current?.path)}>{current?.path?pathName(current.path):'此电脑'}</b></div>
      <small>{current?`${current.dirs} 个文件夹 · ${current.files} 个文件${free!=null?' · 可用 '+fmtBytes(free):''}`:'正在读取本机目录…'}</small>
     </div>
     <div className={'fp-entries'+(loading?' is-loading':'')} role="list" aria-label="文件夹内容">
      {loading&&!current&&<div className="fp-empty">正在读取本机目录…</div>}
      {!loading&&error&&<div className="fp-empty fp-err" role="alert">{error}</div>}
      {current&&!current.entries.length&&!loading&&!error&&<div className="fp-empty">这个文件夹是空的</div>}
      {!error&&current&&rootDirs.map(d=><button type="button" role="listitem" key={d.path} className={'fp-entry dir'+(pathKey(d.path)===selectedKey?' selected':'')} title="单击选择，双击进入" onClick={()=>setSelected(d.path)} onDoubleClick={()=>void navigate(d.path,true)}>
       <Folder/><span className="fp-entry-name">{d.name}</span><small>文件夹</small>
      </button>)}
      {!error&&current&&rootFiles.map(f=><div role="listitem" key={f.path} className="fp-entry file" title="文件（仅展示，目标需选择文件夹）">
       <File/><span className="fp-entry-name">{f.name}</span><small>{[fmtBytes(f.bytes),f.modified_ms?new Date(f.modified_ms).toLocaleString('zh-CN',{hour12:false}):''].filter(Boolean).join(' · ')}</small>
      </div>)}
      {loading&&current&&<div className="fp-loading-mask">正在读取…</div>}
     </div>
     {current?.truncated&&<p className="fp-note">此文件夹项目过多，仅显示前 2000 项；可继续进入子文件夹浏览。</p>}
    </div>
   </div>
   {error&&!current&&<p role="alert" className="fp-error-line">{error}</p>}
   <div className="fp-foot">
    <div className="fp-target">
     <small>已选目标文件夹</small>
     <span className="path">{selected?pathName(selected):'未选择'}</span>
    </div>
    {newOpen&&<div className="fp-newrow">
     <label htmlFor="fp-newname">在当前文件夹新建</label>
     <input id="fp-newname" aria-label="新文件夹名称" value={newName} disabled={creating} maxLength={120} autoFocus onChange={e=>{setNewName(e.target.value);setNewError('')}} onKeyDown={e=>{if(e.key==='Enter'){e.preventDefault();void createFolder()}if(e.key==='Escape'){e.preventDefault();setNewOpen(false);setNewError('')}}}/>
     <button type="button" className="primary" disabled={creating||!newName.trim()} onClick={()=>void createFolder()}>{creating?'创建中…':'创建'}</button>
     <button type="button" disabled={creating} onClick={()=>{setNewOpen(false);setNewError('')}}>取消</button>
    </div>}
    {newError&&<p role="alert">{newError}</p>}
    <div className="fp-actions">
     <button type="button" disabled={!current?.path||loading||creating||busy} onClick={()=>{setNewError('');setNewName('新建文件夹');setNewOpen(true)}}><FolderPlus/>新建文件夹</button>
     <span/>
     <button type="button" disabled={busy||creating} onClick={onCancel}>取消</button>
     <button type="button" className="primary" disabled={!selected||loading||busy||creating} onClick={()=>selected&&onPick(selected)}>{busy?'保存中…':confirmLabel}</button>
    </div>
   </div>
  </div>
 </Modal>
}

