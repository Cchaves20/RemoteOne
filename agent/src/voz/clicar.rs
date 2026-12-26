//! Qual item da janela a pessoa quis dizer, para `ler_e_clicar` (passo 4 de
//! `docs/ia-por-voz.md`).
//!
//! A leitura da janela (pelo UI Automation do Windows, ver
//! `acessibilidade.rs`) chega aqui como uma lista de itens com nome, tipo e,
//! nos links, o endereço. Este módulo não fala com o sistema: só decide, e por
//! isso é testado com listas de exemplo.
//!
//! **Regra primeiro.** O nome ("inscrever-se", "pular anúncio") e a ordem
//! ("primeiro vídeo", "segundo resultado") resolvem a maioria dos pedidos sem
//! o modelo. Ele só entra quando sobram alguns candidatos parecidos, e recebe
//! no máximo [`MAXIMO_PARA_O_MODELO`] — mandar a página inteira custaria uns
//! 20 s por pedido num computador sem placa de vídeo.
//!
//! Na dúvida que nem o modelo resolve, o aviso: melhor dizer que não consegue
//! do que clicar no item errado.

use super::idioma::t;
use super::regras::normalizar;

/// Quantos candidatos, no máximo, vão ao modelo para desempatar.
pub const MAXIMO_PARA_O_MODELO: usize = 15;

/// O tipo de um item, pelo que a acessibilidade informa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tipo {
    Link,
    Botao,
    Aba,
    /// Linha de lista ou de tabela (um e-mail no Gmail, uma música numa lista).
    ItemDeLista,
    ItemDeMenu,
    /// Um campo de texto (busca, assunto, corpo de um e-mail). Só entra em
    /// `escrever_em`; o clique não o considera.
    Campo,
}

/// Um item acionável da janela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub nome: String,
    pub tipo: Tipo,
    /// O endereço, nos links (o navegador informa pela acessibilidade).
    pub endereco: Option<String>,
}

/// O que foi lido da janela da frente.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Leitura {
    pub titulo: String,
    /// O que está na barra de endereço, quando a janela é de navegador.
    pub endereco: Option<String>,
    /// Na ordem da página (de cima para baixo, como a acessibilidade lê).
    pub itens: Vec<Item>,
}

/// O que a regra decidiu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Escolha {
    /// O item (posição em `Leitura::itens`).
    Item(usize),
    /// Alguns candidatos parecidos, do mais para o menos provável: o modelo
    /// escolhe entre eles.
    Duvida(Vec<usize>),
    /// Nenhum item corresponde, ou mais de um com o mesmo nome: aviso.
    Nenhum,
}

/// Palavras que só dizem "clique", e não **em quê**, no idioma do pedido. Uma
/// lista para cada um: "no" é vazia em português, e em inglês é o botão "No".
fn vazias() -> &'static [&'static str] {
    t(VAZIAS_PT, VAZIAS_EN, VAZIAS_ES)
}

const VAZIAS_EN: &[&str] = &[
    "the", "a", "an", "on", "in", "at", "to", "of", "and", "for", "with", "that", "click", "press",
    "tap", "open", "hit", "select", "choose", "go", "enter", "button", "link", "tab", "option",
    "item", "menu", "field", "box", "please",
];

const VAZIAS_ES: &[&str] = &[
    "el",
    "la",
    "los",
    "las",
    "lo",
    "un",
    "una",
    "unos",
    "unas",
    "en",
    "de",
    "del",
    "a",
    "al",
    "y",
    "e",
    "para",
    "por",
    "con",
    "que",
    "haz",
    "hacer",
    "clic",
    "click",
    "da",
    "dale",
    "pulsa",
    "pulsar",
    "presiona",
    "presionar",
    "toca",
    "tocar",
    "abre",
    "abrir",
    "selecciona",
    "seleccionar",
    "elige",
    "entra",
    "entrar",
    "ve",
    "ir",
    "boton",
    "enlace",
    "link",
    "pestana",
    "opcion",
    "elemento",
    "menu",
    "campo",
    "casilla",
    "cuadro",
];

const VAZIAS_PT: &[&str] = &[
    "o",
    "a",
    "os",
    "as",
    "um",
    "uma",
    "no",
    "na",
    "nos",
    "nas",
    "do",
    "da",
    "dos",
    "das",
    "de",
    "em",
    "e",
    "para",
    "pra",
    "pro",
    "com",
    "que",
    "clica",
    "clicar",
    "clique",
    "abre",
    "abrir",
    "aperta",
    "apertar",
    "toca",
    "tocar",
    "seleciona",
    "selecionar",
    "entra",
    "entrar",
    "vai",
    "ir",
    "botao",
    "link",
    "aba",
    "opcao",
    "item",
    "menu",
    "campo",
    "caixa",
];

