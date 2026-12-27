import {invoke, isTauri} from '@tauri-apps/api/core'

export type UpdateAsset = {
  name: string
  size: number
  download_url: string
  checksum_url?: string | null
}

export type UpdateCheck = {
  ok: boolean
  state: 'latest' | 'update_available' | 'no_release' | 'error' | string
  current?: string
  latest?: string | null
  tag?: string | null
  name?: string | null
  notes?: string | null
  html_url?: string | null
  published_at?: string | null
  message?: string | null
  error?: string | null
  checked_ms?: number
  assets?: UpdateAsset[]
  recommended?: UpdateAsset | null
}

export type UpdateDownload = {
  ok: boolean
  path: string
  name: string
  version: string
  bytes: number
  sha256: string
  verified: boolean
  downloaded_ms?: number
}

export type UpdateInstall = {
  ok: boolean
  kind: 'installer' | 'archive'
  launched: boolean
  path?: string
  folder?: string
}

function ensureDesktop() {
  if (!isTauri()) throw new Error('请在 Windows 桌面版中检查更新')
}

export async function checkForUpdates(current: string): Promise<UpdateCheck> {
  ensureDesktop()
  const result = await invoke<UpdateCheck>('update_check', {current})
  if (!result || typeof result !== 'object' || typeof result.state !== 'string') {
    throw new Error('更新服务返回了无法识别的结果')
  }
  return result
}

export async function downloadUpdate(asset: UpdateAsset, version: string): Promise<UpdateDownload> {
  ensureDesktop()
  return invoke<UpdateDownload>('update_download', {
    url: asset.download_url,
    name: asset.name,
    version,
    checksumUrl: asset.checksum_url ?? null,
  })
}

export async function installUpdate(path: string): Promise<UpdateInstall> {
  ensureDesktop()
  return invoke<UpdateInstall>('update_install', {path})
}

export async function openReleasePage(url: string): Promise<void> {
  ensureDesktop()
  await invoke('update_open_release', {url})
}
