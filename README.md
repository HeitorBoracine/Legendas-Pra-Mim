# 🎬 Legendas Pra Mim (SubLocalizer)

> App desktop que traduz legendas de filmes, séries, animes e desenhos para o português brasileiro — localizando, não traduzindo ao pé da letra — usando apenas camadas gratuitas de IA.

| | |
|---|---|
| **Plataforma** | Windows (executável nativo, sem runtime para instalar) |
| **Tecnologias** | Tauri 2 · Rust · React 19 · TypeScript · Vite |
| **Nome do app** | SubLocalizer |
| **Versão** | 1.0.0 |
| **Status** | Projeto pessoal, em uso |

---

## 📖 Sobre

App desktop que traduz legendas de filme, série, anime e desenho para **português
brasileiro** — localizando, não traduzindo ao pé da letra. Aceita `.srt`, `.ass`/`.ssa` e
`.vtt` — inclusive de dentro de um `.zip`, `.rar` ou `.7z` — preserva 100% da estrutura do
arquivo (tempos, numeração, estilos, tags de cor e posição) e usa apenas **camadas
gratuitas** de IA — Groq, OpenRouter, OpenCode Zen e Gemini, passando de um para o outro
sozinho quando a cota de um acaba.

## ✨ Funcionalidades

- Traduz `.srt`, `.ass`/`.ssa` e `.vtt`, preservando 100% da estrutura (tempos, numeração, estilos, tags de cor e posição).
- Lê legendas de dentro de `.zip`, `.rar` e `.7z`, sem precisar extrair nada na mão.
- Usa só camadas **gratuitas** de IA (Groq, OpenRouter, OpenCode Zen e Gemini) e passa de uma para outra sozinho quando a cota acaba.
- Mostra o saldo de cada provedor e o tempo estimado do que falta.
- Salva o progresso a cada lote e permite **continuar a tradução** depois, mesmo fechando o app.
- Mantém um glossário de nomes e termos recorrentes, para que os personagens não mudem de nome ao trocar de provedor.
- Prompt de localização editável, sem precisar recompilar.

## 🛠️ Tecnologias

- **Frontend:** TypeScript + React 19 + Vite
- **Core:** Rust (parsing, proteção de tags, lotes, chamadas HTTP, checkpoint, escrita)
- **Empacotamento:** Tauri 2 — executável nativo, sem runtime para o usuário instalar

## 📁 Estrutura do projeto

```
src/                      frontend (React + TypeScript)
  api.ts                  wrapper de invoke() e dos eventos do backend
  types.ts                contratos trocados com o Rust
  components/             DropZone, ProgressBar, LogPanel, SettingsPanel, TitleBar
  styles/                 tokens de design e CSS do app
src-tauri/                backend (Rust) — todo o pipeline
  src/archive.rs          legendas de dentro de .zip / .rar / .7z
  src/provider.rs         abstração de provedor (Gemini | compatível com OpenAI)
  src/openai_client.rs    cliente do Groq e do OpenRouter
  src/providers.rs        lista de provedores do usuário, em ordem de preferência
  src/usage.rs            consumo de cota por provedor, por dia
  src/config.rs           constantes e preferências gerais
  src/parser.rs           leitura de .srt / .ass / .vtt e detecção de codificação
  src/tag_protector.rs    proteção e restauração das tags inline
  src/batcher.rs          agrupamento em lotes
  src/gemini_client.rs    chamadas à API e classificação de erro
  src/checkpoint.rs       progresso parcial em disco
  src/writer.rs           remontagem do arquivo final em UTF-8
  src/pipeline.rs         orquestração e eventos de progresso
  src/commands.rs         comandos expostos ao frontend
  tests/                  testes de integração + fixtures
prompts/system_prompt.md  prompt de localização
scripts/generateIcon.mjs  gera o PNG-fonte do ícone do app
```

### Como funciona por dentro