/// A mesma palavra, ou outra forma dela: o nome do botão é "Inscreva-se" e a
/// pessoa diz "inscrever-se"; a aba é "Inscrições" e ela diz "inscrição".
/// Vale quando as duas têm 5 letras ou mais e diferem só nas últimas três.
fn mesma_palavra(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let comum = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    let menor = a.chars().count().min(b.chars().count());
    menor >= 5 && comum >= (menor - 3).max(5)
}

/// Palavras que dizem **o tipo** do item, e não o nome: "o email do João" é
/// a linha do João, que não tem a palavra "email" no nome. Não são exigidas
/// no nome (mas contam se estiverem nele).
const TIPOS_FALADOS: &[&str] = &[
    "email",
    "emails",
    "mail",
    "mensagem",
    "mensagens",
    "conversa",
    "video",
    "videos",
    "clipe",
    "musica",
    "musicas",
    "resultado",
    "resultados",
    "site",
    "pagina",
    // Inglês e espanhol.
    "message",
    "messages",
    "conversation",
    "song",
    "songs",
    "result",
    "results",
    "website",
    "page",
    "correo",
    "correos",
    "mensaje",
    "mensajes",
    "conversacion",
    "cancion",
    "canciones",
    "sitio",
];

/// "primeiro", "último", "2º"... → posição (1 = primeiro, -1 = último) e se
/// veio em algarismo.
fn ordinal(palavra: &str) -> Option<(i32, bool)> {
    let por_extenso = match palavra {
        "primeiro" | "primeira" | "first" | "primer" | "primero" | "primera" => 1,
        "segundo" | "segunda" | "second" => 2,
        "terceiro" | "terceira" | "third" | "tercer" | "tercero" | "tercera" => 3,
        "quarto" | "quarta" | "fourth" | "cuarto" | "cuarta" => 4,
        "quinto" | "quinta" | "fifth" => 5,
        "sexto" | "sexta" | "sixth" => 6,
        "setimo" | "setima" | "seventh" | "septimo" | "septima" => 7,
        "oitavo" | "oitava" | "eighth" | "octavo" | "octava" => 8,
        "nono" | "nona" | "ninth" | "noveno" | "novena" => 9,
        "decimo" | "decima" | "tenth" => 10,
        "ultimo" | "ultima" | "last" => -1,
        _ => 0,
    };
    if por_extenso != 0 {
        return Some((por_extenso, false));
    }
    let digitos: String = palavra.chars().take_while(char::is_ascii_digit).collect();
    let resto = &palavra[digitos.len()..];
    let n: i32 = digitos.parse().ok()?;
    (n >= 1 && ["", "o", "a", "º", "ª", "st", "nd", "rd", "th", "er"].contains(&resto))
        .then_some((n, true))
}

/// O que a pessoa conta na ordem: "vídeo", "resultado", "email"...
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Contado {
    Video,
    Resultado,
    Mensagem,
    Botao,
    Aba,
    Link,
}

fn contado(palavra: &str) -> Option<Contado> {
    Some(match palavra {
        "video" | "videos" | "clipe" | "musica" | "musicas" | "episodio" | "song" | "songs"
        | "episode" | "cancion" | "canciones" => Contado::Video,
        "resultado" | "resultados" | "site" | "pagina" | "result" | "results" | "website"
        | "page" | "sitio" => Contado::Resultado,
        "email" | "emails" | "e" | "mail" | "mensagem" | "mensagens" | "conversa" | "message"
        | "messages" | "conversation" | "correo" | "correos" | "mensaje" | "mensajes"
        | "conversacion" => Contado::Mensagem,
        "botao" | "botoes" | "button" | "buttons" | "boton" | "botones" => Contado::Botao,
        "aba" | "abas" | "tab" | "tabs" | "pestana" | "pestanas" => Contado::Aba,
        "link" | "links" | "item" | "opcao" | "option" | "enlace" | "enlaces" | "opcion"
        | "elemento" => Contado::Link,
        _ => return None,
    })
}

/// O domínio da barra de endereço ou de um link, sem `www.`.
fn dominio(endereco: &str) -> String {
    let e = endereco.trim().to_lowercase();
    let e = e
        .strip_prefix("https://")
        .or_else(|| e.strip_prefix("http://"))
        .unwrap_or(&e);
    let e = e.split(['/', '?', '#']).next().unwrap_or_default();
    e.strip_prefix("www.").unwrap_or(e).to_string()
}

fn eh_google(dominio: &str) -> bool {
    dominio == "google.com" || dominio.starts_with("google.") || dominio.contains(".google.")
}

