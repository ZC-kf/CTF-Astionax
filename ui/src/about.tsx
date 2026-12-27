import {useEffect, useRef, useState} from 'react'
import {
  BadgeCheck,
  CircleAlert,
  Code2,
  Download,
  ExternalLink,
  Heart,
  Info,
  LoaderCircle,
  RefreshCw,
  Scale,
  ShieldCheck,
  Sparkles,
  X,
} from 'lucide-react'
import brandLogo from './assets/ax-brand.png'
import thirdParty from './third-party.json'
import {APP_NAME, APP_VERSION, AUTHOR, GITHUB, LICENSE, ORG, REPO_SLUG, REPO_URL} from './legal'
import {checkForUpdates, downloadUpdate, installUpdate, openReleasePage} from './updater'
import type {UpdateCheck, UpdateDownload} from './updater'
import './about.css'

type Dependency = {eco: string; name: string; version: string; license: string; dev?: boolean}

const coreCitations: {
  index: string
  name: string
  author: string
  version: string
  license: string
  url: string
  role: string
  note: string
}[] = [
  {
    index: '[1]',
    name: '蜂群（ctf-agent）',
    author: 'Veria Labs, Inc.',
    version: '快照 @3366d56',
    license: 'MIT',
    url: 'https://github.com/VeriaLabs/ctf-agent',
    role: '多模型并行自主 CTF 解题蜂群：负责题目自主攻坚、并发调度与结果回传。',
    note: '本项目通过本机蜂群适配层调用，原程序及其扩展不随本仓库源码分发；版权归 Veria Labs, Inc. 所有，按 MIT 许可使用。',
  },
  {
    index: '[2]',
    name: 'CTF-BTFly 1.3.1',
    author: 'drulong',
    version: '1.3.1',
    license: 'AGPL-3.0',
    url: 'https://github.com/drulong/CTF-BTFly',
    role: '困难题单题解题工作台与守护进程：接收交接单并在隔离环境执行、回传结果。',
    note: '本项目通过本机交接目录与进程接口对接，不包含其源码或二进制；原项目版权归 drulong 及贡献者所有，按 AGPL-3.0 单独授权。',
  },
]

const highlights: {title: string; items: [string, string, string, string][]}[] = [
  {
    title: '桌面框架与界面',
    items: [
      ['Tauri', '2.11.6', 'Apache-2.0 OR MIT', '桌面应用框架与 WebView2 宿主'],
      ['React / React DOM', '19.3.1', 'MIT', '界面渲染'],
      ['@tauri-apps/api', '2.13.0', 'Apache-2.0 OR MIT', '前端与桌面壳通信'],
      ['lucide-react', '0.577.0', 'ISC', '界面图标'],
    ],
  },
  {
    title: '核心、数据与系统',
    items: [
      ['Rust / Cargo', '1.89+', 'MIT OR Apache-2.0', '后台、命令行与构建工具链'],
      ['SQLite（经 rusqlite）', 'rusqlite 0.32.1', 'MIT / 公有领域', '本地归档索引与数据库'],
      ['serde / serde_json', '1.0.230 / 1.0.157', 'MIT OR Apache-2.0', '数据序列化'],
      ['tokio', '1.54.2', 'MIT', '异步网络与定时任务'],
      ['sha2', '0.10.9', 'MIT OR Apache-2.0', 'SHA-256 摘要'],
      ['windows-sys', '0.61.2', 'MIT OR Apache-2.0', 'Windows 系统 API'],
      ['rust_xlsxwriter', '0.106.0', 'MIT OR Apache-2.0', 'Excel 表格导出'],
      ['base64', '0.22.1', 'MIT OR Apache-2.0', 'Base64 编解码'],
      ['chrono', '0.4.46', 'MIT OR Apache-2.0', '时间与日期处理'],
      ['png', '0.18.1', 'MIT OR Apache-2.0', 'PNG 图像处理'],
      ['getrandom', '0.4.4', 'MIT OR Apache-2.0', '安全随机数'],
    ],
  },
  {
    title: '前端构建与开发工具',
    items: [
      ['Vite', '7.3.8', 'MIT', '前端开发服务器与打包'],
      ['TypeScript', '5.9.3', 'Apache-2.0', '类型检查'],
      ['Node.js', '—', 'MIT', '前端构建运行时'],
      ['npm', '—', 'Artistic-2.0', '依赖管理'],
      ['@vitejs/plugin-react', '—', 'MIT', 'React 的 Vite 插件'],
    ],
  },
  {
    title: '可选外部组件（不随本软件分发）',
    items: [
      ['OBS Studio', '31+', 'GPL-2.0', '可选的本机录制底座'],
      ['FFmpeg', '—', 'GPL / LGPL（取决于本机构建）', '可选的旧版录制/媒体处理工具'],
      ['WebView2 Runtime', '—', 'Microsoft 专有系统组件', 'Windows 上承载界面的运行时'],
    ],
  },
]

