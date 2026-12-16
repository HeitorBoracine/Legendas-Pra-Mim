// src/components/SettingsPanel.tsx
// Configurações do app. A chave de API mora só no `config.json` da pasta de dados do
// usuário — nunca no código nem em nada versionado.

import { useState } from 'react';

import { asSubLocError, configDir } from '../api';
import type { AppConfig } from '../types';

interface Props {
  config: AppConfig;
  onSave: (config: AppConfig) => Promise<void>;
  onClose: () => void;
}

export function SettingsPanel({ config, onSave, onClose }: Props) {
  const [rascunho, setRascunho] = useState<AppConfig>(config);
  const [status, setStatus] = useState<{ level: 'info' | 'error' | 'success'; text: string } | null>(
    null,
  );
  const [ocupado, setOcupado] = useState(false);

  function alterar<K extends keyof AppConfig>(campo: K, valor: AppConfig[K]) {
    setRascunho((atual) => ({ ...atual, [campo]: valor }));
  }

  /** Número vindo de um input: ignora o que não for número para o campo não "travar". */
  function alterarNumero(campo: keyof AppConfig, valor: string, minimo: number) {
    const numero = Number.parseInt(valor, 10);
    if (!Number.isNaN(numero)) {
      alterar(campo, Math.max(minimo, numero) as never);
    }
  }

  async function salvar() {
    setOcupado(true);
    try {
      await onSave(rascunho);
      onClose();
    } catch (erro) {
      setStatus({ level: 'error', text: asSubLocError(erro).message });
      setOcupado(false);
    }
  }

  async function abrirPasta() {
    const pasta = await configDir();
    setStatus({ level: 'info', text: pasta });
  }

  return (
    <div className="overlay" onClick={onClose}>
      <div className="settings" onClick={(e) => e.stopPropagation()}>
        <header className="settings__header">
          <span className="settings__title">Configurações</span>
          <button className="button button--small button--ghost" onClick={onClose}>
            Fechar
          </button>
        </header>

        <div className="settings__content">
          <div className="notice notice--info">
            <span>
              As chaves de API e os modelos agora ficam em <strong>Provedores</strong>, porque
              o app usa mais de um serviço e passa de um para o outro quando a cota acaba.
            </span>
          </div>

          <div className="grid-2">
            <div className="field">
              <label className="field__label" htmlFor="batchSize">
                Falas por lote
              </label>
              <input
                id="batchSize"
                className="input"
                type="number"
                min={5}
                max={200}
                value={rascunho.batchSize}
                onChange={(e) => alterarNumero('batchSize', e.target.value, 5)}
              />
              <span className="field__hint">Lotes maiores gastam menos requisições.</span>
            </div>

            <div className="field">
              <label className="field__label" htmlFor="delayMs">
                Pausa entre chamadas (ms)
              </label>
              <input
                id="delayMs"
                className="input"
                type="number"
                min={0}
                step={500}
                value={rascunho.delayMs}
                onChange={(e) => alterarNumero('delayMs', e.target.value, 0)}
              />
              <span className="field__hint">6000 ms respeita com folga o limite por minuto.</span>
            </div>

            <div className="field">
              <label className="field__label" htmlFor="maxTokens">
                Teto de tokens por lote
              </label>
              <input
                id="maxTokens"
                className="input"
                type="number"
                min={400}
                step={100}
                value={rascunho.maxTokensPerBatch}
                onChange={(e) => alterarNumero('maxTokensPerBatch', e.target.value, 400)}
              />
            </div>

            <div className="field">
              <label className="field__label" htmlFor="maxRetries">
                Tentativas por lote
              </label>
              <input
                id="maxRetries"
                className="input"
                type="number"
                min={1}
                max={12}
                value={rascunho.maxRetries}
                onChange={(e) => alterarNumero('maxRetries', e.target.value, 1)}
              />
            </div>

            <div className="field">
              <label className="field__label" htmlFor="outputSuffix">
                Sufixo do arquivo gerado
              </label>
              <input
                id="outputSuffix"
                className="input input--mono"
                value={rascunho.outputSuffix}
                onChange={(e) => alterar('outputSuffix', e.target.value)}
                spellCheck={false}
              />
              <span className="field__hint">filme.{rascunho.outputSuffix || 'pt-br'}.srt</span>
            </div>

            <div className="field">
              <label className="field__label" htmlFor="sourceLangHint">
                Idioma de origem (opcional)
              </label>
              <input
                id="sourceLangHint"
                className="input"
                value={rascunho.sourceLangHint}
                placeholder="detectar automaticamente"
                onChange={(e) => alterar('sourceLangHint', e.target.value)}
              />
              <span className="field__hint">Falas em outros idiomas continuam sendo traduzidas.</span>
            </div>
          </div>

          <label className="checkbox">
            <input
              type="checkbox"
              checked={rascunho.useGlossary}
              onChange={(e) => alterar('useGlossary', e.target.checked)}
            />
            <span className="checkbox__text">
              <span>Glossário entre lotes</span>
              <span className="field__hint">
                Mantém nomes de personagens e termos recorrentes iguais do começo ao fim do arquivo.
              </span>
            </span>
          </label>

          <label className="checkbox">
            <input
              type="checkbox"
              checked={rascunho.writeBom}
              onChange={(e) => alterar('writeBom', e.target.checked)}
            />
            <span className="checkbox__text">
              <span>Gravar com BOM UTF-8</span>
              <span className="field__hint">
                Só ligue se algum player antigo mostrar os acentos errados. O padrão (sem BOM) é o
                mais compatível.
              </span>
            </span>
          </label>

          {status && (
            <div className={`notice notice--${status.level}`}>
              <span>{status.text}</span>
            </div>
          )}
        </div>

        <footer className="settings__footer">
          <button className="button button--primary" onClick={salvar} disabled={ocupado}>
            Salvar
          </button>
          <button className="button" onClick={onClose} disabled={ocupado}>
            Cancelar
          </button>
          <span className="actions__spacer" />
          <button className="button button--small button--ghost" onClick={abrirPasta}>
            Onde ficam meus dados?
          </button>
        </footer>
      </div>
    </div>
  );
}
