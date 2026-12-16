// src/components/ArchivePicker.tsx
// Escolha da legenda quando o compactado traz mais de uma — o caso comum de um pacote de
// temporada inteira, ou de várias versões de sincronia do mesmo episódio.

import type { ArchiveChoice } from '../types';

interface Props {
  archive: string;
  entries: ArchiveChoice[];
  onChoose: (entry: ArchiveChoice) => void;
  onCancel: () => void;
}

export function ArchivePicker({ archive, entries, onChoose, onCancel }: Props) {
  const nomeDoPacote = archive.split(/[\\/]/).pop() ?? archive;

  return (
    <div className="overlay" onClick={onCancel}>
      <div className="settings" onClick={(e) => e.stopPropagation()}>
        <header className="settings__header">
          <div>
            <div className="settings__title">Qual legenda?</div>
            <div className="field__hint">
              {entries.length} legendas dentro de {nomeDoPacote}
            </div>
          </div>
          <button className="button button--small button--ghost" onClick={onCancel}>
            Cancelar
          </button>
        </header>

        <div className="settings__content">
          <ul className="picker">
            {entries.map((entry) => (
              <li key={entry.path}>
                <button className="picker__item" onClick={() => onChoose(entry)}>
                  {entry.name}
                </button>
              </li>
            ))}
          </ul>
        </div>
      </div>
    </div>
  );
}
