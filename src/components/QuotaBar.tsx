// src/components/QuotaBar.tsx
// Quanto de cota resta hoje, sem precisar abrir nenhuma tela.
//
// Durante a tradução mostra o provedor em uso, atualizado a cada lote; parado, mostra o
// saldo de todos os configurados, para o usuário decidir se dá para começar mais um
// episódio antes de dormir.

import { isProviderReady, type ProviderEvent, type ProviderStatus } from '../types';

interface Props {
  ativo: ProviderEvent | null;
  provedores: ProviderStatus[];
  traduzindo: boolean;
}

/** Saldo em texto curto. `null` quando o provedor não informa o teto. */
function saldo(remaining: number | null, limit: number | null, requests: number): string {
  if (remaining !== null && limit !== null) {
    return `${remaining}/${limit}`;
  }
  if (remaining !== null) {
    return `${remaining} restantes`;
  }
  return `${requests} usadas`;
}

/** Fração de cota já gasta, para a barrinha. */
function consumo(remaining: number | null, limit: number | null): number | null {
  if (remaining === null || limit === null || limit === 0) {
    return null;
  }
  return Math.min(100, Math.max(0, ((limit - remaining) / limit) * 100));
}

export function QuotaBar({ ativo, provedores, traduzindo }: Props) {
  if (traduzindo && ativo) {
    const preenchido = consumo(ativo.remaining, ativo.limit);
    const isLmStudio = ativo.label.toLowerCase().includes('lm studio');
    return (
      <section className="quota">
        <div className="quota__item">
          <span className="quota__nome">{ativo.label}</span>
          <span className="quota__saldo">
            {isLmStudio
              ? `${ativo.requests} requisições · local`
              : saldo(ativo.remaining, ativo.limit, ativo.requests)}
          </span>
          {preenchido !== null && (
            <span className="quota__trilho">
              <span
                className={`quota__preenchido${preenchido > 85 ? ' quota__preenchido--alerta' : ''}`}
                style={{ width: `${preenchido}%` }}
              />
            </span>
          )}
        </div>
      </section>
    );
  }

  const usaveis = provedores.filter(isProviderReady);
  if (usaveis.length === 0) {
    return null;
  }

  return (
    <section className="quota">
      {usaveis.map((p) => {
        const preenchido = consumo(p.usage.remaining, p.usage.limit);
        return (
          <div key={p.id} className={`quota__item${p.usage.exhausted ? ' quota__item--esgotado' : ''}`}>
            <span className="quota__nome">{p.model}</span>
            <span className="quota__saldo">
              {p.usage.exhausted
                ? 'esgotado hoje'
                : p.kind === 'lmStudio'
                  ? 'servidor local'
                  : saldo(p.usage.remaining, p.usage.limit, p.usage.requests)}
            </span>
            {preenchido !== null && (
              <span className="quota__trilho">
                <span
                  className={`quota__preenchido${preenchido > 85 ? ' quota__preenchido--alerta' : ''}`}
                  style={{ width: `${preenchido}%` }}
                />
              </span>
            )}
          </div>
        );
      })}
    </section>
  );
}