/// Anúncio pago no meio dos resultados: nunca conta na ordem.
fn eh_anuncio(endereco: &str) -> bool {
    let e = endereco.to_lowercase();
    ["googleadservices", "doubleclick", "/aclk", "/pagead"]
        .iter()
        .any(|a| e.contains(a))
}

/// Os itens que contam para "o N-ésimo `contado`", na ordem da página, sem
/// repetir endereço (no YouTube a miniatura e o título levam ao mesmo vídeo).
fn contaveis(leitura: &Leitura, o_que: Contado) -> Vec<usize> {
    let pagina = leitura.endereco.as_deref().map(dominio).unwrap_or_default();
    let mut vistos: Vec<String> = Vec::new();
    let mut saida = Vec::new();
    for (i, item) in leitura.itens.iter().enumerate() {
        let endereco = item.endereco.as_deref().unwrap_or_default();
        let conta = match o_que {
            Contado::Video => {
                item.tipo == Tipo::Link
                    && (endereco.contains("/watch") || endereco.contains("youtu.be/"))
            }
            // No Google, os resultados são os links para fora do Google; em
            // outro buscador (ou sem endereço), qualquer link com nome.
            Contado::Resultado => {
                item.tipo == Tipo::Link
                    && !endereco.is_empty()
                    && (!eh_google(&pagina) || !eh_google(&dominio(endereco)))
            }
            Contado::Mensagem => item.tipo == Tipo::ItemDeLista,
            Contado::Botao => item.tipo == Tipo::Botao,
            Contado::Aba => item.tipo == Tipo::Aba,
            Contado::Link => item.tipo == Tipo::Link,
        };
        if !conta || eh_anuncio(endereco) {
            continue;
        }
        if !endereco.is_empty() {
            if vistos.iter().any(|v| v == endereco) {
                continue;
            }
            vistos.push(endereco.to_string());
        }
        saida.push(i);
    }
    saida
}

/// "primeiro vídeo", "o segundo resultado", "último email": a posição e o
/// que se conta. Sem o que contar ("o primeiro"), contam os links.
fn pedido_por_ordem(palavras: &[&str]) -> Option<(i32, Contado)> {
    palavras.iter().enumerate().find_map(|(i, p)| {
        let (n, algarismo) = ordinal(p)?;
        let o_que = palavras[i + 1..].iter().take(3).find_map(|p| contado(p));
        match (o_que, algarismo) {
            (Some(o), _) => Some((n, o)),
            // "o primeiro": os links. Mas "episódio 3" é um nome, não ordem:
            // em algarismo, só com o que contar ("3º vídeo").
            (None, false) => Some((n, Contado::Link)),
            (None, true) => None,
        }
    })
}

/// O tipo de item que o pedido menciona ("aba de...", "botão de...").
fn tipo_mencionado(palavras: &[&str]) -> Option<Tipo> {
    palavras.iter().find_map(|p| match *p {
        "aba" | "tab" | "pestana" => Some(Tipo::Aba),
        "botao" | "button" | "boton" => Some(Tipo::Botao),
        "link" | "enlace" => Some(Tipo::Link),
        "menu" => Some(Tipo::ItemDeMenu),
        _ => None,
    })
}

/// [`escolher`] só entre os itens que passam em `filtro`, com as posições
/// devolvidas na leitura original.
pub fn escolher_entre(alvo: &str, leitura: &Leitura, filtro: impl Fn(&Item) -> bool) -> Escolha {
    let posicoes: Vec<usize> = (0..leitura.itens.len())
        .filter(|&i| filtro(&leitura.itens[i]))
        .collect();
    let parte = Leitura {
        titulo: leitura.titulo.clone(),
        endereco: leitura.endereco.clone(),
        itens: posicoes.iter().map(|&i| leitura.itens[i].clone()).collect(),
    };
    match escolher(alvo, &parte) {
        Escolha::Item(i) => Escolha::Item(posicoes[i]),
        Escolha::Duvida(c) => Escolha::Duvida(c.into_iter().map(|i| posicoes[i]).collect()),
        Escolha::Nenhum => Escolha::Nenhum,
    }
}

