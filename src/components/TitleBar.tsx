// src/components/TitleBar.tsx
// A janela é criada sem decoração nativa (`decorations: false`), então os botões de
// minimizar/maximizar/fechar são desenhados aqui, como no Darwin Connect.

import { getCurrentWindow } from '@tauri-apps/api/window';

const janela = getCurrentWindow();

export function TitleBar() {
  return (
    <header className="titlebar" data-tauri-drag-region>
      <div className="titlebar__title" data-tauri-drag-region>
        <span className="titlebar__mark" aria-hidden />
        SubLocalizer
      </div>

      <div className="titlebar__controls">
        <button className="titlebar__button" onClick={() => janela.minimize()} title="Minimizar" aria-label="Minimizar">
          <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden>
            <path d="M0 5.5h11" stroke="currentColor" strokeWidth="1.2" />
          </svg>
        </button>
        <button
          className="titlebar__button"
          onClick={() => janela.toggleMaximize()}
          title="Maximizar"
          aria-label="Maximizar"
        >
          <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden>
            <rect x="0.6" y="0.6" width="9.8" height="9.8" stroke="currentColor" strokeWidth="1.2" />
          </svg>
        </button>
        <button
          className="titlebar__button titlebar__button--close"
          onClick={() => janela.close()}
          title="Fechar"
          aria-label="Fechar"
        >
          <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden>
            <path d="M0.5 0.5l10 10M10.5 0.5l-10 10" stroke="currentColor" strokeWidth="1.2" />
          </svg>
        </button>
      </div>
    </header>
  );
}
