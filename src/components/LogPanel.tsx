// src/components/LogPanel.tsx
// Log corrido do que o backend está fazendo. Rola sozinho enquanto o usuário está no fim
// da lista, e para de rolar assim que ele sobe para ler algo.

import { useEffect, useRef } from 'react';

import type { LogLine } from '../types';

interface Props {
  lines: LogLine[];
  onClear: () => void;
}

export function LogPanel({ lines, onClear }: Props) {
  const container = useRef<HTMLDivElement>(null);
  const colado = useRef(true);

  useEffect(() => {
    const el = container.current;
    if (el && colado.current) {
      el.scrollTop = el.scrollHeight;
    }
  }, [lines]);

  function aoRolar() {
    const el = container.current;
    if (el) {
      colado.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
    }
  }

  return (
    <section className="log">
      <div className="log__header">
        <span>Registro</span>
        <button className="button button--small button--ghost" onClick={onClear} disabled={lines.length === 0}>
          Limpar
        </button>
      </div>
      <div className="log__lines" ref={container} onScroll={aoRolar}>
        {lines.length === 0 ? (
          <div className="log__empty">Nada por aqui ainda.</div>
        ) : (
          lines.map((linha) => (
            <div key={linha.id} className={`log__line log__line--${linha.level}`}>
              <span className="log__time">{linha.time}</span>
              <span className="log__message">{linha.message}</span>
            </div>
          ))
        )}
      </div>
    </section>
  );
}