```
arquivo de legenda
      │
      ▼
 parser.rs         lê o arquivo INTEIRO linha a linha; cada fala guarda só em que
      │            linhas o texto dela mora (é isso que torna impossível perder
      │            timestamp, estilo ou numeração na volta)
      ▼
 tag_protector.rs  {\an8}, <i>, \N e quebras de linha viram ⟦T0⟧, ⟦T1⟧…
      │            a IA nunca vê sintaxe de legenda
      ▼
 batcher.rs        agrupa ~60 falas por lote, com teto de tokens
      │
      ▼
 gemini_client.rs  uma chamada REST por lote, resposta em JSON estruturado;
      │            classifica a falha (minuto / dia / transitória / fatal)
      ▼
 pipeline.rs       decide esperar, repetir, dividir o lote ou seguir em frente;
      │            emite os eventos que a UI escuta
      ▼
 checkpoint.rs     grava o progresso a cada lote (validado por hash do arquivo)
      │
      ▼
 writer.rs         copia o original e troca só as linhas de texto; grava em UTF-8
      │
      ▼
arquivo .pt-br
```

**Princípio central:** o modelo nunca vê nem toca em timestamp, número de bloco ou
sintaxe de tag. Ele recebe texto puro com marcadores neutros e devolve texto puro. Se
inventar, apagar ou embaralhar alguma coisa, o estrago fica contido naquela fala — a
estrutura do arquivo não tem como quebrar.

## 📥 Como usar

1. Arraste o arquivo para a janela (ou clique em **selecione um arquivo**). Pode ser a
   legenda solta ou o `.zip`/`.rar`/`.7z` que veio do site, sem extrair nada na mão.
2. Confira o cartão: formato, codificação detectada, quantas falas há e qual será o nome
   do arquivo gerado.
3. **Traduzir**. O log mostra lote a lote o que está acontecendo, e o cabeçalho do
   progresso mostra há quanto tempo está rodando e uma estimativa do que falta.
4. No fim, **Abrir pasta** leva direto ao arquivo `<nome original>.pt-br.<ext>`.

### Legendas dentro de compactados

Arrastando um `.zip`, `.rar` ou `.7z`, o app procura legendas lá dentro (inclusive em
subpastas) e ignora o resto — capa, `leia-me.txt`, o que houver. Com uma única legenda no
pacote, ela é aberta direto; com várias (uma temporada inteira, ou versões de sincronia
diferentes), a lista aparece para você escolher.

As legendas são extraídas para uma pasta interna do app, nunca para a sua. **O arquivo
traduzido sai ao lado do compactado original**, que é onde você vai procurar.

### Limites da camada gratuita

O app foi desenhado em volta deles:

| Situação | O que o app faz |
|---|---|
| Limite por minuto (HTTP 429) | Espera o tempo que a própria API pede (ou um backoff de 5 → 120 s) e continua sozinho. O log mostra a contagem regressiva. |
| Limite diário de um modelo | No Groq, no Gemini e no OpenCode Zen a cota é contada **por modelo**: o app passa a outro modelo do mesmo provedor e continua do mesmo ponto. Só quando acabam os modelos daquele provedor é que ele vai para o próximo da lista. No OpenRouter, cujas 50/dia são da conta inteira, ele já troca de provedor direto. |
| Todos os provedores esgotados | Salva o progresso e para com elegância, para você retomar no dia seguinte com **Continuar tradução**. |
| App fechado no meio | O progresso do último lote concluído está salvo. Ao reabrir o mesmo arquivo, o app oferece continuar. |
| Um lote volta com erro ou resposta truncada | Tenta de novo, depois divide o lote em dois. Se ainda assim falhar, aquelas falas saem no idioma original e o resto do arquivo segue normalmente. |

A pausa entre chamadas (padrão 6 s) e o tamanho do lote (padrão 60 falas) são ajustáveis
nas configurações. Com os padrões, um filme de ~1500 falas leva poucos minutos.

### Quando um provedor aposenta um modelo

