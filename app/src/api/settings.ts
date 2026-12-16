import { callCmd } from './invoke'
import type { CredentialStatus, ProxyTestResult, Settings } from './types'

export const getSettings = () => callCmd<Settings>('settings_get')
export const setSettings = (patch: Record<string, unknown>) =>
  callCmd<Settings>('settings_set', { patch })
export const setWorkspace = (dir: string) => callCmd<void>('workspace_set', { dir })

export const setCredential = (name: string, secret: string) =>
  callCmd<void>('credential_set', { name, secret })
export const getCredentialStatus = () => callCmd<CredentialStatus[]>('credential_status')
export const deleteCredential = (name: string) => callCmd<void>('credential_delete', { name })

export const testProxy = (url?: string) => callCmd<ProxyTestResult>('proxy_test', { url })
