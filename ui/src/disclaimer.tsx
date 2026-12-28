import {useState} from 'react'
import {BadgeCheck, Lock, Scale, ShieldCheck, TriangleAlert} from 'lucide-react'
import brandLogo from './assets/ax-brand.png'
import {APP_NAME, AUTHOR, DISCLAIMER_TITLE, LICENSE, ORG} from './legal'
import './disclaimer.css'

export function StartupDisclaimer({onAccept}: {onAccept: () => void}) {
  const [read, setRead] = useState(false)
  return (
    <div className="disclaimer-screen" role="dialog" aria-modal="true" aria-labelledby="disclaimer-title">
      <article className="disclaimer-card">
        <header className="disclaimer-bar">
          <div className="disclaimer-brand">
            <img className="disclaimer-logo" src={brandLogo} alt="Astrionax 星冽 AX"/>
            <div className="disclaimer-brand-text">
              <small>{ORG}</small>
              <strong>{APP_NAME}</strong>
            </div>
          </div>
          <span className="disclaimer-lock"><Lock/> 启动必读 · 不可跳过</span>
        </header>

        <div className="disclaimer-alert" role="alert">
          <span className="disclaimer-alert-icon"><TriangleAlert/></span>
          <div>
            <strong>注意：使用前必须阅读并确认</strong>
            <p>本软件仅用于 CTF 竞赛解题学习，禁止任何未经授权的攻击、扫描、入侵或违法用途。</p>
          </div>
        </div>

        <div className="disclaimer-title-row">
          <div>
            <p className="disclaimer-kicker">STARTUP ACKNOWLEDGEMENT</p>
            <h1 id="disclaimer-title">{DISCLAIMER_TITLE}</h1>
          </div>
          <ShieldCheck className="disclaimer-shield" aria-hidden="true"/>
        </div>

        <div className="disclaimer-rules">
          <div className="disclaimer-rule">
            <span className="disclaimer-num">01</span>
            <div>
              <h2>仅限 CTF 竞赛解题学习</h2>
              <p>用于 CTF 竞赛解题、比赛档案整理与网络安全技术学习交流；不得用于任何未经授权的攻击、扫描、入侵、破坏或其他违法用途。</p>
            </div>
          </div>
          <div className="disclaimer-rule disclaimer-rule-warn">
            <span className="disclaimer-num">02</span>
            <div>
              <h2>其他用途后果自负</h2>
              <p>因使用、误用或滥用本软件造成的任何直接或间接损失，由使用者自行承担，作者不承担任何责任。</p>
            </div>
          </div>
          <div className="disclaimer-rule">
            <span className="disclaimer-num">03</span>
            <div>
              <h2>遵守当地法律法规</h2>
              <p>使用前请确认你的行为符合所在地区法律法规与竞赛规则。本软件按“现状”提供，不提供任何明示或默示担保。</p>
            </div>
          </div>
        </div>

        <p className="disclaimer-license"><Scale/> 依据 <strong>{LICENSE}</strong> 许可发布 · 完整条款见程序随附 <code>LICENSE</code> 文件</p>

        <label className={`disclaimer-check${read ? ' checked' : ''}`}>
          <input type="checkbox" checked={read} aria-required="true" onChange={e => setRead(e.target.checked)}/>
          <span className="disclaimer-check-text">我已阅读并同意上述免责声明：<strong>仅将本软件用于 CTF 解题学习</strong>，并遵守当地法律法规。</span>
          <span className={`disclaimer-check-state${read ? ' on' : ''}`}>{read ? <><BadgeCheck/>已同意</> : <><Lock/>必选</>}</span>
        </label>

        <footer className="disclaimer-actions">
          <button className={`primary disclaimer-confirm${read ? ' ready' : ''}`} disabled={!read} onClick={onAccept}><ShieldCheck/>确认并进入</button>
          <div className={`disclaimer-hint${read ? ' ready' : ''}`} aria-live="polite">
            {read ? <><BadgeCheck/><span>已勾选同意，可以进入程序。</span></> : <><Lock/><span>请先勾选上方「我已阅读并同意」后再进入。</span></>}
          </div>
        </footer>
        <p className="disclaimer-bottom-note"><Lock/> 本页不可跳过 · 未勾选无法进入；如不同意，请关闭窗口退出程序。</p>

        <p className="disclaimer-foot">作者：{AUTHOR} · {ORG}</p>
      </article>
    </div>
  )
}