function errorText(e: unknown): string {
  if (typeof e === 'string') return e
  if (e instanceof Error) return e.message
  try {
    return JSON.stringify(e)
  } catch {
    return String(e)
  }
}

function prettyBytes(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return '未知大小'
  if (n < 1024) return `${n} B`
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`
  return `${(n / 1024 / 1024).toFixed(2)} MiB`
}

function prettyDate(v: string | null | undefined): string {
  if (!v) return ''
  const d = new Date(v)
  return Number.isNaN(d.getTime()) ? v : d.toLocaleDateString('zh-CN')
}

export function AboutPage({onClose}: {onClose: () => void}) {
  const packages = (thirdParty as {packages: Dependency[]}).packages
  const cargo = packages.filter(p => p.eco === 'cargo')
  const npm = packages.filter(p => p.eco === 'npm')

  const mounted = useRef(true)
  const [checking, setChecking] = useState(false)
  const [check, setCheck] = useState<UpdateCheck | null>(null)
  const [checkError, setCheckError] = useState('')
  const [downloading, setDownloading] = useState(false)
  const [downloaded, setDownloaded] = useState<UpdateDownload | null>(null)
  const [downloadError, setDownloadError] = useState('')
  const [installing, setInstalling] = useState(false)
  const [actionNote, setActionNote] = useState('')

  async function runCheck() {
    setChecking(true)
    setCheckError('')
    setDownloadError('')
    setDownloaded(null)
    setActionNote('')
    try {
      const result = await checkForUpdates(APP_VERSION)
      if (!mounted.current) return
      setCheck(result)
    } catch (e) {
      if (!mounted.current) return
      setCheck(null)
      setCheckError(errorText(e))
    } finally {
      if (mounted.current) setChecking(false)
    }
  }

  useEffect(() => {
    mounted.current = true
    void runCheck()
    return () => {
      mounted.current = false
    }
    // 打开关于页时自动检查一次更新；runCheck 只读取 APP_VERSION，不需要重建。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  async function doDownload() {
    const asset = check?.recommended
    if (!asset || !check?.latest) return
    setDownloading(true)
    setDownloadError('')
    setDownloaded(null)
    setActionNote('')
    try {
      const result = await downloadUpdate(asset, check.latest)
      if (mounted.current) setDownloaded(result)
    } catch (e) {
      if (mounted.current) setDownloadError(errorText(e))
    } finally {
      if (mounted.current) setDownloading(false)
    }
  }

  async function doInstall() {
    if (!downloaded) return
    setInstalling(true)
    setActionNote('')
    try {
      const result = await installUpdate(downloaded.path)
      if (!mounted.current) return
      if (result.kind === 'archive') {
        setActionNote('已打开更新包所在文件夹：请解压并覆盖当前程序目录，然后重新启动程序。')
      } else {
        setActionNote('安装程序已启动，本程序即将退出；请按安装向导完成更新后重新打开。')
      }
    } catch (e) {
      if (mounted.current) setActionNote('启动更新失败：' + errorText(e))
    } finally {
      if (mounted.current) setInstalling(false)
    }
  }

  async function doOpenRelease() {
    if (!check?.html_url) return
    try {
      await openReleasePage(check.html_url)
    } catch (e) {
      setActionNote('打开发布页失败：' + errorText(e))
    }
  }

  const state = check?.state ?? ''
  const latest = check?.latest ?? ''
  const recommended = check?.recommended ?? null
  const badge = checking
    ? '检查中'
    : checkError
      ? '检查失败'
      : state === 'update_available'
        ? '发现新版本'
        : state === 'latest'
          ? '已是最新'
          : state === 'no_release'
            ? '暂无发布'
            : '待检查'
  const badgeTone = checking
    ? 'checking'
    : checkError
      ? 'error'
      : state === 'update_available'
        ? 'available'
        : state === 'latest'
          ? 'latest'
          : 'muted'

  return (
    <div className="about-screen" role="dialog" aria-modal="true" aria-label={`关于 ${APP_NAME}`}>
      <header className="about-top">
        <div className="about-top-brand">
          <img src={brandLogo} alt="AX"/>
          <span>{APP_NAME}</span>
        </div>
        <button className="plain" onClick={onClose}><X/> 返回</button>
      </header>

      <main className="about-main">
        <section className="about-hero">
          <img className="about-logo" src={brandLogo} alt="Astionax 星冽 AX"/>
          <div>
            <p className="about-eyebrow">{ORG}</p>
            <h1>{APP_NAME}</h1>
            <p className="about-tagline">本地 CTF 比赛档案、协作与解题工作台</p>
            <div className="about-chips">
              <span>版本 {APP_VERSION}</span>
              <span>{LICENSE}</span>
              <span>Windows x64</span>
            </div>
          </div>
        </section>

        <div className="about-grid">
          <section className="about-card">
            <p className="about-label">作者 · AUTHOR</p>
            <h2>{AUTHOR}</h2>
            <p className="about-org">{ORG}</p>
            <p className="about-github"><Code2/> GitHub：<code>@{GITHUB}</code></p>
            <p className="about-repo"><ExternalLink/> 项目仓库：<code>{REPO_SLUG}</code></p>
          </section>
          <section className="about-card">
            <p className="about-label">开源许可证 · LICENSE</p>
            <h2 className="about-license-title"><Scale/> {LICENSE}</h2>
            <p>本程序是自由软件：你可以依据自由软件基金会发布的 GNU General Public License 第 3 版或任何更高版本的条款使用、研究、修改和再分发。</p>
            <p className="about-muted">完整条款见程序随附的 <code>LICENSE</code> 文件。本程序不提供任何担保。</p>
          </section>
        </div>

        <section className="about-card about-citations">
          <div className="about-sect-head">
            <div>
              <p className="about-label">核心协作组件 · SPECIAL CREDITS</p>
              <h2><Heart/> 蜂群与 BTFLy 致谢及引用</h2>
            </div>
            <span className="about-credit-tag">核心能力来源</span>
          </div>
          <p className="about-muted">本项目的蜂群协同解题与困难题交接能力，建立在这两个独立组件的工作之上，谨向作者与贡献者致谢：</p>
          <div className="about-credits">
            {coreCitations.map(c => (
              <article className="about-credit" key={c.index}>
                <div className="about-credit-head">
                  <span className="about-credit-index">{c.index}</span>
                  <div>
                    <h3>{c.name}</h3>
                    <p className="about-credit-by">{c.author} · {c.version}</p>
                  </div>
                  <span className="about-credit-license">{c.license}</span>
                </div>
                <p className="about-credit-role">{c.role}</p>
                <p className="about-credit-note">{c.note}</p>
                <p className="about-credit-url"><ExternalLink/> <code>{c.url}</code></p>
              </article>
            ))}
          </div>
          <div className="about-cite-format">
            <span>引用格式</span>
            <code>[1] Veria Labs. ctf-agent（蜂群）[CP/OL]. MIT License. https://github.com/VeriaLabs/ctf-agent</code>
            <code>[2] drulong. CTF-BTFly 1.3.1 [CP/OL]. AGPL-3.0. https://github.com/drulong/CTF-BTFly</code>
          </div>
          <p className="about-muted about-notice-note">蜂群与 BTFLy 为独立外部组件，不随本仓库分发，也不计入下方 <code>third-party.json</code> 锁文件依赖清单；其版权归各自作者所有。</p>
        </section>

        <section className="about-card about-updater" aria-label="版本与更新">
          <div className="about-sect-head">
            <div>
              <p className="about-label">版本与更新 · UPDATE</p>
              <h2><RefreshCw/> 检查更新</h2>
            </div>
            <span className={`about-update-badge ${badgeTone}`}>{badge}</span>
          </div>
          <div className="about-update-meta">
            <div><span>当前版本</span><code>v{APP_VERSION}</code></div>
            <div><span>更新通道</span><code>GitHub Releases · {REPO_SLUG}</code></div>
          </div>
          <div className="about-update-actions">
            <button className="primary" onClick={() => void runCheck()} disabled={checking || downloading || installing}>
              {checking ? <LoaderCircle className="about-spin"/> : <RefreshCw/>}
              {checking ? '正在检查更新…' : '检查更新'}
            </button>
            {check?.html_url && (
              <button className="plain" onClick={() => void doOpenRelease()} disabled={checking || downloading || installing}>
                <ExternalLink/> 打开发布页
              </button>
            )}
          </div>
          <div className="about-update-status" aria-live="polite">
            {checking && !check && <p className="about-update-note"><LoaderCircle className="about-spin"/> 正在通过 GitHub Releases 接口检查新版本…</p>}
            {checkError && (
              <p className="about-update-error" role="alert">
                <CircleAlert/> 检查更新失败：{checkError}
                <button className="plain about-inline-btn" onClick={() => void runCheck()}>重试</button>
              </p>
            )}
            {check && state === 'latest' && (
              <p className="about-update-ok"><BadgeCheck/> 当前已是最新版本（v{check.latest || APP_VERSION}）。</p>
            )}
            {check && state === 'no_release' && (
              <p className="about-update-note"><Info/> GitHub 仓库暂未发布 Release；发布首个版本后，打开本页面会自动检查并提示更新。</p>
            )}
            {check && state === 'update_available' && (
              <div className="about-update-available">
                <p className="about-update-title"><Sparkles/> 发现新版本 <strong>v{latest}</strong>{check.name && check.name !== check.tag ? ` · ${check.name}` : ''}</p>
                <p className="about-update-sub">
                  当前 v{APP_VERSION} → 最新 v{latest}
                  {check.published_at ? ` · 发布于 ${prettyDate(check.published_at)}` : ''}
                </p>
                {check.notes && (
                  <details className="about-update-notes">
                    <summary>查看更新说明</summary>
                    <pre>{check.notes.length > 4000 ? check.notes.slice(0, 4000) + '\n…' : check.notes}</pre>
                  </details>
                )}
                {recommended ? (
                  <>
                    <div className="about-update-asset">
                      <div>
                        <strong>{recommended.name}</strong>
                        <span>{prettyBytes(recommended.size)} · {recommended.checksum_url ? '附带 SHA-256 校验文件' : '未附带 SHA-256 校验文件'}</span>
                      </div>
                      {!downloaded && (
                        <button className="primary" onClick={() => void doDownload()} disabled={downloading || installing}>
                          {downloading ? <LoaderCircle className="about-spin"/> : <Download/>}
                          {downloading ? '正在下载更新包…' : '下载并安装更新'}
                        </button>
                      )}
                    </div>
                    {downloading && <p className="about-update-note">正在下载更新包并准备校验，请保持网络连接…</p>}
                    {downloadError && <p className="about-update-error" role="alert"><CircleAlert/> 下载更新失败：{downloadError}</p>}
                    {downloaded && (
                      <div className="about-update-downloaded">
                        <p className="about-update-ok"><BadgeCheck/> 已下载：{downloaded.name}（{prettyBytes(downloaded.bytes)}）</p>
                        {downloaded.verified ? (
                          <p className="about-update-ok">SHA-256 校验通过，更新包完整可信。</p>
                        ) : (
                          <p className="about-update-warn"><CircleAlert/> 发布方未提供 SHA-256 校验文件，已禁止自动安装；请打开发布页手动核对下载。</p>
                        )}
                        <code className="about-update-sha">SHA-256 {downloaded.sha256}</code>
                        {downloaded.verified && (
                          <button className="primary" onClick={() => void doInstall()} disabled={installing}>
                            {installing ? <LoaderCircle className="about-spin"/> : <Download/>}
                            {installing ? '正在启动更新…' : (downloaded.name.toLowerCase().endsWith('.exe') ? '运行安装包并退出' : '打开更新包所在文件夹')}
                          </button>
                        )}
                      </div>
                    )}
                  </>
                ) : (
                  <p className="about-update-note"><Info/> 该 Release 未提供 Windows 更新包，请点击「打开发布页」手动下载。</p>
                )}
                {actionNote && <p className="about-update-note">{actionNote}</p>}
              </div>
            )}
            {check && state !== 'latest' && state !== 'no_release' && state !== 'update_available' && (
              <p className="about-update-error"><CircleAlert/> 更新服务返回了未知状态：{state || '空'}</p>
            )}
            {!checking && !check && !checkError && actionNote && <p className="about-update-note">{actionNote}</p>}
          </div>
          <p className="about-muted about-updater-foot">打开本页会自动检查更新；更新包仅从本项目 GitHub Releases 下载，并在安装前校验 SHA-256。更新源：<code>{REPO_URL}</code></p>
        </section>

        <section className="about-card about-attribution">
          <h2><Heart/> 署名要求</h2>
          <p><strong>任何使用、修改、分发本程序或其衍生作品的行为，都必须在程序界面、文档或发行物的显眼位置标注原作者信息：{AUTHOR} · {ORG}，并保留 {LICENSE} 许可声明。</strong></p>
          <p className="about-muted">不得移除、遮挡或隐去本「关于」页面、启动确认页及随附 <code>NOTICE.md</code> 中的署名与许可信息；修改版本还应标注修改内容与日期。</p>
        </section>

        <section className="about-card">
          <h2><ShieldCheck/> 使用声明</h2>
          <p>本软件仅用于 CTF 竞赛解题学习与网络安全技术学习交流。使用者应自行遵守所在地区法律法规及竞赛规则；因使用、误用或滥用本软件产生的任何后果，由使用者自行承担，作者不承担责任。</p>
        </section>

        <section className="about-card">
          <h2><ExternalLink/> 开源项目致谢</h2>
          <p className="about-muted">除上述核心协作组件外，{APP_NAME} 的实现还离不开以下开源项目与社区工作，感谢每一位维护者与贡献者。</p>
          <div className="about-groups">
            {highlights.map(group => (
              <div className="about-group" key={group.title}>
                <h3>{group.title}</h3>
                <ul>
                  {group.items.map(([name, version, license, role]) => (
                    <li key={name}>
                      <span className="about-dep-name">{name}</span>
                      <span className="about-dep-meta">{version} · {license}</span>
                      <span className="about-dep-role">{role}</span>
                    </li>
                  ))}
                </ul>
              </div>
            ))}
          </div>
          <p className="about-muted about-notice-note">完整许可证文本与组件清单见随附 <code>THIRD-PARTY-NOTICES.md</code> / <code>THIRD-PARTY.txt</code>。</p>
        </section>

        <section className="about-card">
          <h2>第三方组件完整清单</h2>
          <p className="about-muted">共 {packages.length} 项：Cargo {cargo.length} 项（含构建期依赖）、npm {npm.length} 项（含构建期依赖）。下表由锁定文件生成，仅列组件名称、版本与许可证标识。</p>
          <details className="about-deps">
            <summary>展开完整清单（{packages.length} 项）</summary>
            <div className="about-deps-scroll">
              <table>
                <thead><tr><th>组件</th><th>版本</th><th>许可证</th><th>来源</th></tr></thead>
                <tbody>
                  {packages.map((p, i) => (
                    <tr key={`${p.eco}-${p.name}-${p.version}-${i}`}>
                      <td>{p.name}</td>
                      <td>{p.version}</td>
                      <td>{p.license}</td>
                      <td>{p.eco === 'cargo' ? 'Cargo' : (p.dev ? 'npm · 构建' : 'npm')}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </details>
        </section>

        <footer className="about-footer">
          <p>Copyright (C) 2026 {AUTHOR} · {ORG}</p>
          <p>{APP_NAME} 依据 {LICENSE} 开源；仅用于 CTF 解题学习，请遵守当地法律法规。</p>
        </footer>
      </main>
    </div>
  )
}