Acontece de tempos em tempos: o nome salvo deixa de existir e a API responde 404. O app
não trava por causa disso — no Gemini ele pergunta quais modelos a chave aceita hoje,
escolhe o melhor Flash, avisa no log (`O modelo "X" não existe mais; usando "Y"`) e
continua do mesmo ponto. Nos outros provedores, a saída é passar ao próximo da fila.

### Consistência entre provedores

Trocar de provedor no meio de um episódio não troca o nome dos personagens. O glossário de
nomes e termos recorrentes vive no pipeline, não dentro do cliente de nenhum provedor, e
vai junto em todo lote — inclusive depois de fechar e reabrir o app, porque é gravado no
mesmo arquivo de progresso.

O que não dá para garantir é o *tom*: cada modelo tem uma voz própria, e a diferença de
estilo entre um trecho e outro pode aparecer. É o preço de misturar provedores, e por isso
vale deixar em primeiro lugar da fila aquele cuja tradução você mais gostou.

## ⚙️ Configuração

### Provedores de IA

O app traduz usando a camada gratuita de um ou mais serviços. Como cada um tem um teto
diário de requisições, dá para encadear vários: quando a cota do primeiro acaba, o app
passa ao seguinte **sem interromper a tradução** e sem perder a consistência de nomes.

Abra **Provedores** e adicione quantos quiser. A ordem da lista é a ordem de uso — as
setas ↑ ↓ mudam a prioridade.

