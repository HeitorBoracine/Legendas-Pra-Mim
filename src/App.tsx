// src/App.tsx
// Tela principal. Toda a lógica pesada está no Rust; aqui só há o estado da interface e
// a escuta dos eventos de progresso emitidos pelo backend.

import { useCallback, useEffect, useRef, useState } from 'react';

import {
  asSubLocError,
  cancelTranslation,
  discardCheckpoint,
  loadConfig,
  loadProviders,
  openArchiveEntry,
  openSubtitle,
  reopen,
  revealFile,
  saveConfig,
  subscribe,
  translateSubtitle,
} from './api';
import { ArchivePicker } from './components/ArchivePicker';
import { DropZone } from './components/DropZone';
import { LogPanel } from './components/LogPanel';
import { ProgressBar } from './components/ProgressBar';
import { ProvidersPanel } from './components/ProvidersPanel';
import { QuotaBar } from './components/QuotaBar';
import { SettingsPanel } from './components/SettingsPanel';
import { TitleBar } from './components/TitleBar';
import {
  type AppConfig,
  type ArchiveChoice,
  isProviderReady,
  type LogEvent,
  type LogLine,
  type ProgressEvent,
  type ProviderEvent,
  type ProviderStatus,
  type SubtitleInfo,
  type TranslationSummary,
  type WaitingEvent,
} from './types';
import './styles/app.css';

/** Quantas linhas de log guardar. Um filme longo gera muitas — segurar todas só consome memória. */
const MAX_LOG = 500;

