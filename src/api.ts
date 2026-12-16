// src/api.ts
// Camada fina sobre `invoke()`. Todo acesso ao backend passa por aqui, para os nomes dos
// comandos e os tipos ficarem num lugar só.

import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

import type {
  AppConfig,
  LogEvent,
  ModelInfo,
  Opened,
  ProviderEvent,
  ProviderKind,
  ProviderKindInfo,
  ProviderProfile,
  ProviderStatus,
  ProgressEvent,
  SubLocError,
  SubtitleInfo,
  TranslationSummary,
  WaitingEvent,
} from './types';

export const EVENTS = {
  log: 'subloc://log',
  progress: 'subloc://progress',
  waiting: 'subloc://waiting',
  dailyLimit: 'subloc://daily-limit',
  finished: 'subloc://finished',
  provider: 'subloc://provider',
} as const;

export const loadConfig = (): Promise<AppConfig> => invoke('load_config');

export const saveConfig = (config: AppConfig): Promise<AppConfig> => invoke('save_config', { config });

export const configDir = (): Promise<string> => invoke('config_dir');

export const listProviderModels = (kind: ProviderKind, apiKey: string, baseUrl?: string): Promise<ModelInfo[]> =>
  invoke('list_provider_models', { kind, apiKey, baseUrl: baseUrl ?? null });

export const listProviderKinds = (): Promise<ProviderKindInfo[]> => invoke('list_provider_kinds');

export const loadProviders = (): Promise<ProviderStatus[]> => invoke('load_providers');

export const saveProviders = (profiles: ProviderProfile[]): Promise<ProviderStatus[]> =>
  invoke('save_providers', { profiles });

export const resetProviderUsage = (profileId: string): Promise<ProviderStatus[]> =>
  invoke('reset_provider_usage', { profileId });

/** Abre uma legenda ou um compactado (.zip/.rar/.7z) com legendas dentro. */
export const openSubtitle = (path: string): Promise<Opened> => invoke('open_subtitle', { path });

/** Abre uma das legendas já extraídas de um compactado. */
export const openArchiveEntry = (archive: string, path: string): Promise<SubtitleInfo> =>
  invoke('open_archive_entry', { archive, path });

/** Relê os dados de uma legenda já aberta, preservando a origem compactada. */
export const reopen = (info: SubtitleInfo): Promise<SubtitleInfo> =>
  info.sourceArchive
    ? openArchiveEntry(info.sourceArchive, info.path)
    : openSubtitle(info.path).then((aberto) => aberto as { kind: 'subtitle' } & SubtitleInfo);

export const discardCheckpoint = (path: string): Promise<void> =>
  invoke('discard_checkpoint', { path });

export const translateSubtitle = (
  path: string,
  resume: boolean,
  outputPath?: string,
): Promise<TranslationSummary> =>
  invoke('translate_subtitle', { path, resume, outputPath: outputPath ?? null });

export const cancelTranslation = (): Promise<void> => invoke('cancel_translation');

export const revealFile = (path: string): Promise<void> => invoke('reveal_file', { path });

/** Todo erro vindo do backend chega nesta forma; qualquer outra coisa é bug do frontend. */
export function asSubLocError(error: unknown): SubLocError {
  if (typeof error === 'object' && error !== null && 'message' in error && 'code' in error) {
    return error as SubLocError;
  }
  return { code: 'other', message: String(error) };
}

type Handlers = {
  onLog: (event: LogEvent) => void;
  onProgress: (event: ProgressEvent) => void;
  onWaiting: (event: WaitingEvent) => void;
  onDailyLimit: (event: LogEvent) => void;
  onFinished: (summary: TranslationSummary) => void;
  onProvider: (event: ProviderEvent) => void;
};

/**
 * Assina os eventos de progresso do backend de uma vez só e devolve a função que
 * cancela todas as assinaturas.
 */
export async function subscribe(handlers: Handlers): Promise<UnlistenFn> {
  const unlisteners = await Promise.all([
    listen<LogEvent>(EVENTS.log, (e) => handlers.onLog(e.payload)),
    listen<ProgressEvent>(EVENTS.progress, (e) => handlers.onProgress(e.payload)),
    listen<WaitingEvent>(EVENTS.waiting, (e) => handlers.onWaiting(e.payload)),
    listen<LogEvent>(EVENTS.dailyLimit, (e) => handlers.onDailyLimit(e.payload)),
    listen<TranslationSummary>(EVENTS.finished, (e) => handlers.onFinished(e.payload)),
    listen<ProviderEvent>(EVENTS.provider, (e) => handlers.onProvider(e.payload)),
  ]);
  return () => unlisteners.forEach((off) => off());
}
