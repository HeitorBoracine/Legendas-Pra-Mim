// src/types.ts
// Contratos trocados com o backend Rust. Os nomes batem com o `#[serde(rename_all =
// "camelCase")]` de cada struct do lado de lá — se um mudar, o outro precisa mudar junto.

export interface AppConfig {
  apiKey: string;
  model: string;
  batchSize: number;
  maxTokensPerBatch: number;
  delayMs: number;
  maxRetries: number;
  useGlossary: boolean;
  writeBom: boolean;
  outputSuffix: string;
  sourceLangHint: string;
}

export interface SubtitleInfo {
  path: string;
  fileName: string;
  /** Compactado de onde a legenda foi extraída, quando foi o caso. */
  sourceArchive: string | null;
  format: string;
  encoding: string;
  totalEvents: number;
  translatableEvents: number;
  suggestedOutput: string;
  /** Falas já traduzidas num progresso salvo, ou `null` se não houver checkpoint. */
  checkpointEvents: number | null;
  checkpointUpdatedAt: string | null;
}

/** Uma das legendas encontradas dentro de um compactado. */
export interface ArchiveChoice {
  path: string;
  name: string;
}

/**
 * O que veio ao abrir um arquivo: já é uma legenda, ou é um compactado com várias
 * legendas dentro e o usuário precisa dizer qual serve.
 */
export type Opened =
  | ({ kind: 'subtitle' } & SubtitleInfo)
  | { kind: 'choice'; archive: string; entries: ArchiveChoice[] };

export interface TranslationSummary {
  outputPath: string;
  totalEvents: number;
  translated: number;
  skipped: number;
  failed: number;
  lostTags: number;
  elapsedSecs: number;
}

export interface ModelInfo {
  name: string;
  displayName: string;
  /** O app recomenda este modelo para traduzir legenda. */
  recommended: boolean;
}

export type ProviderKind = 'gemini' | 'groq' | 'openRouter' | 'openCodeZen' | 'lmStudio';

/** Um serviço que o app sabe usar, com onde pegar a chave e o que esperar de cota. */
export interface ProviderKindInfo {
  kind: ProviderKind;
  label: string;
  consoleUrl: string;
  quotaHint: string;
}

/** Um provedor configurado pelo usuário. A ordem da lista é a ordem de preferência. */
export interface ProviderProfile {
  id: string;
  kind: ProviderKind;
  apiKey: string;
  model: string;
  enabled: boolean;
  /** URL base customizada — usada pelo LM Studio para apontar para o servidor local. */
  baseUrl?: string;
}

/** Quanto de cota já foi gasto deste provedor hoje. */
export interface ProfileUsage {
  requests: number;
  limit: number | null;
  remaining: number | null;
  /** O provedor inteiro acabou hoje: não sobrou modelo nenhum com cota. */
  exhausted: boolean;
  /** Modelos deste provedor que já esgotaram hoje (Groq e Gemini contam cota por modelo). */
  exhaustedModels: string[];
}

export type ProviderStatus = ProviderProfile & { usage: ProfileUsage };

/** Verifica se um provedor está pronto para uso (habilitado, com modelo escolhido e com chave se requerida). */
export function isProviderReady(p: { kind: ProviderKind; enabled: boolean; model: string; apiKey?: string }): boolean {
  if (!p.enabled || !p.model.trim()) {
    return false;
  }
  if (p.kind === 'lmStudio') {
    return true;
  }
  return Boolean(p.apiKey && p.apiKey.trim());
}

/** Estado do provedor em uso, emitido durante a tradução. */
export interface ProviderEvent {
  label: string;
  requests: number;
  remaining: number | null;
  limit: number | null;
  exhausted: boolean;
}

/** Formato do erro devolvido por qualquer comando do backend. */
export interface SubLocError {
  code: string;
  message: string;
}

export type LogLevel = 'info' | 'warn' | 'error' | 'success';

export interface LogEvent {
  level: LogLevel;
  message: string;
}

export interface ProgressEvent {
  stage: string;
  done: number;
  total: number;
  batchesDone: number;
  batchesTotal: number;
}

export interface WaitingEvent {
  secondsLeft: number;
  reason: string;
}

/** Uma linha do painel de log, já com hora e id para a lista do React. */
export interface LogLine extends LogEvent {
  id: number;
  time: string;
}