export default function App() {
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [info, setInfo] = useState<SubtitleInfo | null>(null);
  const [progress, setProgress] = useState<ProgressEvent | null>(null);
  const [waiting, setWaiting] = useState<WaitingEvent | null>(null);
  const [summary, setSummary] = useState<TranslationSummary | null>(null);
  const [erro, setErro] = useState<string | null>(null);
  const [traduzindo, setTraduzindo] = useState(false);
  const [mostrarConfig, setMostrarConfig] = useState(false);
  const [linhas, setLinhas] = useState<LogLine[]>([]);
  const [escolha, setEscolha] = useState<{ archive: string; entries: ArchiveChoice[] } | null>(null);
  const [mostrarProvedores, setMostrarProvedores] = useState(false);
  const [provedores, setProvedores] = useState<ProviderStatus[]>([]);
  const [provedorAtivo, setProvedorAtivo] = useState<ProviderEvent | null>(null);
  const [decorrido, setDecorrido] = useState(0);

  const proximoId = useRef(0);

  const registrar = useCallback((evento: LogEvent) => {
    const linha: LogLine = {
      ...evento,
      id: (proximoId.current += 1),
      time: new Date().toLocaleTimeString('pt-BR', { hour12: false }),
    };
    setLinhas((atuais) => [...atuais, linha].slice(-MAX_LOG));
  }, []);

  const mostrar = useCallback(
    (carregado: SubtitleInfo) => {
      setInfo(carregado);
      const origem = carregado.sourceArchive ? ' (de dentro do compactado)' : '';
      registrar({
        level: 'info',
        message: `${carregado.fileName}${origem}: ${carregado.format}, ${carregado.totalEvents} falas (${carregado.encoding}).`,
      });
    },
    [registrar],
  );

  useEffect(() => {
    loadConfig()
      .then(setConfig)
      .catch((e) => setErro(asSubLocError(e).message));
    loadProviders().then(setProvedores).catch(() => undefined);
  }, []);

  // Cronômetro: conta desde o clique em Traduzir, para o usuário saber há quanto tempo
  // está rodando sem precisar olhar o relógio.
  useEffect(() => {
    if (!traduzindo) {
      return;
    }
    const inicio = Date.now();
    setDecorrido(0);
    const id = window.setInterval(() => setDecorrido(Math.floor((Date.now() - inicio) / 1000)), 1000);
    return () => window.clearInterval(id);
  }, [traduzindo]);

  useEffect(() => {
    const promessa = subscribe({
      onLog: registrar,
      onProgress: (evento) => {
        setProgress(evento);
        setWaiting(null);
      },
      onWaiting: (evento) => setWaiting(evento.secondsLeft > 0 ? evento : null),
      onDailyLimit: (evento) => {
        registrar({ level: 'warn', message: evento.message });
        setErro(evento.message);
      },
      onFinished: (resultado) => {
        setSummary(resultado);
        setWaiting(null);
      },
      onProvider: setProvedorAtivo,
    });
    return () => {
      promessa.then((off) => off());
    };
  }, [registrar]);

  // `useCallback` aqui não é otimização: o `DropZone` usa esta função como dependência do
  // efeito que registra o listener de arrastar-e-soltar. Recriada a cada render, ela fazia
  // o listener ser cancelado e registrado de novo em todo render — e durante uma tradução
  // são centenas deles, um por linha de log.
  const abrir = useCallback(
    async (path: string) => {
      setErro(null);
      setSummary(null);
      setProgress(null);
      try {
        const aberto = await openSubtitle(path);
        if (aberto.kind === 'choice') {
          // Pacote com mais de uma legenda: só o usuário sabe qual episódio ou qual
          // versão de sincronia ele quer.
          setInfo(null);
          setEscolha({ archive: aberto.archive, entries: aberto.entries });
          return;
        }
        mostrar(aberto);
      } catch (e) {
        setInfo(null);
        setErro(asSubLocError(e).message);
      }
    },
    [mostrar],
  );

  async function escolherDoCompactado(entry: ArchiveChoice) {
    if (!escolha) {
      return;
    }
    try {
      mostrar(await openArchiveEntry(escolha.archive, entry.path));
      setEscolha(null);
    } catch (e) {
      setErro(asSubLocError(e).message);
    }
  }

  async function traduzir(resume: boolean) {
    if (!info) {
      return;
    }
    if (!provedores.some(isProviderReady)) {
      setErro('Configure ao menos um provedor de IA antes de traduzir.');
      setMostrarProvedores(true);
      return;
    }

    setErro(null);
    setSummary(null);
    setTraduzindo(true);
    setProgress({ stage: 'iniciando', done: 0, total: info.translatableEvents, batchesDone: 0, batchesTotal: 0 });

    try {
      await translateSubtitle(info.path, resume, info.suggestedOutput);
      // O checkpoint some quando a tradução termina: recarrega o cartão para refletir isso.
      setInfo(await reopen(info));
    } catch (e) {
      const falha = asSubLocError(e);
      if (falha.code !== 'daily_limit') {
        registrar({ level: falha.code === 'cancelled' ? 'warn' : 'error', message: falha.message });
        setErro(falha.message);
      }
      // Cancelamento e limite diário deixam progresso salvo — mostrar isso no cartão.
      try {
        setInfo(await reopen(info));
      } catch {
        /* o arquivo pode ter sumido do disco; o erro principal já está na tela */
      }
    } finally {
      setTraduzindo(false);
      setWaiting(null);
      loadProviders().then(setProvedores).catch(() => undefined);
    }
  }

  async function descartarProgresso() {
    if (!info) {
      return;
    }
    await discardCheckpoint(info.path);
    setInfo(await reopen(info));
    registrar({ level: 'info', message: 'Progresso salvo descartado.' });
  }

  async function salvarConfig(novo: AppConfig) {
    setConfig(await saveConfig(novo));
    registrar({ level: 'success', message: 'Configurações salvas.' });
  }

  const temCheckpoint = (info?.checkpointEvents ?? 0) > 0;

  return (
    <div className="app">
      <TitleBar />

      <main className="app__body">
        <DropZone
          info={info}
          busy={traduzindo}
          onPick={abrir}
          onClear={() => {
            setInfo(null);
            setEscolha(null);
            setProgress(null);
            setSummary(null);
            setErro(null);
          }}
        />

        {temCheckpoint && !traduzindo && (
          <div className="notice notice--info">
            <span>
              Há progresso salvo deste arquivo: {info?.checkpointEvents} falas já traduzidas.
            </span>
            <span className="notice__spacer" />
            <button className="button button--small button--ghost" onClick={descartarProgresso}>
              Descartar
            </button>
          </div>
        )}

        {erro && (
          <div className="notice notice--error">
            <span>{erro}</span>
          </div>
        )}

        {summary && (
          <div className="notice notice--success">
            <span>
              Pronto em {summary.elapsedSecs}s — {summary.translated} falas traduzidas
              {summary.failed > 0 ? `, ${summary.failed} mantidas no original` : ''}.
            </span>
            <span className="notice__spacer" />
            <button className="button button--small" onClick={() => revealFile(summary.outputPath)}>
              Abrir pasta
            </button>
          </div>
        )}

        <div className="actions">
          <button
            className="button button--primary"
            onClick={() => traduzir(temCheckpoint)}
            disabled={!info || traduzindo}
          >
            {temCheckpoint ? 'Continuar tradução' : 'Traduzir'}
          </button>

          {temCheckpoint && !traduzindo && (
            <button className="button" onClick={() => traduzir(false)} disabled={!info}>
              Recomeçar do zero
            </button>
          )}

          <button className="button button--danger" onClick={cancelTranslation} disabled={!traduzindo}>
            Cancelar
          </button>

          <span className="actions__spacer" />

          <button className="button" onClick={() => setMostrarProvedores(true)} disabled={traduzindo}>
            Provedores
          </button>

          <button className="button" onClick={() => setMostrarConfig(true)} disabled={traduzindo}>
            Configurações
          </button>
        </div>

        <ProgressBar
          progress={traduzindo || summary ? progress : null}
          waiting={waiting}
          elapsedSecs={traduzindo ? decorrido : null}
        />

        <QuotaBar ativo={provedorAtivo} provedores={provedores} traduzindo={traduzindo} />

        <LogPanel lines={linhas} onClear={() => setLinhas([])} />
      </main>

      {escolha && (
        <ArchivePicker
          archive={escolha.archive}
          entries={escolha.entries}
          onChoose={escolherDoCompactado}
          onCancel={() => setEscolha(null)}
        />
      )}

      {mostrarProvedores && (
        <ProvidersPanel
          onClose={() => setMostrarProvedores(false)}
          onChanged={setProvedores}
        />
      )}

      {mostrarConfig && config && (
        <SettingsPanel config={config} onSave={salvarConfig} onClose={() => setMostrarConfig(false)} />
      )}
    </div>
  );
}
