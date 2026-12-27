import {invoke,isTauri} from '@tauri-apps/api/core'
export type Quota={wallet:string;window:string;unit:'requests'|'tokens'|'credits';observed_ms:number;saved_ms:number;valid_minutes:number;reset_ms:number|null;expires_ms:number;remaining:string;limit:string|null;low:boolean|null;late_count:number;state:'fresh'|'unknown'|'future'|'expired'|'reset'}
export type Wallet={windows_only?:boolean;windows?:Quota[];wallet:string;aliases:string[];currency:string;amount:string|null;remaining:string|null;limit:string|null;expires_ms:number;observed_ms:number;low_cash:boolean|null;low_quota:boolean|null;fresh:boolean}
export type Equipment={id:string;kind:string;label:string;owner:string;location:string;state:string;note:string}
export type Check={checks:number;gap_reports:number;saved_ms:number;observation:Equipment}
export type Profile={alias:string;vendor:string;protocol:string;product:string;provider:string;account:string;model:string;enabled:boolean}
export type Contest={profiles?:{profile:Profile;saved_ms:number}[];equipment:Check[];id:string;name:string;created_ms:number;event_revision:number;started_ms?:number;ended_ms?:number;wallets:Wallet[];handoff_config?:{bridge:string;platform:string;auto:boolean;event_revision:number}}
export type Handoff={id:string;reason:string;state:string;status?:string;flag?:string;outcome?:string;dir?:string;prompt_revision:number;dispatch_revision?:number;result_revision?:number;submit_revision?:number;updated_ms:number}
// 第 37 条：未解出（unsolved）不再进入待人工复核；仅异常项需复核。
export type ReviewState='pending'|'in-review'|'deferred'|'done'|'unsolved'|(string & {})
export type Task={handoff?:Handoff|null;tool_report_count:number;evidence_revision:number|null;receipt_conflict:boolean;origins:Record<string,number>;runs:number;usage_revision:number|null;contest:string;task:string;title:string;category:string;revision:number;head:string;review:ReviewState|null;review_label:string;receipt_label:string;needs_receipt_review:boolean;wp:string;source:string|null;last_ms:number|null;path:string;unregistered:string[]}
export type Watch={last_sync_ms:number|null;contest:string;task:string;source:string;run:string;filename:string;checked_ms:number;status:{revision?:number;pending_bytes?:number;generation?:number;error?:string;warning?:string}}
export type Snapshot={timeline?:Timeline;watchers?:Watch[];contests:Contest[];tasks:Task[];workspace_id:string;as_of_ms:number}
export type Session={instance:string;root:string;workspace_id:string;pid:number}
export type Entry={filed:boolean;excerpt:{source:{task:string;sha256:string;revision:number;first:number;last:number};start:number;end:number;hidden:number}|null;withdrawn:boolean;withdrawal:boolean;video:{session:string;range:string;parts:[string,string][]}|null;previous:string;run:string|null;file:string;rev:number;source:string;label:string|null;path:string;bytes:number;time:number;sha256:string}
export type Timeline={first_hash:string|null;items:Entry[];revision:number;head:string}
export type TokenParts={requests:number;input:number;output:number;cache_read:number;cache_write:number;reasoning:number}
export type Totals={price_versions?:Record<string,number>;estimated_exact?:Record<string,string>;token_parts?:TokenParts;tokens:number|null;requests:number;actual_micros:Record<string,number>;estimated_micros:Record<string,number>;unknown_cost:number;unstructured:number}
export type Allocation={link?:{state:'linked'|'ambiguous'|'unbound'|'unmatched';aliases:string[];wallet:string|null};provider:string;account:string;model:string;task:string;totals:Totals}
export type Budget={currency:string;limit:string;actual:string|null;estimated:string|null;remaining:string|null;status:'unknown'|'reached'|'projected'|'below';incomplete:boolean}
export type Price={currency:string;unit_tokens:number;input_micros:number;output_micros:number;cache_read_micros:number;cache_write_micros:number;reasoning_micros:number}
export type Usage=Totals & {statements?:import("./statements").Comparison[];rates?:{provider:string;account:string;model:string;version:string;prices:Price[];conflict:boolean}[];contest:string;budgets?:Budget[];breakdown:Allocation[];tasks:Record<string,Totals>;conflicts:{reason?:string;provider:string;account:string;request_id:string}[]}
// ---------- 第 37 条：官方接口余额聚合（models-balance）与计费总览（billing-overview） ----------
export type BalanceInfo={currency:string;total:string;granted?:string;topped_up?:string}
export type BalanceWallet={
 provider:string;provider_label?:string;source?:string|null;key_fp?:string;aliases?:string[];interface_ids?:string[];
 is_official?:boolean;status:string;status_label?:string;detail?:string;http_status?:number|null;
 is_available?:boolean|null;balances?:BalanceInfo[];low_balance?:boolean|null;
 checked_ms?:number|null;expires_ms?:number|null;age_ms?:number|null;cached?:boolean;stale?:boolean;endpoint?:string|null;
 [key:string]:unknown;
}
export type BalanceAggregate={currency:string;total:string;accounts?:number;providers?:string[];wallets?:string[];[key:string]:unknown}
export type ModelsBalance={ok?:boolean;error?:string;now_ms?:number;ttl_ms?:number;wallets?:BalanceWallet[];aggregates?:BalanceAggregate[]|Record<string,string|number>}
export type BillingPricing={version?:string;updated_ms?:number;note?:string;currency?:string;[key:string]:unknown}
export type BillingOfficialInterface={alias?:string;id?:string;provider?:string;provider_label?:string;vendor?:string;model?:string;base_url?:string;official?:boolean;is_official?:boolean;auto_billing?:boolean;[key:string]:unknown}
export type BillingAutoCost={currency?:string;micros?:number;amount?:string|number;requests?:number;tokens?:number;provider?:string;account?:string;model?:string;at_ms?:number;[key:string]:unknown}
export type BillingOverview={
 ok?:boolean;error?:string;
 pricing?:BillingPricing|Record<string,unknown>|unknown[]|null;
 official?:{interfaces?:BillingOfficialInterface[];providers?:unknown[];auto_billing?:boolean;[key:string]:unknown}|null;
 auto_billing?:{costs?:Record<string,BillingAutoCost[]>|BillingAutoCost[]|number|string|null;observed_requests?:number;total_micros?:number;[key:string]:unknown}|null;
 [key:string]:unknown;
}
export type Preview={preview:string;expires_ms:number;snapshot:{sensitivity:string;exclusions:string;tasks:Record<string,{missing:string[];revision:number;material_bytes:number}>}}
export const sources:Record<string,string>={attachment:'题面与附件',swarm:'蜂群记录',btfly:'BTFly 记录',note:'人工记录',artifact:'过程文件',screenshot:'截图',receipt:'未分类回执',video:'录像索引',usage:'未对账用量',report:'WP 材料'}
export const time=(ms:number|null)=>ms?new Date(ms).toLocaleString('zh-CN',{hour12:false}):'暂无记录'
export const pathName=(p:string|null|undefined)=>typeof p==='string'?p.replace(/^[\\]{2}[?][\\]/,''):''
export function estimatedUnits(v:Totals,currency:string){
 const exact=v.estimated_exact?.[currency]
 if(exact!==undefined){
    const [whole,frac='']=exact.split('.')
    return BigInt(whole+frac.padEnd(12,'0'))
 }
 const n=v.estimated_micros[currency]
 return n==null?-1n:BigInt(n)*1000000n
}
export function estimateLabel(rows:Totals[]){
 const sums=new Map<string,bigint>()
 for(const row of rows)for(const c of Object.keys(row.estimated_micros)){
   sums.set(c,(sums.get(c)??0n)+estimatedUnits(row,c))
 }
 return Array.from(sums,([c,n])=>{
    const digits=n.toString().padStart(13,'0')
    const fraction=digits.slice(-12).replace(/0+$/,'')
    return c+' '+digits.slice(0,-12)+(fraction?'.'+fraction:'')
 }).join(' / ')||'未登记'
}
export const cost=(v:Record<string,number>)=>Object.entries(v).map(([k,n])=>k+' '+(n/1e6).toLocaleString('zh-CN',{maximumFractionDigits:6})).join(' / ')||'未登记'
export function api<T>(op:string,...args:string[]):Promise<T>{
 if(!isTauri())return Promise.reject(new Error('请在 Windows 版 CTF-Astionax中枢 中打开工作区。浏览器无法连接本机后台。'))
 return invoke<T>('archive',{op,args})
}
export type BootCandidate={path:string;workspace_id:string;updated_ms:number|null;contests:number}
export type BootOpenedResult={state:'opened';session:Session;workspace:string;created:boolean;external:boolean;last_contest:string|null;notices:string[]}
export type BootChooseResult={action:'choose';reason:string;candidates:BootCandidate[];message:string;default_workspace:string}
export type BootErrorResult={action:'error';reason:string;path?:string|null;message:string;default_workspace?:string}
export type BootFailedResult={state:'error';reason:string;path?:string|null;message:string;default_workspace?:string}
export type BootResult=BootOpenedResult|BootChooseResult|BootErrorResult|BootFailedResult
export type StorageBackup={path:string;name:string;bytes:number;modified_ms:number}
export type StorageMigration={target:string;requested_ms:number;state:'pending'|'deferred'}
export type StorageInfo={
 data_root:string;install_root:string;base_root:string;redirected:boolean;
 default_workspace:string;workspace:string|null;workspace_id:string|null;
 free_bytes:number|null;
 recordings_dir:string;exports_dir:string;backups_dir:string;
 custom:{recordings:boolean;exports:boolean;backups:boolean};
 backups:StorageBackup[];cache_bytes:number;cache_files:number;
 migration:StorageMigration|null
}
export type MigrateItem={name:string;files:number;bytes:number}
export type MigratePreview={ok:boolean;problems:string[];target:string;items:MigrateItem[];total_files:number;total_bytes:number;free_bytes:number;required_bytes:number}
export type MigrateResult={state:'done';from:string;target:string;files:number;bytes:number;workspace:string}|{state:'deferred'}
export type CacheClean={freed_bytes:number;removed_files:number}
export type BloodRank='first'|'second'|'third'
export type BloodEntry={rank:BloodRank;at_ms:number|null;note:string;recorded_ms:number}
export type BloodList={entries:Record<string,BloodEntry>;unknown:string[]}
// ---------- 第 32 批：平台状态 / 自动血位（platform-status / platform-blood） ----------
export type PlatformBloodStatus='first'|'second'|'third'|'solved_no_blood'|'unsolved'|'unavailable'|'unchecked'
export type PlatformBloodTop={rank:BloodRank;label:string;team:string;at_ms:number|null}
export type PlatformBloodEntry={
 status:PlatformBloodStatus;
 label:string;
 our_rank:number|null;
 our_blood:BloodRank|null;
 our_team:string|null;
 top:PlatformBloodTop[];
 solves_count:number;
 checked_ms:number;
 message:string;
 error_kind:string|null;
}
export type PlatformBloodCounts={total:number;first:number;second:number;third:number;solved_no_blood:number;unsolved:number;unavailable:number;unchecked:number}
export type PlatformBlood={
 ok?:boolean;
 error?:string;
 contest?:string;
 checked_ms?:number;
 entries?:Record<string,PlatformBloodEntry>;
 counts?:PlatformBloodCounts;
}
export type PlatformGateCheck={id:string;label:string;ok:boolean;required:boolean;detail:string}
export type PlatformGate={status:'unchecked'|'ok'|'failed'|'unverified';ok:boolean;checked_ms:number;checks:PlatformGateCheck[];missing:string[];error_kind:string;message:string}
export type PlatformHealth={last_ok_ms:number;last_attempt_ms:number;last_error:string|null;error_kind:string|null;retry_after_ms:number;next_attempt_ms:number;consecutive_failures:number}
export type PlatformStatusKind='unconfigured'|'unchecked'|'ok'|'failed'|'unverified'|'paused'
export type PlatformStatus={
 ok?:boolean;
 error?:string;
 contest?:string;
 configured:boolean;
 kind:string;
 kind_label:string;
 kind_mode:string;
 supported:boolean;
 unverified:boolean;
 auto_sync:boolean;
 paused:boolean;
 connected:boolean;
 sync_available:boolean;
 status:PlatformStatusKind;
 status_label:string;
 gate?:PlatformGate|null;
 health?:PlatformHealth|null;
 last_ok_ms:number|null;
 last_sync_ms:number|null;
 last_check_ms:number|null;
 last_error:string|null;
 error_kind:string|null;
 next_attempt_ms:number|null;
 retry_after_ms:number|null;
 sync_interval_ms:number|null;
 revision:number;
 blood_capability:string;
 token_state:string;
 has_token:boolean;
 archive_changed:boolean;
}
export type AttachDirAttached={file:string;task:string;revision:number;sha256:string}
export type AttachDirResult={dir:string;attached:AttachDirAttached[];duplicates:{file:string;task:string}[];inboxed:{file:string;id:string}[];skipped:{file:string;reason:string}[];total:number}
export type ConsoleAiResult={ok:true;text:string;model:string;interface:string;elapsed_ms:number}
export type ConsoleAiRequest={question:string;context:Record<string,unknown>}

