import { h } from 'vue'
import { createDiscreteApi, NCollapse, NCollapseItem } from 'naive-ui'
import type { AppError } from './types'

const { notification, message } = createDiscreteApi(['notification', 'message'])

export class SmkError extends Error {
  readonly code: string
  readonly detail: string | null

  constructor(err: AppError) {
    super(err.message)
    this.name = 'SmkError'
    this.code = err.code
    this.detail = err.detail
  }
}

export function isAppError(val: unknown): val is AppError {
  if (typeof val !== 'object' || val === null) return false
  const rec = val as Record<string, unknown>
  return typeof rec.code === 'string' && typeof rec.message === 'string'
}

export function toAppError(e: unknown): AppError {
  if (e instanceof SmkError) {
    return { code: e.code, message: e.message, detail: e.detail }
  }
  if (isAppError(e)) {
    return {
      code: e.code,
      message: e.message,
      detail: typeof e.detail === 'string' ? e.detail : null,
    }
  }
  if (e instanceof Error) {
    return { code: 'INTERNAL', message: e.message || '操作失败', detail: e.stack ?? null }
  }
  if (typeof e === 'string') {
    try {
      const parsed: unknown = JSON.parse(e)
      if (isAppError(parsed)) return parsed
    } catch {
      // ignore parse failure
    }
    return { code: 'INTERNAL', message: e, detail: null }
  }
  return { code: 'INTERNAL', message: '未知错误', detail: String(e) }
}

export function notifyError(e: unknown): AppError {
  const err = toAppError(e)
  if (err.detail) {
    notification.error({
      title: `[${err.code}] ${err.message}`,
      duration: 6000,
      content: () =>
        h(NCollapse, null, {
          default: () =>
            h(
              NCollapseItem,
              { title: '查看技术详情', name: 'detail' },
              {
                default: () =>
                  h(
                    'pre',
                    {
                      style:
                        'margin:0;white-space:pre-wrap;word-break:break-all;font-size:12px;max-height:180px;overflow:auto;',
                    },
                    err.detail ?? '',
                  ),
              },
            ),
        }),
    })
  } else {
    message.error(`[${err.code}] ${err.message}`, { duration: 4500 })
  }
  return err
}

export function notifySuccess(msg: string): void {
  message.success(msg, { duration: 2500 })
}

export function notifyInfo(msg: string): void {
  message.info(msg, { duration: 3500 })
}
