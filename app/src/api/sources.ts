import { callCmd } from './invoke'
import type { SourceInfo, SourceTestResult } from './types'

export const listSources = () => callCmd<SourceInfo[]>('sources_list')
export const getSourceToml = (id: string) => callCmd<string>('source_get_toml', { id })
export const upsertSource = (toml: string) => callCmd<SourceInfo>('source_upsert', { toml })
export const deleteSource = (id: string) => callCmd<void>('source_delete', { id })
export const setSourceEnabled = (id: string, enabled: boolean) =>
  callCmd<void>('source_set_enabled', { id, enabled })
export const setSourceFavorite = (id: string, favorite: boolean) =>
  callCmd<void>('source_set_favorite', { id, favorite })
export const testSource = (id: string, z: number, x: number, y: number) =>
  callCmd<SourceTestResult>('source_test', { id, z, x, y })