// ---------- 第 10 批：中控台内置 Harness Agent ----------
export type HarnessTier='T0'|'T1'|'T2'
export type HarnessModelStatus={app?:string;configured?:boolean;interface?:string;model?:string;verified?:boolean}
export type HarnessAutomation={schema?:string;auto_handoff_btfly?:boolean;tick_seconds?:number;max_steps?:number;swarm_msg_port?:number;updated_ms?:number}
export type HarnessStatus={ok?:boolean;model?:HarnessModelStatus|null;sessions?:number;skills?:number;experiences?:number;automation?:HarnessAutomation|null;workspace_id?:string;error?:string}
export type HarnessToolInfo={name:string;label?:string;description?:string;tier?:string;confirm?:boolean;args?:Record<string,unknown>}
export type HarnessToolList={ok?:boolean;tools?:HarnessToolInfo[];error?:string}
export type HarnessToolResult={ok:boolean;summary?:string;error?:string;data?:unknown}
export type HarnessPendingAction={id:string;tool:string;label?:string;args?:Record<string,unknown>;tier?:string}
export type HarnessStep={tool:string;tier?:string;ok:boolean;summary?:string;error?:string;duration_ms?:number;args?:Record<string,unknown>}
export type HarnessEvent={
 ts?:number;
 type:string;
 text?:string;
 tool?:string;
 label?:string;
 args?:Record<string,unknown>;
 tier?:string;
 ok?:boolean;
 summary?:string;
 error?:string;
 duration_ms?:number;
 id?:string;
 decision?:string;
 executed?:boolean;
 seq?:number;
 items?:HarnessSuggestion[];
 reply?:string;
 pending?:HarnessPendingAction[];
 steps?:HarnessStep[];
 steps_used?:number;
}
export type HarnessSuggestion={label?:string;prompt?:string;tool?:string;args?:Record<string,unknown>;page?:string;tab?:string}
export type HarnessApprovalMode='confirm'|'auto'
export type HarnessJobStart={ok?:boolean;job?:string;session?:string;error?:string}
export type HarnessJobPoll={ok?:boolean;state?:'running'|'done'|'error';session?:string;events?:HarnessEvent[];next_after?:number;result?:HarnessChatResult;error?:string}
export type HarnessPolicy={schema?:string;allow?:string[];updated_ms?:number}
export type HarnessPolicyResult={ok?:boolean;policy?:HarnessPolicy;error?:string}
export type HarnessAutomationResult={ok?:boolean;automation?:HarnessAutomation;error?:string}
export type HarnessChatResult={ok?:boolean;session?:string;reply?:string;done?:boolean;pending?:HarnessPendingAction[];steps?:HarnessStep[];steps_used?:number;candidate?:string;error?:string;suggestions?:HarnessSuggestion[]}
export type HarnessSessionSummary={id:string;title?:string;updated_ms?:number;events?:number}
export type HarnessSessionList={ok?:boolean;sessions?:HarnessSessionSummary[];error?:string}
export type HarnessSessionDetail={ok?:boolean;id?:string;title?:string;events?:HarnessEvent[];error?:string}
export type HarnessApproveResult={ok?:boolean;decision?:string;executed?:boolean;result?:HarnessToolResult;error?:string}
export type HarnessSkill={name:string;description?:string;trigger?:string;source?:string;enabled?:boolean;risk?:string}
export type HarnessSkillList={ok?:boolean;skills?:HarnessSkill[];error?:string}
export type HarnessSkillLoad={ok?:boolean;name?:string;content?:string;source?:string;enabled?:boolean;error?:string}
export type HarnessExperience={id:string;scope?:string;trigger?:string;lesson?:string;confidence?:string;enabled?:boolean;source?:string;created_ms?:number;uses?:number;last_used_ms?:number}
export type HarnessExperienceList={ok?:boolean;experiences?:HarnessExperience[];count?:number;error?:string}
export type HarnessSettingItem={key:string;label?:string;value?:unknown;type?:string;enum?:string[];min?:number;max?:number;editable?:boolean;requires_form?:string|null;risk?:string;effect?:string;configured?:boolean}
export type HarnessSettingGroup={id:string;label?:string;items:HarnessSettingItem[]}
export type HarnessSettingsList={schema?:string;groups?:HarnessSettingGroup[];generated_ms?:number;settings?:HarnessSettingsList;error?:string}
export type HarnessSettingChange={key:string;ok?:boolean;old?:unknown;new?:unknown;error?:string;effect?:string;skipped?:boolean}
export type HarnessSettingsSetResult={ok?:boolean;error?:string;results?:HarnessSettingChange[]}
export type HarnessSimpleResult={ok?:boolean;error?:string;candidate?:string}
