// src/components/ProvidersPanel.tsx
// Os provedores de IA, na ordem em que serão usados, com o consumo de hoje.
//
// A ordem da lista é a ordem de preferência: o primeiro é tentado primeiro, e os de baixo
// só entram quando a cota do de cima acaba. Por isso as setas de subir e descer são parte
// da função, não enfeite.

import { useEffect, useState } from 'react';

import {
  asSubLocError,
  listProviderKinds,
  listProviderModels,
  loadProviders,
  resetProviderUsage,
  saveProviders,
} from '../api';
import type { ModelInfo, ProviderKind, ProviderKindInfo, ProviderStatus } from '../types';

interface Props {
  onClose: () => void;
  onChanged: (status: ProviderStatus[]) => void;
}

/**
 * O modelo que o app escolheria: o primeiro dos recomendados.
 *
 * A lista já vem ordenada com os recomendados na frente, mas procurar pela marca em vez
 * de pegar o primeiro item deixa a intenção explícita — e continua certo se a ordenação
 * mudar um dia.
 */
function melhorDaLista(modelos: ModelInfo[]): string {
  const recomendado = modelos.find((m) => m.recommended);
  return (recomendado ?? modelos[0])?.name ?? '';
}

/** Texto do consumo de hoje: usa o saldo do provedor quando ele informa. */
function resumoDeCota(status: ProviderStatus): string {
  const { requests, remaining, limit, exhausted } = status.usage;
  if (exhausted) {
    return `Esgotado hoje · ${requests} requisições feitas`;
  }
  if (remaining !== null && limit !== null) {
    return `${remaining} de ${limit} requisições restantes hoje`;
  }
  if (remaining !== null) {
    return `${remaining} requisições restantes hoje`;
  }
  return `${requests} requisições hoje · limite desconhecido`;
}

