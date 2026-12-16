// src/components/DropZone.tsx
// Entrada do arquivo: arrastar-e-soltar na janela ou botão de seleção. Depois que um
// arquivo é carregado, o mesmo espaço vira o cartão com os dados dele.

import { useEffect, useState } from 'react';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { open } from '@tauri-apps/plugin-dialog';

import type { SubtitleInfo } from '../types';

const EXTENSOES_LEGENDA = ['srt', 'ass', 'ssa', 'vtt'];
/** Site de legenda quase sempre entrega o arquivo zipado — aceitar o pacote direto
 *  poupa o usuário de extrair na mão antes de arrastar. */
const EXTENSOES_COMPACTADO = ['zip', 'rar', '7z'];
const EXTENSOES = [...EXTENSOES_LEGENDA, ...EXTENSOES_COMPACTADO];

interface Props {
  info: SubtitleInfo | null;
  busy: boolean;
  onPick: (path: string) => void;
  onClear: () => void;
}

export function DropZone({ info, busy, onPick, onClear }: Props) {
  const [arrastando, setArrastando] = useState(false);

  useEffect(() => {
    // A webview entrega os caminhos reais do sistema de arquivos — o evento de drop do
    // HTML não serve aqui, porque no navegador ele só dá um `File` sem caminho.
    const promessa = getCurrentWebview().onDragDropEvent((evento) => {
      if (evento.payload.type === 'over') {
        setArrastando(true);
        return;
      }
      setArrastando(false);
      if (evento.payload.type !== 'drop' || busy) {
        return;
      }
      const caminho = evento.payload.paths.find((p) =>
        EXTENSOES.includes(p.split('.').pop()?.toLowerCase() ?? ''),
      );
      if (caminho) {
        onPick(caminho);
      }
    });
    return () => {
      promessa.then((off) => off());
    };
  }, [busy, onPick]);

  async function selecionar() {
    const escolhido = await open({
      multiple: false,
      filters: [
        { name: 'Legendas e arquivos compactados', extensions: EXTENSOES },
        { name: 'Legendas', extensions: EXTENSOES_LEGENDA },
        { name: 'Arquivos compactados', extensions: EXTENSOES_COMPACTADO },
      ],
    });
    if (typeof escolhido === 'string') {
      onPick(escolhido);
    }
  }

  if (info) {
    return (
      <section className="dropzone dropzone--loaded">
        <div className="file">
          <div>
            <div className="file__name">{info.fileName}</div>
            <div className="file__meta">
              <span className="tag">{info.format}</span>
              {info.sourceArchive && <span className="tag">de um compactado</span>}
              <span className="tag">{info.encoding}</span>
              <span>{info.totalEvents} falas</span>
              <span>{info.translatableEvents} a traduzir</span>
            </div>
            <div className="file__path">{info.suggestedOutput}</div>
          </div>
          <div className="actions">
            <button className="button button--small" onClick={selecionar} disabled={busy}>
              Trocar
            </button>
            <button className="button button--small button--ghost" onClick={onClear} disabled={busy}>
              Remover
            </button>
          </div>
        </div>
      </section>
    );
  }

  return (
    <section className={`dropzone${arrastando ? ' dropzone--active' : ''}`}>
      <div className="dropzone__icon" aria-hidden>
        🎬
      </div>
      <div className="dropzone__title">Arraste a legenda para cá</div>
      <div className="dropzone__hint">
        ou{' '}
        <button className="button button--small" onClick={selecionar} disabled={busy}>
          selecione um arquivo
        </button>
      </div>
      <div className="dropzone__hint--small">
        Legendas .srt, .ass, .ssa, .vtt — ou o .zip, .rar e .7z que veio do site
      </div>
    </section>
  );
}
