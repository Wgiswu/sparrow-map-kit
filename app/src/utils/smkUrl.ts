import { platform } from '@tauri-apps/plugin-os'

let cachedBase: string | null = null

function getBase(): string {
  if (cachedBase !== null) {
    return cachedBase
  }
  try {
    const p = platform()
    cachedBase = ['windows', 'android'].includes(p) ? 'http://smk.localhost' : 'smk://localhost'
  } catch {
    cachedBase = 'http://smk.localhost'
  }
  return cachedBase
}

export const smkUrl = (path: string): string =>
  `${getBase()}${path.startsWith('/') ? '' : '/'}${path}`