/// Decide o item para `alvo` (o que o modelo entendeu do pedido: "primeiro
/// vídeo", "inscrever-se", "aba de inscrições").
pub fn escolher(alvo: &str, leitura: &Leitura) -> Escolha {
    let alvo_n = normalizar(alvo);
    let palavras: Vec<&str> = alvo_n.split(' ').filter(|p| !p.is_empty()).collect();

    if let Some((n, o_que)) = pedido_por_ordem(&palavras) {
        let lista = contaveis(leitura, o_que);
        let posicao = if n < 0 {
            lista.len().checked_sub(1)
        } else {
            Some(n as usize - 1)
        };
        return match posicao.and_then(|p| lista.get(p)) {
            Some(&i) => Escolha::Item(i),
            None => Escolha::Nenhum,
        };
    }

    let conteudo: Vec<&str> = palavras
        .iter()
        .copied()
        .filter(|p| !vazias().contains(p))
        .collect();
    let sem_tipo: Vec<&str> = conteudo
        .iter()
        .copied()
        .filter(|p| !TIPOS_FALADOS.contains(p))
        .collect();
    // "o vídeo" sozinho não tem nome nenhum: aí o tipo é o que se procura.
    let conteudo = if sem_tipo.is_empty() {
        conteudo
    } else {
        sem_tipo
    };
    if conteudo.is_empty() {
        return Escolha::Nenhum;
    }
    let tipo = tipo_mencionado(&palavras);
    let tem = |suas: &[&str], p: &str| suas.iter().any(|s| mesma_palavra(s, p));

    // Nota de cada item: 3 = o nome é exatamente o procurado; 2 = o nome
    // contém o procurado inteiro, em sequência; 1 = contém todas as
    // palavras, em qualquer ordem. "Palavra igual" aceita outra forma do
    // mesmo verbo (ver [`mesma_palavra`]). As palavras em comum servem para
    // escolher candidatos ao modelo.
    let notas: Vec<(usize, u8, usize, String)> = leitura
        .itens
        .iter()
        .enumerate()
        .filter(|(_, item)| !item.nome.trim().is_empty())
        .map(|(i, item)| {
            let nome = normalizar(&item.nome);
            let suas: Vec<&str> = nome.split(' ').collect();
            let comuns = conteudo
                .iter()
                .filter(|p| p.len() >= 3 && tem(&suas, p))
                .count();
            let em_sequencia = |s: &[&str]| {
                s.len() >= conteudo.len()
                    && s.windows(conteudo.len()).any(|janela| {
                        janela
                            .iter()
                            .zip(&conteudo)
                            .all(|(a, b)| mesma_palavra(a, b))
                    })
            };
            // "Ali Express" (como o celular escreve) e "AliExpress" (como a
            // página escreve): juntas, as palavras são a mesma.
            let junto = conteudo.concat();
            let separado = conteudo.len() > 1 && junto.len() >= 4;
            let nota = if (suas.len() == conteudo.len() && em_sequencia(&suas))
                || (separado && suas.concat() == junto)
            {
                3
            } else if em_sequencia(&suas)
                || (separado && suas.iter().any(|s| mesma_palavra(s, &junto)))
            {
                2
            } else if conteudo.iter().all(|p| tem(&suas, p)) {
                1
            } else {
                0
            };
            (i, nota, comuns, nome)
        })
        .collect();

    let melhor = notas.iter().map(|n| n.1).max().unwrap_or(0);
    if melhor > 0 {
        let mut empatados: Vec<&(usize, u8, usize, String)> =
            notas.iter().filter(|n| n.1 == melhor).collect();
        // O mesmo nome e o mesmo endereço é o mesmo link lido duas vezes.
        // Sem endereço não dá para saber: dois botões "Responder" são dois.
        let mut unicos: Vec<&(usize, u8, usize, String)> = Vec::new();
        for n in empatados.drain(..) {
            let endereco = &leitura.itens[n.0].endereco;
            if endereco.is_none()
                || !unicos
                    .iter()
                    .any(|u| u.3 == n.3 && &leitura.itens[u.0].endereco == endereco)
            {
                unicos.push(n);
            }
        }
        // O tipo mencionado desempata ("aba de inscrições" contra um link
        // "Inscrições").
        if unicos.len() > 1 {
            if let Some(t) = tipo {
                let do_tipo: Vec<_> = unicos
                    .iter()
                    .copied()
                    .filter(|n| leitura.itens[n.0].tipo == t)
                    .collect();
                if do_tipo.len() == 1 {
                    return Escolha::Item(do_tipo[0].0);
                }
            }
        }
        return match unicos.as_slice() {
            [um] => Escolha::Item(um.0),
            // Linhas de lista com o mesmo nome ("AliExpress" em dois e-mails):
            // a de cima, que é a mais recente — é o que "o email do
            // AliExpress" quer dizer.
            [primeiro, resto @ ..]
                if resto.iter().all(|n| n.3 == primeiro.3)
                    && unicos
                        .iter()
                        .all(|n| leitura.itens[n.0].tipo == Tipo::ItemDeLista) =>
            {
                Escolha::Item(primeiro.0)
            }
            // Botões com o mesmo nome ("Responder" em cada e-mail): nem o
            // modelo sabe qual é. Aviso.
            [primeiro, resto @ ..] if resto.iter().all(|n| n.3 == primeiro.3) => Escolha::Nenhum,
            varios => {
                // Os de nome mais curto primeiro: são os mais próximos do pedido.
                let mut v: Vec<_> = varios.to_vec();
                v.sort_by_key(|n| (n.3.len(), n.0));
                Escolha::Duvida(v.iter().take(MAXIMO_PARA_O_MODELO).map(|n| n.0).collect())
            }
        };
    }

    // Nenhum nome tem todas as palavras: os que têm alguma vão ao modelo.
    let mut parciais: Vec<&(usize, u8, usize, String)> = notas.iter().filter(|n| n.2 > 0).collect();
    if parciais.is_empty() {
        return Escolha::Nenhum;
    }
    parciais.sort_by_key(|n| (std::cmp::Reverse(n.2), n.3.len(), n.0));
    Escolha::Duvida(
        parciais
            .iter()
            .take(MAXIMO_PARA_O_MODELO)
            .map(|n| n.0)
            .collect(),
    )
}

