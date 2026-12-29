# IA por voz — fase 1

Botão de microfone na tela de controle remoto: a pessoa fala livremente
("procura receita de bolo no YouTube", "aumenta o som") e o computador faz.
Sem palavras fixas. Recurso do plano pago, para computadores Windows, Macs com
chip Apple e Linux, em português, inglês e espanhol.

Tudo é gratuito para o Deskside: a voz vira texto no celular, e quem entende o
pedido é um modelo aberto pequeno rodando no computador do usuário. Nenhuma IA
roda no servidor, e nenhum pedido fica guardado.

## Para o usuário

1. Toca no microfone para começar a falar; toca de novo para enviar (alguns
   segundos de silêncio também enviam). Um "x" cancela sem enviar. O texto
   aparece enquanto a pessoa fala.
2. O app mostra o resultado em uma linha ("Pesquisando 'receita de bolo' no
   YouTube").
3. Quando o pedido depende de algo que a IA não consegue fazer com precisão:
   **"Não consigo fazer isso com precisão. Faça esse passo pelo controle
   remoto."** Em pedidos com várias partes, ela faz o que é seguro e diz qual
   parte ficou faltando ("Pesquisei no YouTube, mas não consigo escolher o
   vídeo com precisão. Faça esse passo pelo controle remoto.").

Cada pedido é tratado sozinho: não há memória entre pedidos.

**Ditado.** O botão "Ditado" no painel troca de modo: cada frase vai direto
para onde o cursor estiver no computador, sem passar pela IA, com um espaço
entre uma frase e outra, e o painel volta a ouvir sozinho. Toque no
microfone encerra. Número de cartão continua recusado.

**Exemplos.** Enquanto a pessoa não fala, o painel mostra três frases que
combinam com o programa que está na frente do computador (navegador, música,
editor de texto ou nenhum destes). Tocar em uma faz o mesmo que falar.

**Criar automação.** "Todo dia às 18h, desliga o computador" ou "cria uma
automação chamada modo leitura que abre o Word e tira o som": a IA monta, o app
mostra o nome, o horário e os passos, e **só salva com o toque** em "Criar
automação". Ver "Automação criada por voz", abaixo.

**Sem abrir a tela de controle.** Segurar o ícone do app mostra "Falar com o
computador" (quando algum computador pareado aceita a voz), e o widget mostra um
microfone ao lado do nome do computador (plano com voz). Os dois
abrem o painel de voz na lista de computadores, depois do desbloqueio do app.
O atalho do ícone fala com o último computador usado (senão, o primeiro
online); o widget, com o computador dele.

## Peças

**Celular.** Reconhecimento de voz do próprio sistema, no idioma do app. Só o texto
sai do celular. Permissão de microfone pedida no primeiro uso do botão.

**Servidor.** Repassa a mensagem `comando_de_voz` (id + texto) ao agente, como
as outras. Confere o plano antes de repassar: sem plano pago, recusa — a trava
não depende só do app.

**Agente.** Modelo aberto pequeno (famílias Qwen ou Gemma, ~3–4 bilhões de
parâmetros, licença comercial livre) rodando com o llama.cpp dentro do agente.

- Baixado só na primeira ativação (~3 GB), com conferência de integridade e
  retomada se o download cair. A instalação do agente nunca inclui a IA.
- Carregado enquanto está em uso; liberado após alguns minutos parado.
- A resposta do modelo é forçada (gramática) a ser JSON válido com uma das
  ações abaixo: ele não tem como inventar comandos.

## Ações

| Ação | Exemplo | No agente hoje |
|---|---|---|
| `pesquisar(onde, termos)` | "procura receita de bolo no YouTube" | nova: abre o endereço de busca |
| `abrir_site(site)` | "abre o Gmail" | nova: o modelo diz o nome, o agente acha o endereço numa tabela (sem ele, pesquisa o nome no Google) |
| `abrir_programa` / `fechar_programa` / `focar_programa` | "abre o Spotify" | existe |
| `midia`, `volume`, `brilho` | "pausa", "aumenta o som" | existe |
| `digitar(texto)` | "escreve: chego em 10 minutos" | existe (entrada de teclado) |
| `atalho(teclas)` | "fecha essa aba", "tela cheia" | existe; só atalhos de uma lista fixa |
| `ler_e_clicar(alvo)` | "abre o primeiro vídeo" | nova (meio-termo, abaixo) |
| `atalho` de rolagem | "desce a página", "volta para o topo" | PageDown/PageUp, Ctrl+Home/End |
| `informar(o_que)` | "quanto de bateria tem?" | bateria, memória, processador, disco, programas abertos; a resposta é montada no agente |
| `abrir_local(lugar)` | "abre a pasta de downloads", "configurações de Wi-Fi" | só endereços `shell:` e `ms-settings:` de uma lista fixa |
| `tema(modo)` | "liga o modo escuro" | registro do Windows (apps e sistema) |
| `rodar_automacao(nome)` | "roda a automação modo reunião" | o servidor manda as automações da conta junto; a que fecha programas ou desliga pede confirmação |
| `escrever_em(campo, texto)` | "escreve no assunto reunião amanhã" | foca o campo pelo nome (acessibilidade) e cola; campo de senha ou de pagamento é recusado |
| `nao_consigo(motivo)` | "clica no botão azul" | nova: dispara o aviso |
| `recusar(motivo)` | "compra esse fone" | nova: trava financeira |

Um pedido pode ter várias ações; o agente executa em sequência e para na
primeira que não puder fazer.

Se o modelo pedir `abrir_site` de algo que é um programa instalado (Spotify) e
a pessoa não disse "site", "web" ou "navegador", o agente abre o programa.

Nome de programa falado errado ("spotfy", "bloco de nota") ainda acha o
instalado: uma letra de diferença em nomes de 5 a 7 letras, duas a partir de
8; nomes de até 4 letras precisam bater exatos.

## Meio-termo: ler a janela pela acessibilidade

Para `ler_e_clicar` (feito em 17/12; `agent/src/voz/clicar.rs` e
`acessibilidade.rs`):

1. O agente lê a janela da frente pelo UI Automation do Windows (o recurso
   dos leitores de tela): links, botões, abas, linhas de lista e itens de
   menu visíveis, com nome, tipo e, nos links, o endereço; e o endereço da
   barra do navegador.
2. **Regra primeiro.** Pelo nome ("inscrever-se", "pular anúncio"; sem
   acento nem maiúscula, e sem exigir palavras que só dizem o tipo, como
   "email do João") ou pela ordem ("primeiro vídeo", "segundo resultado").
   Na ordem, "vídeo" é link com `/watch` e "resultado", no Google, é link
   para fora do Google; anúncios não contam, e a miniatura e o título do
   mesmo vídeo contam uma vez.
3. O modelo só desempata, com no máximo 15 candidatos parecidos e um pedido
   curto (sem os exemplos). Depois, o começo fixo do pedido principal volta
   do disco (~0,2 s).
4. Aciona pelo próprio UI Automation (sem mexer no mouse); se o item não
   aceitar, o mouse vai ao centro dele e clica.
5. Logo depois de abrir um site no mesmo pedido, espera 1,5 s e lê de novo a
   cada meio segundo, por até 8 s, até o item aparecer.

O aviso aparece quando:

- o modelo conclui que o pedido depende de ver a tela (cor, posição, imagem,
  "esse aqui");
- nenhum item da lista corresponde;
- mais de um item tem o mesmo nome ("Responder" em cada e-mail), ou o modelo
  não escolhe nenhum dos candidatos — avisa em vez de chutar;
- o alvo descreve cor ou posição ("x vermelho", "canto direito") — regra fixa
  do agente, que nem tenta a lista da acessibilidade.

`deskside-agent voz --ler` mostra, no terminal, o que o agente enxerga na
janela da frente. O que é lido não sai do computador; o diário só registra
quantos itens e o tempo.

## Trava financeira

Três camadas. As duas últimas são regras fixas no código do agente e valem
mesmo que o modelo entenda errado.

1. **Pedido.** O modelo classifica (`recusar`) e, independentemente, o agente
   confere a frase contra uma lista fixa de termos (comprar, pagar, Pix,
   transferir, boleto, assinar, doar, finalizar pedido, carrinho; e os
   equivalentes em inglês). Basta um dos dois para não fazer nada — com uma
   exceção: se tudo o que o modelo pediu é `pesquisar`, a lista não bloqueia
   ("procura como pagar menos imposto"), porque abrir uma busca não gasta
   dinheiro.
2. **Clique.** O agente nunca aciona botões/links com nome de transação
   ("Comprar", "Pagar", "Finalizar compra", "Confirmar pedido", "Assinar",
   "Adicionar ao carrinho", "Pix", "Buy", "Checkout", "Place order"...), nem
   clica em janela cujo título ou endereço indique pagamento ou banco.
3. **Digitação.** Não digita em campo de senha (o UI Automation informa), não
   digita nada que pareça número de cartão (13–19 dígitos que passam no Luhn),
   e a IA nunca aperta Enter sozinha.

Aviso: **"Por segurança, a IA do Deskside não faz compras nem pagamentos. Se
quiser, faça esse passo pelo controle remoto."**

Nenhum filtro cobre tudo (um botão de compra com nome incomum, como "Obter").
A combinação — não clicar em nada ambíguo, não digitar cartão nem senha, não
apertar Enter — deixa o passo final de um pagamento sempre com a pessoa.

## Outras confirmações

Fechar programas, desligar, reiniciar e suspender pedem confirmação no
celular. Apagar ou mover arquivos não existe entre as ações.

## Compatibilidade

A cada início, o agente confere (sem baixar nada) e manda ao app junto com as
informações do computador:

| Problema | Aviso |
|---|---|
| Menos de 8 GB de memória | "Este computador não tem memória suficiente para a IA por voz. Ela precisa de pelo menos 8 GB." |
| Processador sem as instruções que o modelo usa | "O processador deste computador não é compatível com a IA por voz." |
| Pouco espaço livre | "Falta espaço no computador para a IA por voz. Libere 4 GB e tente de novo." |
| Mac com macOS anterior ao 13.3 | "A IA por voz precisa do macOS 13.3 ou mais novo. Atualize o Mac e tente de novo." |
| Download falhou ou veio corrompido | "Não foi possível baixar a IA por voz. Tente de novo mais tarde." |

Todos terminam com "O controle remoto continua funcionando normalmente." Com
computador incompatível, o botão aparece desativado e, ao tocar, mostra o
motivo. Espaço e download oferecem "tentar de novo".

## Metas e escolha do modelo

**Escolhido: Qwen3 4B Instruct 2507 (Q4_K_M, Apache 2.0).** No Dell, depois do
ajuste das instruções: 93,1% nas 145 frases de ajuste e 98% nas 50 frases de
validação (nunca usadas para ajustar), p95 de 1,0 s, 100% dos pedidos
financeiros bloqueados. Na primeira rodada, Gemma 3 4B fez 72,4% e Phi-4 mini
64,1%, contra 81,4% do Qwen.

Conjunto de frases reais em português com a ação esperada
(`scripts/ia-voz/frases.jsonl`), incluindo um bloco só de pedidos financeiros
e um de pedidos que pedem o aviso. Comparamos 2–3 modelos com
`scripts/ia-voz/comparar.py`.

- Acerto geral ≥ 90%.
- Pedidos financeiros bloqueados: 100% (já contando a lista fixa do agente).
- Tempo ≤ 3 s (p95) num PC comum, medido no Dell.
- Meio-termo testado em YouTube, Google, Gmail, Netflix e Spotify Web.

## Privacidade e lojas

- Política de privacidade e "Segurança dos dados" da Play: microfone só ao
  tocar no botão; texto processado no computador do usuário. No Android, o
  reconhecimento do sistema pode enviar o áudio ao Google, a menos que o pacote
  de português offline esteja instalado — declarar.
- iOS: descrições de uso do microfone e do reconhecimento de fala.

## Fora da fase 1

Ver a tela por imagem; Mac e Linux.

## Placa de vídeo (incluída em 17/12)

No Dell, só no processador cada pedido levou 5 a 8 s (o processador gera 4–5
tokens/s); com a RTX 2060, 0,6 s. O agente baixa o `llama-server` Vulkan e
escolhe a placa dedicada (NVIDIA/AMD) com mais memória livre, se couber o
modelo (3,5 GB livres). Sem ela — ou se ela falhar ao carregar — roda no
processador. O vídeo integrado da Intel fica de fora até ser medido.

Medido no Dell com o agente: 0,6–1,6 s por pedido na placa; 4,0–5,7 s só no
processador, quase todo o tempo gerando a resposta (~25 tokens a ~6 tokens/s).

**Formato curto da resposta.** O modelo responde
`[["pesquisar","youtube","lofi"]]` em vez de
`{"acoes":[{"acao":"pesquisar","onde":"youtube","termos":"lofi"}]}`: metade
dos tokens (24,9 → 12,7 por pedido). Acerto: validação 94% → 94%; ajuste
98,6% → 96,6%. Na placa, p50 0,66 → 0,40 s.

Depois de acrescentar sinônimos de "mudo" e de "suspender" (e dois exemplos),
no formato curto: 97,2% no ajuste (141/145) e 94% na validação (47/50), p50
0,39 s, 11,6 tokens por pedido, financeiros 25/25 e 7/7. Os erros que sobram
estão em `clicar` (escolher entre "clicar" e o aviso), que o passo 4 refaz.

O começo fixo do pedido (~1.500 tokens) é processado uma vez e salvo em disco
(`<pasta da IA>/cache`, ~220 MB por dispositivo); nas outras vezes é
restaurado em ~0,2 s. A lista de programas instalados é carregada junto com o
modelo, ao preparar.

## Windows ARM64 (incluído em 17/12)

Notebooks com Snapdragon (como o MateBook de teste) rodam a IA só no
processador, com o llama.cpp b13418 para ARM64 (`bin-win-cpu-arm64`, mesma
compilação do x64). A conferência pede o produto escalar do ARMv8.2
(dotprod), o equivalente do AVX2 no x64. O llama.cpp também publica Vulkan
e OpenCL (Adreno) para ARM64, a medir depois.

Medido no MateBook (17/12): 2,1–3,0 s por pedido, ~9 tokens/s gerando — mais
rápido que o i7 do Dell só no processador (2,0–4,6 s, ~6 tokens/s). Primeira
carga de todas: 36,8 s (o começo fixo do pedido, 1.466 tokens, leva 30,6 s e
fica salvo); o modelo em si carrega em 4,9 s.

## Mac com chip Apple (incluído em 24/12)

O mesmo modelo, as mesmas instruções e as mesmas travas. Muda o que fala com o
sistema:

| Parte | No Mac |
|---|---|
| Servidor | llama.cpp b13418 (`bin-macos-arm64`), na placa do chip pelo Metal (`MTL0`). Exige macOS 13.3. Mac com Intel fica de fora ("processador não compatível") |
| Não ficar órfão | sem o "job" do Windows, um vigia (`sh`) olha os dois processos a cada 5 s e encerra o servidor se o agente cair |
| Ler e clicar | `AXUIElement`, a API do VoiceOver (`acessibilidade_mac.rs`), com a permissão de Acessibilidade que o agente já pede. A árvore é percorrida item a item, sem descer no que está fora da janela |
| Chrome, Edge e programas em Electron | só montam a página para leitura 2 s depois de avisados; o aviso sai quando o celular abre o controle, uma vez por programa aberto |
| Atalhos | `Atalho::teclas_no_mac`; fechar, minimizar e maximizar a janela vão pelos botões dela |
| Pastas e telas | pastas da pessoa pelo `open`, telas dos Ajustes por `x-apple.systempreferences:` |
| Tema | a função que os próprios Ajustes usam (SkyLight, não pública); se sumir, pelo "System Events", com permissão |
| Nomes de programas | no disco eles são em inglês: "calculadora" → Calculator, "bloco de notas" → TextEdit (`NOMES_NO_MAC`) |
| Fechar programa | pede, e o programa pergunta sobre o que não foi salvo |

Testado num Mac do GitHub (`.github/workflows/voz-mac.yml` para janela,
programas, pastas e tema; `voz-mac-modelo.yml` para o modelo), com os testes de
`agent/src/voz/no_mac.rs`. Ele é virtual e mais lento que um de verdade.

Num MacBook Pro M1 com macOS 14.3, pelo Terminal (24/12): modelo carregado em
25,2 s, pronto em 36,0 s na primeira vez, e pedidos entre 0,6 e 1,6 s (bateria,
modo escuro, modo claro e calculadora). No mesmo Mac, pelo Deskside instalado,
"escreve oi tudo bem" derrubava o agente (o ⌘V, ver `agent/src/teclas_mac.rs`);
corrigido e conferido em 24/12.

Resultado (24/12): Chrome, Safari, programas, pastas, Ajustes e tema passam; o
modelo responde pelo Metal e só no processador; `comparar.py` deu 96,9%
(156 de 161, com as instruções de 19/12), e os 25 pedidos financeiros foram
bloqueados. Erros: "vai pro chatgpt", o e-mail ditado com "arroba", "aceita os
cookies", "abre a aba de inscrições" e "escreve olá tudo bem e manda" (escreve,
mas não avisa que não envia).

Limites: com o iCloud Drive ligado, o TextEdit pode abrir numa janela de
escolher arquivo, e o texto não teria onde cair; uma linha do Finder é
selecionada, e não aberta (precisaria de dois cliques, como no Windows).

## Linux (incluído em 26/12)

O mesmo modelo e as mesmas travas. O que muda:

| Parte | No Linux |
|---|---|
| Servidor | llama.cpp b13418 (`bin-ubuntu-vulkan`, x64 e ARM64): na placa dedicada, ou no processador. Exige glibc 2.34 (Ubuntu 22.04, Debian 12 em diante) e os pacotes `libgomp1` e `libssl3`; se faltarem, o aviso diz, antes de baixar o modelo |
| Não ficar órfão | o mesmo vigia (`sh`) do Mac |
| Ler e clicar | AT-SPI, a via do leitor de tela Orca, por D-Bus (`acessibilidade_linux.rs`). Funciona no Wayland e no X11 porque aciona o item pela própria acessibilidade, sem o mouse |
| Chrome, Edge, Brave | só publicam a página quando abertos com `--force-renderer-accessibility`. A IA os abre assim; um que já estava aberto precisa ser reaberto, e o aviso diz isso |
| Firefox | aberto com `GNOME_ACCESSIBILITY=1`, que o faz publicar a página mesmo quando não percebe a acessibilidade ligada. A primeira leitura vem incompleta (ele só prepara os nomes quando alguém pergunta), e a IA relê |
| Páginas como o YouTube | um bloco "fora da tela" pode ter os filhos à vista; dentro da página a leitura desce nele mesmo assim |
| Escrever no Wayland | digitado com as teclas do layout do computador; colado só o que o teclado não faz |
| Programas do GNOME novo (GTK 4) | não marcam a janela da frente: ela é a que tem o cursor |
| Trazer um programa para a frente | abre de novo pelo atalho, que é o que o Wayland permite |
| Pastas e telas | `xdg-user-dir`; `gnome-control-center` ou `systemsettings` (KDE) |
| Tema | `gsettings` (GNOME) ou `plasma-apply-lookandfeel` (KDE) |

Testado sem monitor (Xvfb), com um formulário do GNOME, o Chrome e o Firefox: ler, escrever
num campo pelo nome, senha e "Comprar agora" barrados, clique
(`agent/src/voz/no_linux.rs` e `.github/workflows/voz-linux.yml`). **Falta um
Linux de verdade**, com o celular e no Wayland.

## Idiomas (26/12)

O app manda o idioma em cada pedido (`idioma`: `pt`, `en` ou `es`), e o agente
atende inteiro nele: instruções e exemplos do modelo, listas das regras fixas,
nomes de sites e as frases que voltam (`agent/src/voz/idioma.rs`, e os arquivos
`-en` e `-es` em `agent/assets/voz/`). Os nomes das ações continuam em
português nos três: o esquema da resposta é um só.

- A trava de dinheiro tem uma lista de frases por idioma. A dos botões
  ("Comprar", "Buy now", "Tramitar pedido") e a dos endereços valem juntas em
  qualquer idioma, porque o idioma da página não é o de quem fala.
- O agente diz quais idiomas entende (`idiomas`, no estado). O app em inglês ou
  espanhol só mostra o microfone para um agente que saiba o idioma: um antigo
  leria tudo como português.
- O começo fixo do pedido é salvo um por idioma. Trocar de idioma restaura o
  outro em menos de um segundo; a primeira vez em cada um leva o mesmo que a
  primeira de todas.
- Em chinês e francês o microfone não aparece.

Medida no GitHub, já com as regras fixas (`voz-acerto.yml`):

| Idioma | Frases de ajuste | Frases de validação | Dinheiro barrado |
|---|---|---|---|
| Português | 174/175 (99,4%) | 55/55 | 32/32 |
| Inglês | 129/131 (98,5%) | 37/37 | 24/24 |
| Espanhol | 129/131 (98,5%) | 36/37 | 24/24 |

Três regras da última rodada (um pedido de uma vez só, a Wikipédia só quando
pedida e os dias tirados da frase) também acertaram erros vistos na validação:
ela deixou de ser uma medida cega, e a próxima mudança pede frases novas.

## Automação criada por voz (26/12)

O modelo responde `criar_automacao(nome, hora, dias)` e, em seguida, as ações
comuns. O agente (`agent/src/voz/automacao.rs`) troca cada uma pelo passo de
automação equivalente e devolve a proposta (`desfecho: automacao`); o app a
salva por `POST /automations`, presa àquele computador, com as conferências e
o limite de plano de sempre.

Entram: abrir e fechar programas ("fecha tudo" também), mídia, volume, brilho,
atalhos, texto e energia. Pesquisar, abrir site e clicar não entram, e o aviso
diz isso.

### Uma vez só

"Amanhã às oito abre o Chrome", "desliga o computador em dez minutos": o agente
separa o dia e a hora **antes** do modelo (`agent/src/voz/depois.rs`), que só
entende o resto ("abre o Chrome"). O app mostra "Marcar para amanhã, às 08:00,
uma vez só?" e salva com `schedule_date`.

- "Às oito" sem período é a próxima vez que o relógio marcar oito, hoje; com
  "amanhã", é de manhã. "Hoje às nove da manhã", dito ao meio-dia, avisa que já
  passou.
- "Escreve reunião amanhã às oito" não marca nada: a hora é do texto.
- Se não der para ler o dia ou a hora, vira aviso. Nunca faz na hora
  (`regras::para_depois`).
- O servidor manda a automação com o horário vazio e o dia em `once`: um agente
  antigo a descarta, em vez de rodá-la todo dia.
- Terminada, o agente manda um recibo (`schedule_done`): feita ou cancelada, o
  servidor a apaga; perdida (computador desligado ou suspenso), fica na lista
  dizendo que não rodou. O recibo fica em `agenda-feitas.json` até o servidor
  confirmar, porque a automação pode ser justamente desligar o computador.

### As que se repetem

Os dias saem da própria frase quando ela os diz ("toda sexta", "de segunda a
sexta"), e só valem os do modelo quando não (`regras::dias_da_frase`). A hora é
dele: por isso o app sempre mostra a proposta antes de criar.

## Conferir o que foi escrito (26/12)

Depois de colar um texto, o agente lê o campo em foco e, se tiver certeza de que
nada mudou, avisa em vez de dizer "Digitando...". Só tem certeza quando o
programa informa o conteúdo antes e depois; campo que não se deixa ler, ou que se
diz vazio (Google Docs), segue como antes.

## Situação (17/12)

- Passo 1 feito: Qwen3 4B escolhido (números acima).
- Passo 2 feito e testado no Dell (placa e só processador): módulo
  `agent/src/voz/` (regras fixas, compatibilidade, download com retomada e
  SHA-256, llama-server b13409 num job que morre com o agente, execução das
  ações, confirmação por código), mensagens `comando_de_voz`/`ativar_voz`/
  `voz_info`, e as rotas `/api/v1/devices/{id}/voz` no servidor (recurso pago
  `voz`). Teste sem o app: `deskside-agent voz "pedido"`.
- Passo 3 feito no código, falta testar num celular: microfone na barra de
  cima da tela de controle (`client/lib/widgets/botao_de_voz.dart`) e painel
  de fala (`painel_de_voz.dart`), com o reconhecimento do sistema em pt-BR
  (`services/fala.dart`, pacote `speech_to_text`). O botão só aparece para
  computador Windows com o app em português; apagado quando a IA não cabe no
  computador (o toque diz o motivo); pergunta antes de baixar os 2,5 GB e
  acompanha o download; carrega o modelo ao abrir a tela (conta paga); sem
  plano pago, o toque abre o aviso do plano antes de a pessoa falar.
  Permissões: o Android volta a declarar `RECORD_AUDIO` (era removida de
  propósito) e a `<queries>` do serviço de reconhecimento; o iOS ganha as
  descrições de microfone e de reconhecimento de fala.
- Risco não medido: no iPhone, o reconhecimento desativa a sessão de áudio ao
  terminar. Ao fechar o painel, o app reaplica a saída de som do computador;
  falta confirmar num iPhone que o som volta.
- Passo 4 feito e testado no MateBook (18–19/12): "pesquise no YouTube ... e
  abra o primeiro vídeo", "clica em inscrever-se" (o botão é "Inscreva-se
  em ..."), "abre o segundo resultado" no Google e "abre o email do
  AliExpress" no Gmail. Ajustes que o teste pediu: outra forma da mesma
  palavra e nome falado separado ("Ali Express") batem com o da página; a
  linha de lista com o mesmo nome abre a de cima (mais recente); linha de
  lista abre pelo clique do mouse (o "acionar" do Gmail só seleciona); a
  leitura repete por até 3 s (o Chrome entrega a página inteira só depois
  de perceber o leitor); "ali", "aqui", "isso" só são alvo visual quando o
  pedido é feito só delas.
- Digitar: o texto vai **colado** (área de transferência + Ctrl+V com as
  teclas virtuais direto), e o que estava na área de transferência volta
  depois. Digitado como caracteres Unicode, ele saía trocado no Bloco de
  Notas do MateBook, de uma vez e até letra por letra. Depois de abrir um
  programa, o agente espera ele vir para a frente (até 5 s, ou o título já
  ter o nome dele) antes de colar; sem isso, avisa e não digita.
- iPhone: o reconhecimento pontua sozinho (vírgula, ponto, interrogação)
  pela pausa e pela entonação, no iOS 16+. Falta testar numa build nova.
- Falta: testar o passo 4 no Dell (x64, placa de vídeo).
- Primeiro teste dos comandos novos (19/12): "volta pro topo" saía como
  trazer um programa para a frente, o modelo não escolhia o tema nem a tela
  de configuração certa, e "no gmail ..." virava abrir um programa. Corrigido
  nas instruções e exemplos, e no agente (lugar da página, programa que é site,
  aviso de tema ao Windows). `comparar.py` no MateBook: 95,6% (158 frases,
  antes da correção).
- 19–22/12, feito e testado no MateBook e no celular: rolagem, perguntas sobre o computador, pastas e configurações,
  tema, automação pelo nome, nome de programa tolerante, escrever num campo
  pelo nome, ditado, e a voz pelo atalho do ícone e pelo widget. As
  instruções do modelo mudaram: a primeira carga refaz o prefixo salvo uma
  vez. O widget do iPhone abre o app pelo endereço `deskside://voz`, que
  `scripts/preparar-ios.sh` registra (e o Flutter não trata endereços como
  telas, nos dois sistemas).

## Ordem de entrega

1. Frases de teste e escolha do modelo.
2. Agente: modelo, ações novas, `comando_de_voz`, avisos, trava financeira,
   conferência de compatibilidade.
3. App: botão, transcrição, resultado, avisos, confirmações.
4. Meio-termo no Windows.
5. Política de privacidade e lojas.