export function ProvidersPanel({ onClose, onChanged }: Props) {
  const [tipos, setTipos] = useState<ProviderKindInfo[]>([]);
  const [lista, setLista] = useState<ProviderStatus[]>([]);
  const [modelos, setModelos] = useState<Record<string, ModelInfo[]>>({});
  const [erro, setErro] = useState<string | null>(null);
  const [ocupado, setOcupado] = useState(false);

  useEffect(() => {
    Promise.all([listProviderKinds(), loadProviders()])
      .then(([kinds, atuais]) => {
        setTipos(kinds);
        setLista(atuais);
      })
      .catch((e) => setErro(asSubLocError(e).message));
  }, []);

  function alterar(id: string, mudanca: Partial<ProviderStatus>) {
    setLista((atual) => atual.map((p) => (p.id === id ? { ...p, ...mudanca } : p)));
  }

  function mover(indice: number, direcao: -1 | 1) {
    const destino = indice + direcao;
    if (destino < 0 || destino >= lista.length) {
      return;
    }
    const copia = [...lista];
    [copia[indice], copia[destino]] = [copia[destino], copia[indice]];
    setLista(copia);
  }

  function adicionar(kind: ProviderKind) {
    const novo: ProviderStatus = {
      // O id definitivo é atribuído pelo backend ao salvar; este é só para a lista do React.
      id: `novo-${kind}-${Date.now()}`,
      kind,
      apiKey: '',
      model: '',
      enabled: true,
      // Para o LM Studio, pré-preenche a URL padrão
      baseUrl: kind === 'lmStudio' ? 'http://localhost:1234/v1' : undefined,
      usage: { requests: 0, limit: null, remaining: null, exhausted: false, exhaustedModels: [] },
    };
    setLista((atual) => [...atual, novo]);
  }

  async function buscarModelos(status: ProviderStatus) {
    setErro(null);
    try {
      const encontrados = await listProviderModels(status.kind, status.apiKey, status.baseUrl);
      setModelos((atual) => ({ ...atual, [status.id]: encontrados }));

      // Só escolhe sozinho quando ainda não há escolha nenhuma. Uma escolha já feita é do
      // usuário e não pode ser trocada pelas costas dele — se ela sumiu da lista, o aviso
      // logo abaixo do campo diz isso, e a troca fica a um clique de distância.
      if (!status.model.trim()) {
        alterar(status.id, { model: melhorDaLista(encontrados) });
      }
    } catch (e) {
      setErro(asSubLocError(e).message);
    }
  }

  async function salvar() {
    setOcupado(true);
    setErro(null);
    try {
      const salvos = await saveProviders(
        lista.map(({ usage: _usage, ...profile }) => profile),
      );
      setLista(salvos);
      onChanged(salvos);
      onClose();
    } catch (e) {
      setErro(asSubLocError(e).message);
      setOcupado(false);
    }
  }

  async function liberar(id: string) {
    try {
      const atualizados = await resetProviderUsage(id);
      setLista(atualizados);
      onChanged(atualizados);
    } catch (e) {
      setErro(asSubLocError(e).message);
    }
  }

  return (
    <div className="overlay" onClick={onClose}>
      <div className="settings settings--wide" onClick={(e) => e.stopPropagation()}>
        <header className="settings__header">
          <div>
            <div className="settings__title">Provedores de IA</div>
            <div className="field__hint">
              Usados de cima para baixo. Quando a cota de um acaba, o app passa ao próximo
              sem interromper a tradução.
            </div>
          </div>
          <button className="button button--small button--ghost" onClick={onClose}>
            Fechar
          </button>
        </header>

        <div className="settings__content">
          {lista.length === 0 && (
            <div className="field__hint">
              Nenhum provedor configurado. Adicione um abaixo para começar.
            </div>
          )}

          {lista.map((status, indice) => {
            const tipo = tipos.find((t) => t.kind === status.kind);
            const opcoes = modelos[status.id] ?? [];

            return (
              <section key={status.id} className={`provider${status.usage.exhausted ? ' provider--exhausted' : ''}`}>
                <header className="provider__header">
                  <span className="provider__ordem">{indice + 1}</span>
                  <span className="provider__nome">{tipo?.label ?? status.kind}</span>

                  <span className="actions__spacer" />

                  <button
                    className="button button--small button--ghost"
                    onClick={() => mover(indice, -1)}
                    disabled={indice === 0}
                    title="Usar antes"
                  >
                    ↑
                  </button>
                  <button
                    className="button button--small button--ghost"
                    onClick={() => mover(indice, 1)}
                    disabled={indice === lista.length - 1}
                    title="Usar depois"
                  >
                    ↓
                  </button>
                  <label className="checkbox checkbox--inline" title="Usar este provedor">
                    <input
                      type="checkbox"
                      checked={status.enabled}
                      onChange={(e) => alterar(status.id, { enabled: e.target.checked })}
                    />
                  </label>
                  <button
                    className="button button--small button--ghost"
                    onClick={() => setLista((atual) => atual.filter((p) => p.id !== status.id))}
                    title="Remover"
                  >
                    ✕
                  </button>
                </header>

                {/* Campo de URL — só aparece para o LM Studio */}
                {status.kind === 'lmStudio' && (
                  <div className="field">
                    <label className="field__label">URL do servidor local</label>
                    <input
                      className="input input--mono"
                      type="text"
                      value={status.baseUrl ?? 'http://localhost:1234/v1'}
                      placeholder="http://localhost:1234/v1"
                      onChange={(e) => alterar(status.id, { baseUrl: e.target.value })}
                      spellCheck={false}
                    />
                    <span className="field__hint">
                      No LM Studio, abra o painel <strong>Developer</strong> e clique em{' '}
                      <strong>Start Server</strong>. A URL padrão é{' '}
                      <code>http://localhost:1234/v1</code>.
                    </span>
                  </div>
                )}

                {/* Campo de chave — oculto para o LM Studio */}
                {status.kind !== 'lmStudio' && (
                <div className="field">
                  <label className="field__label">Chave de API</label>
                  <div className="field__row">
                    <input
                      className="input input--mono"
                      type="password"
                      value={status.apiKey}
                      placeholder="cole a chave aqui"
                      onChange={(e) => alterar(status.id, { apiKey: e.target.value })}
                      autoComplete="off"
                      spellCheck={false}
                    />
                    <button
                      className="button"
                      onClick={() => buscarModelos(status)}
                      disabled={!status.apiKey.trim()}
                    >
                      Buscar modelos
                    </button>
                  </div>
                  {tipo && (
                    <span className="field__hint">
                      <a href={tipo.consoleUrl} target="_blank" rel="noreferrer">
                        Onde pegar a chave
                      </a>
                      {' — '}
                      {tipo.quotaHint}
                    </span>
                  )}
                </div>
                )}

                <div className="field">
                  <label className="field__label">Modelo</label>
                  {/* Para o LM Studio, mostra ação de busca na própria seção de modelo */}
                  {status.kind === 'lmStudio' && (
                    <div className="field__row">
                      <button
                        className="button"
                        onClick={() => buscarModelos(status)}
                      >
                        Buscar modelos do servidor
                      </button>
                    </div>
                  )}
                  {opcoes.length > 0 ? (
                    <select
                      className="select"
                      value={status.model}
                      onChange={(e) => alterar(status.id, { model: e.target.value })}
                    >
                      {/* Dois grupos em vez de uma lista corrida: sem isso o usuário
                          escolhe no escuro entre nomes que não dizem nada. */}
                      {(['recomendados', 'outros'] as const).map((grupo) => {
                        const itens = opcoes.filter((m) =>
                          grupo === 'recomendados' ? m.recommended : !m.recommended,
                        );
                        if (itens.length === 0) {
                          return null;
                        }
                        return (
                          <optgroup
                            key={grupo}
                            label={
                              grupo === 'recomendados'
                                ? 'Recomendados para legenda'
                                : 'Outros (podem funcionar pior)'
                            }
                          >
                            {itens.map((m) => (
                              <option key={m.name} value={m.name}>
                                {m.displayName} ({m.name})
                              </option>
                            ))}
                          </optgroup>
                        );
                      })}
                    </select>
                  ) : (
                    <input
                      className="input input--mono"
                      value={status.model}
                      placeholder="clique em Buscar modelos"
                      onChange={(e) => alterar(status.id, { model: e.target.value })}
                      spellCheck={false}
                    />
                  )}
                  {(() => {
                    const escolhido = opcoes.find((m) => m.name === status.model);

                    if (opcoes.length === 0) {
                      return (
                        <span className="field__hint">
                          {status.kind === 'lmStudio'
                            ? 'Clique em "Buscar modelos do servidor" para listar os modelos disponíveis no LM Studio.'
                            : 'Só modelos gratuitos são listados.'}
                        </span>
                      );
                    }
                    if (!escolhido) {
                      // A escolha do usuário não está na lista: avisa, mas não troca por ele.
                      return (
                        <span className="field__hint field__hint--alerta">
                          O modelo escolhido não aparece na lista deste provedor — pode ter
                          sido aposentado ou deixado de ser gratuito.{' '}
                          <button
                            className="button button--small button--ghost"
                            onClick={() => alterar(status.id, { model: melhorDaLista(opcoes) })}
                          >
                            Usar o recomendado
                          </button>
                        </span>
                      );
                    }
                    return (
                      <span className="field__hint">
                        {escolhido.recommended
                          ? 'Recomendado: modelo generalista, grande o bastante para localizar com nuance.'
                          : 'Fora da recomendação — pode ser pequeno demais, de código ou uma prévia instável.'}
                      </span>
                    );
                  })()}
                </div>

                <div className="provider__cota">
                  {status.kind === 'lmStudio' ? (
                    <span>Servidor local · sem cota</span>
                  ) : (
                    <>
                      <span>{resumoDeCota(status)}</span>
                      {status.usage.exhausted && (
                        <button className="button button--small button--ghost" onClick={() => liberar(status.id)}>
                          Tentar mesmo assim
                        </button>
                      )}
                    </>
                  )}
                </div>
              </section>
            );
          })}

          <div className="actions">
            <span className="field__label">Adicionar:</span>
            {tipos.map((tipo) => (
              <button key={tipo.kind} className="button button--small" onClick={() => adicionar(tipo.kind)}>
                {tipo.label}
              </button>
            ))}
          </div>

          {erro && (
            <div className="notice notice--error">
              <span>{erro}</span>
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
        </footer>
      </div>
    </div>
  );
}