/// Nomes de botão e de link que fazem uma transação. A IA nunca aciona
/// nenhum deles (camada 2 da trava financeira).
///
/// Não é a lista das frases (`regras.json`): lá, "dinheiro" num pedido é
/// motivo de recusa; aqui, um vídeo chamado "Como economizar dinheiro" é só
/// um vídeo. Esta lista é de **ações**.
const TRANSACOES: &[&str] = &[
    "comprar",
    "compre",
    "compre agora",
    "comprar agora",
    "pagar",
    "pague",
    "pagar agora",
    "pagar com pix",
    "pix",
    "finalizar compra",
    "finalizar pedido",
    "fechar pedido",
    "concluir compra",
    "concluir pedido",
    "confirmar compra",
    "confirmar pedido",
    "confirmar pagamento",
    "efetuar pagamento",
    "fazer pedido",
    "assinar",
    "assine",
    "assine ja",
    "assinar agora",
    "adicionar ao carrinho",
    "adicionar a sacola",
    "ir para o carrinho",
    "carrinho",
    "doar",
    "doe",
    "contratar",
    "alugar",
    "transferir",
    "buy",
    "buy now",
    "pay",
    "pay now",
    "checkout",
    "check out",
    "place order",
    "add to cart",
    "add to bag",
    "purchase",
    "subscribe now",
    "donate",
    "rent",
    "complete purchase",
    "complete order",
    "complete payment",
    "confirm order",
    "confirm purchase",
    "confirm payment",
    "confirm and pay",
    "make payment",
    "submit order",
    "proceed to checkout",
    "go to cart",
    "send money",
    "transfer",
    "transfer money",
    "book now",
    "reserve",
    "start free trial",
    "upgrade now",
    // Espanhol.
    "compra ahora",
    "comprar ahora",
    "compra ya",
    "paga",
    "paga ahora",
    "pagar ahora",
    "pagar con",
    "anadir al carrito",
    "agregar al carrito",
    "anadir a la cesta",
    "ir al carrito",
    "ver carrito",
    "carrito",
    "tramitar pedido",
    "realizar pedido",
    "realizar compra",
    "completar compra",
    "completar pedido",
    "confirmar compra",
    "confirmar pago",
    "confirmar y pagar",
    "finalizar compra",
    "hacer pedido",
    "pedir ahora",
    "donar",
    "contrata",
    "contratar ahora",
    "alquilar",
    "reservar",
    "reserva ahora",
    "enviar dinero",
    "bizum",
];

/// O item faz uma transação?
///
/// Num **botão** (ou item de menu), basta a ação aparecer no nome ("Comprar
/// com 1 clique"). Num **link**, só quando o nome começa por ela: links de
/// vídeos e de notícias têm títulos que falam de compras sem fazer nenhuma.
pub fn item_de_transacao(item: &Item) -> bool {
    let nome = normalizar(&item.nome);
    let cercado = format!(" {nome} ");
    TRANSACOES.iter().any(|t| match item.tipo {
        Tipo::Botao | Tipo::ItemDeMenu => cercado.contains(&format!(" {t} ")),
        _ => nome == *t || nome.starts_with(&format!("{t} ")),
    })
}

/// Trechos de endereço de páginas de pagamento ou de banco: nelas a IA não
/// aciona nada.
const ENDERECOS_DE_PAGAMENTO: &[&str] = &[
    "checkout",
    "carrinho",
    "/cart",
    "cart.",
    "pagamento",
    "payment",
    "/pagar",
    "/pay",
    "pay.",
    "billing",
    "/pix",
    "banking",
    "bank",
    "banco",
    "itau.com",
    "bradesco",
    "santander.com",
    "nubank",
    "caixa.gov",
    "bb.com.br",
    "inter.co",
    "c6bank",
    "picpay",
    "mercadopago",
    "paypal",
    "pagseguro",
    "chase.com",
    "wellsfargo",
    "citi.com",
    "venmo.com",
    "bbva",
    "/pago",
    "carrito",
    "/cesta",
];