| Serviço | Onde pegar a chave | Cota gratuita |
|---|---|---|
| **Groq** | [console.groq.com/keys](https://console.groq.com/keys) | De 100 a 14.400 requisições/dia conforme o modelo. Informa o saldo exato a cada resposta. |
| **OpenRouter** | [openrouter.ai/settings/keys](https://openrouter.ai/settings/keys) | 50 requisições/dia nos modelos `:free` (1.000 para quem já comprou créditos). |
| **Google Gemini** | [aistudio.google.com/apikey](https://aistudio.google.com/apikey) | Varia por modelo e não é publicada; o app descobre ao esbarrar nela. |
| **OpenCode Zen** | [opencode.ai/docs/zen](https://opencode.ai/docs/zen/) | Serviço pago com alguns modelos gratuitos. Só os gratuitos são listados. |

Em cada provedor: cole a chave, clique em **Buscar modelos** e escolha um. A lista vem
filtrada e dividida em **Recomendados para legenda** e **Outros**, e o app já seleciona o
melhor sozinho.

### O que entra na lista, e com qual garantia

| Provedor | Só gratuitos? | Só os que traduzem texto? |
|---|---|---|
| **OpenRouter** | Sim, garantido — a API publica o preço por token e o app exige zero. | Sim, garantido — a API declara as modalidades de entrada e saída. |
| **OpenCode Zen** | Sim, mas pelo nome — a API não publica preço, então só entram os que trazem `free` no id. Um gratuito que não se identifique assim (como `big-pickle`) fica de fora; digite o nome dele à mão se quiser usá-lo. | Por heurística de nome. |
| **Groq** | Não há o que filtrar: tudo que a sua chave lista é gratuito no tier dele. | Por heurística de nome. |
| **Gemini** | **Não dá para garantir** — o Google lista tudo que a chave consegue chamar, sem dizer o que tem cota gratuita. Por isso só a família Flash entra em "Recomendados". | Por heurística de nome. |

A heurística de nome descarta transcritor de áudio, sintetizador de voz, gerador de imagem,
embedding e classificador de segurança, e rebaixa modelo de código, modelo com menos de 8
bilhões de parâmetros e prévia instável. Nada fica escondido além do que não é gratuito:
o que não é recomendado continua escolhível em "Outros".

O Groq é o melhor candidato a primeiro da fila: o teto é ordens de grandeza maior e ele
informa quanto resta sem custo nenhum.

As chaves ficam só neste computador, em `providers.json`, na pasta de dados do app (o
botão *"Onde ficam meus dados?"*, nas configurações, mostra o caminho). O `.gitignore`
impede que sejam versionadas por acidente.

### Quanto ainda dá para traduzir hoje

A barra abaixo do progresso mostra o saldo de cada provedor, e durante a tradução mostra o
do que está em uso, atualizado a cada lote. O contador zera na virada do seu dia.

Quando um provedor se esgota, ele fica marcado e não é tentado de novo hoje — nem depois
de fechar e reabrir o app. Se você souber que a cota dele já virou (o Google, por exemplo,
reseta à meia-noite do Pacífico, não à sua), o botão **Tentar mesmo assim** libera.

### Ajustando o prompt de localização

O prompt de sistema está em [`prompts/system_prompt.md`](prompts/system_prompt.md), fora
do código. Há duas formas de mexer nele:

- **Editar o arquivo e recompilar** — é a fonte de verdade, embutida no binário.
- **Sem recompilar:** crie um `system_prompt.md` na pasta de dados do app (o mesmo
  caminho do `config.json`). Se existir e não estiver vazio, ele tem prioridade sobre o
  embutido. Apague o arquivo para voltar ao padrão.

## 🆘 Se algo der errado

Todo pânico do lado Rust é gravado em `crash.log`, na pasta de dados do app (o botão
*"Onde ficam meus dados?"*, no rodapé das configurações, mostra o caminho), com mensagem,
arquivo e linha. É o primeiro lugar para olhar se a janela fechar sozinha ou algo parar de
funcionar sem explicação.

Para ver o erro ao vivo, rode em modo desenvolvimento (seção seguinte): a versão de
desenvolvimento tem console, e qualquer pânico ou erro de interface aparece no terminal.

## 🚀 Como executar em desenvolvimento

Pré-requisitos: [Node.js](https://nodejs.org) 20+, [Rust](https://rustup.rs) e os
[pré-requisitos do Tauri](https://v2.tauri.app/start/prerequisites/) (no Windows:
Microsoft C++ Build Tools + WebView2, que já vem no Windows 11).

```bash
npm install
npm run tauri dev
```

> **Atenção ao testar em modo desenvolvimento:** o `tauri dev` reinicia o app sempre que
> um arquivo dentro de `src-tauri/` muda. Traduzir uma legenda que esteja lá dentro grava
> a saída no mesmo lugar e faz o app reiniciar no instante em que a tradução termina —
> parece que ele fechou sozinho. O [`.taurignore`](src-tauri/.taurignore) já cobre a pasta
> de fixtures; para o resto, prefira testar com uma legenda fora do projeto.

## 📦 Como gerar o executável

```bash
npm run tauri build
```

O instalador e o `.exe` saem em `src-tauri/target/release/` e
`src-tauri/target/release/bundle/`.

## 🧪 Testes

```bash
cd src-tauri
cargo test
```

Os testes cobrem o que não pode quebrar: leitura dos três formatos, preservação de
cabeçalho/estilos/comentários do ASS, proteção e restauração das tags inline, quebras de
linha, agrupamento em lotes sem perder nem duplicar fala, classificação dos erros 429,
extração dos três formatos de compactado e gravação em UTF-8 a partir de um arquivo em
windows-1252.

O fixture `tests/fixtures/pacote.rar` é versionado porque não existe compactador de RAR em
Rust — ele foi gerado uma vez. Os de ZIP e 7z são montados pelos próprios testes, então
nenhum teste depende de ter 7-Zip ou WinRAR instalado.

## 📌 Fora do escopo desta versão

Tradução para outros idiomas além de pt-BR, download automático de legendas,
ressincronização de tempo e glossário persistente entre episódios.

## 📜 Licença e créditos

Projeto pessoal. Nenhuma licença foi definida: todos os direitos reservados ao autor.

## 👤 Autor

**Heitor Boracine** — [@HeitorBoracine](https://github.com/HeitorBoracine)
