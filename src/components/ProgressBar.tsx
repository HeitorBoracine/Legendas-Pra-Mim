// src/components/ProgressBar.tsx
// Progresso por falas traduzidas, com a contagem regressiva da espera por limite de
// requisições no lugar do texto de status quando o app está aguardando.

import type { ProgressEvent, WaitingEvent } from '../types';

interface Props {
  progress: ProgressEvent | null;
  waiting: WaitingEvent | null;
  /** Segundos desde o clique em Traduzir; `null` quando não há tradução em curso. */
  elapsedSecs: number | null;
}

/** Segundos em `m:ss` ou `h:mm:ss` — um filme longo passa da hora. */
function duracao(segundos: number): string {
  const h = Math.floor(segundos / 3600);
  const m = Math.floor((segundos % 3600) / 60);
  const s = segundos % 60;
  const doisDigitos = (n: number) => String(n).padStart(2, '0');
  return h > 0 ? `${h}:${doisDigitos(m)}:${doisDigitos(s)}` : `${m}:${doisDigitos(s)}`;
}

/** Estimativa do que falta, a partir do ritmo médio dos lotes já concluídos. */
function estimativa(progress: ProgressEvent, decorrido: number): string | null {
  if (progress.batchesDone < 1 || progress.batchesTotal <= progress.batchesDone) {
    return null;
  }
  const porLote = decorrido / progress.batchesDone;
  return duracao(Math.round(porLote * (progress.batchesTotal - progress.batchesDone)));
}

export function ProgressBar({ progress, waiting, elapsedSecs }: Props) {
  if (!progress) {
    return null;
  }

  const percentual = progress.total > 0 ? Math.round((progress.done / progress.total) * 100) : 0;
  const aguardando = Boolean(waiting && waiting.secondsLeft > 0);

  return (
    <section className="progress">
      <div className="progress__header">
        <span>
          {aguardando
            ? `${waiting?.reason} — retomando em ${waiting?.secondsLeft}s`
            : `Lote ${progress.batchesDone}/${progress.batchesTotal} · ${progress.done} de ${progress.total} falas`}
        </span>
        <span className="progress__direita">
          {elapsedSecs !== null && (
            <span className="progress__tempo">
              {duracao(elapsedSecs)}
              {(() => {
                const falta = estimativa(progress, elapsedSecs);
                return falta ? ` · faltam ~${falta}` : '';
              })()}
            </span>
          )}
          <span className="progress__percent">{percentual}%</span>
        </span>
      </div>
      <div
        className="progress__track"
        role="progressbar"
        aria-valuenow={percentual}
        aria-valuemin={0}
        aria-valuemax={100}
      >
        <div
          className={`progress__fill${aguardando ? ' progress__fill--waiting' : ''}`}
          style={{ width: `${percentual}%` }}
        />
      </div>
    </section>
  );
}
