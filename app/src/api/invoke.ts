import { invoke } from '@tauri-apps/api/core'
import { SmkError, toAppError } from './error'

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

export async function callCmd<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauriRuntime()) {
    throw new SmkError({
      code: 'UNSUPPORTED',
      message: '当前为浏览器纯前端预览，请在 SparrowMapKit 桌面窗口中操作',
      detail: `command=${cmd}`,
    })
  }
  try {
    return await invoke<T>(cmd, args)
  } catch (e: unknown) {
    throw new SmkError(toAppError(e))
  }
}