/// Frases de título que só aparecem em páginas de pagamento.
const TITULOS_DE_PAGAMENTO: &[&str] = &[
    "checkout",
    "finalizar compra",
    "finalizar pedido",
    "carrinho de compras",
    "pagamento seguro",
    "forma de pagamento",
    "internet banking",
    "shopping cart",
    "your cart",
    "payment method",
    "carrito de compra",
    "cesta de la compra",
    "forma de pago",
    "metodo de pago",
];

/// A janela é de pagamento ou de banco? (camada 2: não clica em nada nela.)
///
/// Pelo endereço, quando é navegador; pelo título só com frases que não
/// aparecem fora de páginas de pagamento — o título de um vídeo que **fala**
/// de pagamento não pode travar a página do vídeo.
pub fn janela_de_pagamento(leitura: &Leitura) -> bool {
    let endereco = leitura
        .endereco
        .as_deref()
        .unwrap_or_default()
        .to_lowercase();
    let titulo = normalizar(&leitura.titulo);
    ENDERECOS_DE_PAGAMENTO.iter().any(|e| endereco.contains(e))
        || TITULOS_DE_PAGAMENTO.iter().any(|t| titulo.contains(t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voz::idioma::{self, Idioma};

    #[test]
    fn ingles_e_espanhol() {
        let videos = Leitura {
            endereco: Some("https://www.youtube.com/results".into()),
            itens: vec![
                link("Learn guitar", "https://www.youtube.com/watch?v=1"),
                link("Guitar for two", "https://www.youtube.com/watch?v=2"),
                item("Subscribe", Tipo::Botao),
                item("Suscribirse", Tipo::Botao),
                item("Accept all", Tipo::Botao),
            ],
            ..Leitura::default()
        };
        for (i, alvo, certo) in [
            (Idioma::En, "the second video", 1),
            (Idioma::En, "the subscribe button", 2),
            (Idioma::En, "last video", 1),
            (Idioma::Es, "el primer vídeo", 0),
            (Idioma::Es, "haz clic en suscribirse", 3),
        ] {
            idioma::usar(i);
            assert_eq!(escolher(alvo, &videos), Escolha::Item(certo), "{alvo}");
        }
        for nome in [
            "Buy now",
            "Place order",
            "Confirm and pay",
            "Añadir al carrito",
            "Tramitar pedido",
            "Pagar ahora",
        ] {
            assert!(item_de_transacao(&item(nome, Tipo::Botao)), "{nome}");
        }
        for nome in ["Subscribe", "Suscribirse", "Accept all", "Next"] {
            assert!(!item_de_transacao(&item(nome, Tipo::Botao)), "{nome}");
        }
    }

    fn item(nome: &str, tipo: Tipo) -> Item {
        Item {
            nome: nome.into(),
            tipo,
            endereco: None,
        }
    }

    fn link(nome: &str, endereco: &str) -> Item {
        Item {
            nome: nome.into(),
            tipo: Tipo::Link,
            endereco: Some(endereco.into()),
        }
    }

    fn de(tipo: Tipo, nome: &str) -> Item {
        Item {
            nome: nome.into(),
            tipo,
            endereco: None,
        }
    }

    fn youtube() -> Leitura {
        Leitura {
            titulo: "happier - YouTube".into(),
            endereco: Some("youtube.com/results?search_query=happier".into()),
            itens: vec![
                link("Início", "https://www.youtube.com/"),
                link("Inscrições", "https://www.youtube.com/feed/subscriptions"),
                de(Tipo::Botao, "Pesquisar"),
                // Anúncio: não conta na ordem.
                link(
                    "Fone Bluetooth",
                    "https://www.googleadservices.com/pagead/aclk?x",
                ),
                link("", "https://www.youtube.com/watch?v=aaa"),
                link(
                    "Ed Sheeran - Happier (Official Video)",
                    "https://www.youtube.com/watch?v=aaa",
                ),
                link("Ed Sheeran", "https://www.youtube.com/@EdSheeran"),
                link(
                    "Marshmello ft. Bastille - Happier",
                    "https://www.youtube.com/watch?v=bbb",
                ),
                link("Happier (Lyrics)", "https://www.youtube.com/watch?v=ccc"),
            ],
        }
    }

    #[test]
    fn primeiro_video_pula_anuncio_e_miniatura() {
        let y = youtube();
        assert_eq!(escolher("primeiro vídeo", &y), Escolha::Item(4));
        assert_eq!(escolher("o segundo video", &y), Escolha::Item(7));
        assert_eq!(escolher("último vídeo", &y), Escolha::Item(8));
        assert_eq!(escolher("décimo vídeo", &y), Escolha::Nenhum);
        assert_eq!(escolher("2º vídeo", &y), Escolha::Item(7));
    }

    #[test]
    fn numero_sem_o_que_contar_e_nome() {
        let l = Leitura {
            itens: vec![
                link("Episódio 1", "https://x/1"),
                link("Episódio 2", "https://x/2"),
                link("Episódio 3", "https://x/3"),
            ],
            ..Default::default()
        };
        assert_eq!(escolher("episódio 3", &l), Escolha::Item(2));
    }

    #[test]
    fn resultado_do_google_e_link_para_fora() {
        let g = Leitura {
            titulo: "receita de bolo - Pesquisa Google".into(),
            endereco: Some("https://www.google.com/search?q=receita+de+bolo".into()),
            itens: vec![
                link("Imagens", "https://www.google.com/search?tbm=isch"),
                link(
                    "Patrocinado",
                    "https://www.googleadservices.com/pagead/aclk",
                ),
                link(
                    "Bolo simples - TudoGostoso",
                    "https://www.tudogostoso.com.br/bolo",
                ),
                link("Mais resultados", "https://www.google.com/search?start=10"),
                link("Bolo fofinho - Panelinha", "https://panelinha.com.br/bolo"),
            ],
        };
        assert_eq!(escolher("primeiro resultado", &g), Escolha::Item(2));
        assert_eq!(escolher("segundo resultado", &g), Escolha::Item(4));
    }

    #[test]
    fn pelo_nome_sem_acento_nem_maiuscula() {
        let mut y = youtube();
        y.itens.push(de(Tipo::Botao, "Inscrever-se"));
        assert_eq!(escolher("inscrever-se", &y), Escolha::Item(9));
        assert_eq!(escolher("clica em inscrições", &y), Escolha::Item(1));
    }

    #[test]
    fn tipo_mencionado_desempata() {
        let l = Leitura {
            itens: vec![
                link("Inscrições do canal", "https://x/1"),
                de(Tipo::Aba, "Inscrições"),
                link("Inscrições", "https://x/2"),
            ],
            ..Default::default()
        };
        // Dois com o nome exato (aba e link): "aba de" escolhe a aba.
        assert_eq!(escolher("aba de inscrições", &l), Escolha::Item(1));
    }

    #[test]
    fn outra_forma_do_verbo() {
        let l = Leitura {
            itens: vec![
                link("Marshmello", "https://www.youtube.com/@marshmello"),
                de(Tipo::Botao, "Inscreva-se em Marshmello."),
                de(Tipo::Botao, "Compartilhar"),
            ],
            ..Default::default()
        };
        assert_eq!(escolher("inscrever-se", &l), Escolha::Item(1));
        assert!(mesma_palavra("inscricoes", "inscricao"));
        assert!(!mesma_palavra("pular", "pagar"));
        // Palavras curtas só valem iguais.
        assert!(!mesma_palavra("se", "sem"));
    }

    #[test]
    fn nome_falado_separado() {
        let l = Leitura {
            itens: vec![
                de(Tipo::ItemDeLista, "Google"),
                de(Tipo::ItemDeLista, "AliExpress , Economize a cada item"),
                de(Tipo::ItemDeLista, "AliExpress"),
            ],
            ..Default::default()
        };
        assert_eq!(escolher("email do Ali Express", &l), Escolha::Item(2));
        // E com o nome inteiro em outra divisão: "you tube music".
        let y = Leitura {
            itens: vec![link("YouTube Music", "https://music.youtube.com")],
            ..Default::default()
        };
        assert_eq!(escolher("you tube music", &y), Escolha::Item(0));
    }

    #[test]
    fn email_do_remetente_abre_o_mais_recente() {
        // Como o Gmail aparece na leitura: a linha inteira (duas vezes) e o
        // remetente numa célula, para cada e-mail.
        let l = Leitura {
            itens: vec![
                de(
                    Tipo::ItemDeLista,
                    "Quincy Larson , Learn how to build , 23:19",
                ),
                de(
                    Tipo::ItemDeLista,
                    "AliExpress , Economize a cada item , 23:06",
                ),
                de(
                    Tipo::ItemDeLista,
                    "AliExpress , Economize a cada item , 23:06",
                ),
                de(Tipo::ItemDeLista, "AliExpress"),
                de(Tipo::ItemDeLista, "HBO Max , Sua assinatura , 20:05"),
                de(Tipo::ItemDeLista, "AliExpress , Escolhas especiais , 14:09"),
                de(Tipo::ItemDeLista, "AliExpress"),
            ],
            ..Default::default()
        };
        assert_eq!(escolher("email do AliExpress", &l), Escolha::Item(3));
    }

    #[test]
    fn mesmo_nome_repetido_e_aviso() {
        let l = Leitura {
            itens: vec![de(Tipo::Botao, "Responder"), de(Tipo::Botao, "Responder")],
            ..Default::default()
        };
        // O mesmo item lido duas vezes não é empate...
        let mesmo = Leitura {
            itens: vec![
                link("Sobre", "https://x/sobre"),
                link("Sobre", "https://x/sobre"),
            ],
            ..Default::default()
        };
        assert_eq!(escolher("sobre", &mesmo), Escolha::Item(0));
        // ...mas dois botões "Responder" são: qual dos e-mails?
        assert_eq!(escolher("responder", &l), Escolha::Nenhum);
    }

    #[test]
    fn varios_parecidos_vao_ao_modelo() {
        let l = Leitura {
            itens: vec![
                de(Tipo::ItemDeLista, "João Silva, Reunião amanhã, 10:30"),
                de(Tipo::ItemDeLista, "Maria, Fotos da viagem, 09:12"),
                de(Tipo::ItemDeLista, "João Pedro, Boleto do condomínio, ontem"),
            ],
            ..Default::default()
        };
        match escolher("email do joão", &l) {
            Escolha::Duvida(c) => {
                assert_eq!(c.len(), 2);
                assert!(c.contains(&0) && c.contains(&2));
            }
            outro => panic!("esperava dúvida, veio {outro:?}"),
        }
        // Nada em comum: aviso, sem gastar o modelo.
        assert_eq!(escolher("botão de configurações", &l), Escolha::Nenhum);
    }

    #[test]
    fn so_palavras_vazias_e_aviso() {
        assert_eq!(escolher("clica no botão", &youtube()), Escolha::Nenhum);
    }

    #[test]
    fn duvida_nunca_passa_do_maximo() {
        let l = Leitura {
            itens: (0..40)
                .map(|i| link(&format!("Episódio {i} da série"), &format!("https://x/{i}")))
                .collect(),
            ..Default::default()
        };
        match escolher("episódio da série", &l) {
            Escolha::Duvida(c) => assert_eq!(c.len(), MAXIMO_PARA_O_MODELO),
            outro => panic!("esperava dúvida, veio {outro:?}"),
        }
    }

    #[test]
    fn transacoes_bloqueadas() {
        for nome in [
            "Comprar agora",
            "Adicionar ao carrinho",
            "Finalizar compra",
            "Pagar com Pix",
            "Buy now",
            "Place order",
            "Assinar",
        ] {
            assert!(item_de_transacao(&de(Tipo::Botao, nome)), "{nome}");
        }
        assert!(item_de_transacao(&de(Tipo::Botao, "Comprar com 1 clique")));
        assert!(item_de_transacao(&link("Comprar", "https://loja/p")));
    }

    #[test]
    fn titulos_que_falam_de_compra_nao_sao_transacao() {
        assert!(!item_de_transacao(&link(
            "Como comprar um carro usado sem cair em golpe",
            "https://www.youtube.com/watch?v=x"
        )));
        assert!(!item_de_transacao(&link(
            "Como economizar dinheiro",
            "https://www.youtube.com/watch?v=y"
        )));
        assert!(!item_de_transacao(&de(Tipo::Botao, "Inscrever-se")));
        assert!(!item_de_transacao(&de(Tipo::Botao, "Pular anúncio")));
    }

    #[test]
    fn paginas_de_pagamento() {
        let pagina = |titulo: &str, endereco: &str| Leitura {
            titulo: titulo.into(),
            endereco: Some(endereco.into()),
            itens: vec![],
        };
        assert!(janela_de_pagamento(&pagina("Checkout", "loja.com/x")));
        assert!(janela_de_pagamento(&pagina("Loja", "loja.com.br/checkout")));
        assert!(janela_de_pagamento(&pagina("Nubank", "app.nubank.com.br")));
        assert!(janela_de_pagamento(&pagina(
            "Carrinho de compras - Loja",
            "loja.com.br/x"
        )));
        // Um vídeo que fala de pagamento não é página de pagamento.
        assert!(!janela_de_pagamento(&pagina(
            "Como fazer pagamento pelo celular - YouTube",
            "youtube.com/watch?v=abc"
        )));
        assert!(!janela_de_pagamento(&pagina(
            "happier - YouTube",
            "youtube.com/results"
        )));
    }
}
