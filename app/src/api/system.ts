import { callCmd } from './invoke'
import type { AppInfo, LogLevel, SystemStats, UpdateCheckResult } from './types'

export const getAppInfo = () => callCmd<AppInfo>('app_info')
export const getSystemStats = () => callCmd<SystemStats>('system_stats')
export const logFrontend = (level: LogLevel, msg: string) =>
  callCmd<void>('log_frontend', { level, msg })
export const openPath = (path: string) => callCmd<void>('open_path', { path })
export const checkForUpdate = () => callCmd<UpdateCheckResult>('update_check')
export const downloadAndInstallUpdate = () => callCmd<void>('update_download_and_install')
