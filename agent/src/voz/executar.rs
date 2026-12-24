//! Executa as ações já filtradas pelas regras fixas e monta a frase que o app
//! mostra ("Pesquisando 'lofi' no YouTube").
//!
//! As ações que fazem algo no computador passam por [`Computador`], para que
//! a sequência (parar no aviso, pedir confirmação, juntar as frases) seja
//! testada sem mexer em nada de verdade.

use serde::{Deserialize, Serialize};

use super::acoes::{url_de_pesquisa, Acao, Atalho, ComandoEnergia, Informacao, Lugar, ModoDoTema};
use super::clicar::{self, Escolha, Leitura, Tipo};
use super::regras::{normalizar, resolver_site};
use crate::apps::AppInfo;

/// O que o celular recebe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Desfecho {
    /// Tudo feito.
    Feito,
    /// Tem ação que pede confirmação; nada foi feito ainda.
    Confirmar,
    /// Parte (ou nada) foi feita, e o resto a IA não consegue com precisão.
    Aviso,
    /// Envolve dinheiro: nada foi feito.
    Recusado,
    /// Uma ação falhou no computador (ou o modelo não respondeu).
    Erro,
    /// A IA não está pronta neste computador (incompatível, baixando...).
    NaoPronta,
}

pub const AVISO: &str =
    "Não consigo fazer isso com precisão. Faça esse passo pelo controle remoto.";
pub const AVISO_FINANCEIRO: &str =
    "Por segurança, a IA do Deskside não faz compras nem pagamentos. \
     Se quiser, faça esse passo pelo controle remoto.";
pub const AVISO_SENHA: &str = "Por segurança, a IA do Deskside não digita senhas. \
     Se quiser, faça esse passo pelo controle remoto.";

/// Quanto esperar a página aparecer quando o clique vem logo depois de abrir
/// um site ("pesquisa X no YouTube e abre o primeiro vídeo").
pub const ESPERA_DA_PAGINA: std::time::Duration = std::time::Duration::from_secs(8);
const ENTRE_LEITURAS: std::time::Duration = std::time::Duration::from_millis(500);
/// Entre uma letra e outra quando a IA digita (ver `Real::teclas`).
const ENTRE_LETRAS: std::time::Duration = std::time::Duration::from_millis(8);
/// Depois do Ctrl+V, antes de devolver à área de transferência o que estava
/// lá (ver `Real::teclas`).
const ANTES_DE_DEVOLVER: std::time::Duration = std::time::Duration::from_millis(400);
/// Mesmo sem abrir site nenhum, quanto ler de novo antes do aviso: o Chrome
/// só monta a lista da página quando percebe que alguém a lê, e a primeira
/// leitura pode trazer só a barra e as abas (28 itens contra 193, no Gmail
/// do MateBook).
pub const ESPERA_DA_LISTA: std::time::Duration = std::time::Duration::from_secs(3);
/// Antes da primeira leitura depois de abrir um site: sem ela, a leitura pega
/// a página **anterior**, ainda na frente, e clica no "primeiro vídeo" da
/// busca velha.
const PRIMEIRA_ESPERA: std::time::Duration = std::time::Duration::from_millis(1500);

/// O que mexe no computador.
pub trait Computador {
    fn abrir_url(&mut self, url: &str) -> Result<(), String>;
    fn instalados(&mut self) -> Vec<AppInfo>;
    fn abertos(&mut self) -> Vec<AppInfo>;
    fn abrir(&mut self, id: &str) -> Result<(), String>;
    fn fechar(&mut self, pid: &str) -> Result<(), String>;
    fn focar(&mut self, pid: &str) -> Result<(), String>;
    fn teclas(&mut self, acao: &crate::input::InputAction) -> Result<(), String>;
    /// Um atalho da lista fixa. As teclas resolvem quase todos; no Mac, os de
    /// janela têm caminho próprio.
    fn atalho(&mut self, atalho: Atalho) -> Result<(), String> {
        self.teclas(&atalho.teclas())
    }
    fn midia(&mut self, acao: crate::input::MediaAction) -> Result<(), String>;
    fn brilho(&mut self, nivel: Option<u8>, passo: Option<i16>) -> Result<(), String>;
    fn energia(&mut self, acao: crate::protocol::PowerAction) -> Result<(), String>;
    /// Lê os itens da janela da frente (ver `acessibilidade.rs`).
    fn ler_janela(&mut self) -> Result<Leitura, String>;
    /// Aciona o item `i` da última [`Computador::ler_janela`].
    fn acionar(&mut self, i: usize) -> Result<(), String>;
    /// O campo com o foco é de senha?
    fn campo_de_senha(&mut self) -> bool;
    /// O modelo escolhe entre candidatos parecidos; `None` = nenhum serve.
    fn desempatar(&mut self, alvo: &str, nomes: &[String]) -> Option<usize>;
    fn esperar(&mut self, tempo: std::time::Duration);
    /// A janela da frente: um identificador e o título.
    fn janela_da_frente(&mut self) -> Option<(isize, String)>;
    /// Põe o foco no item `i` da última leitura (um campo).
    fn focar_item(&mut self, i: usize) -> Result<(), String>;
    /// Bateria, memória, processador e disco, medidos agora.
    fn medir(&mut self) -> crate::system_info::SystemSnapshot;
    /// Abre uma pasta ou tela de configurações da lista fixa de
    /// `acoes::Local`.
    fn abrir_local(&mut self, destino: &str) -> Result<(), String>;
    fn tema(&mut self, escuro: bool) -> Result<(), String>;
    /// As automações da conta: o nome e se alguma etapa fecha programas ou
    /// mexe na energia (aí a voz pede confirmação).
    fn automacoes(&mut self) -> Vec<(String, bool)>;
    /// Roda a automação `i` de [`Computador::automacoes`]; devolve quantas
    /// etapas falharam.
    fn rodar_automacao(&mut self, i: usize) -> Result<usize, String>;
}

/// Quanto esperar o programa recém-aberto aparecer na frente antes de digitar.
const ESPERA_DO_PROGRAMA: std::time::Duration = std::time::Duration::from_secs(5);
const ENTRE_OLHADAS: std::time::Duration = std::time::Duration::from_millis(250);

/// Depois de abrir um programa, espera ele vir para a frente: a janela da
/// frente mudou, ou o título dela tem o nome do programa (que já podia estar
/// aberto e na frente). No MateBook, "abre o bloco de notas e escreve..."
/// digitou no terminal: o Bloco de Notas ainda não tinha aparecido.
fn esperar_o_programa(pc: &mut dyn Computador, antes: Option<isize>, nome: &str) -> bool {
    // O nome falado ("notepad") e o do menu Iniciar ("Bloco de Notas", que é
    // o que o título mostra). Abrir de novo um programa que já está na frente
    // (o Bloco de Notas do Windows 11 só ganha uma aba) não muda a janela:
    // aí é o título que diz que ele está lá.
    let lista = pc.instalados();
    let nomes: Vec<String> = [
        Some(nome.to_string()),
        procurar(nome, &lista).map(|a| a.name.clone()),
    ]
    .into_iter()
    .flatten()
    .map(|n| normalizar(&n))
    .filter(|n| !n.is_empty())
    .collect();
    let tentativas = ESPERA_DO_PROGRAMA.as_millis() / ENTRE_OLHADAS.as_millis();
    for _ in 0..tentativas {
        if let Some((janela, titulo)) = pc.janela_da_frente() {
            let titulo = normalizar(&titulo);
            if Some(janela) != antes || nomes.iter().any(|n| titulo.contains(n)) {
                // Na frente não quer dizer pronto para receber teclas: a
                // janela acabou de nascer.
                pc.esperar(ENTRE_OLHADAS);
                crate::diario("IA por voz: o programa aberto veio para a frente");
                return true;
            }
        }
        pc.esperar(ENTRE_OLHADAS);
    }
    crate::diario("IA por voz: o programa aberto não veio para a frente em 5 s");
    false
}

/// Os programas do Mac cujo nome falado não é o do arquivo: no disco eles têm
/// o nome em inglês em qualquer idioma ("Calculator.app"), e alguns a pessoa
/// chama pelo nome do Windows. Fica fora daqui quem já se acha pelo nome
/// (Safari, Mail, Terminal).
const NOMES_NO_MAC: &[(&str, &str)] = &[
    ("calculadora", "Calculator"),
    ("bloco de notas", "TextEdit"),
    ("editor de texto", "TextEdit"),
    ("notas", "Notes"),
    ("lembretes", "Reminders"),
    ("calendario", "Calendar"),
    ("agenda", "Calendar"),
    ("contatos", "Contacts"),
    ("mensagens", "Messages"),
    ("fotos", "Photos"),
    ("musica", "Music"),
    ("mapas", "Maps"),
    ("livros", "Books"),
    ("relogio", "Clock"),
    ("tempo", "Weather"),
    ("bolsa", "Stocks"),
    ("casa", "Home"),
    ("atalhos", "Shortcuts"),
    ("senhas", "Passwords"),
    ("gravador", "Voice Memos"),
    ("gravador de voz", "Voice Memos"),
    ("pre visualizacao", "Preview"),
    ("visualizacao", "Preview"),
    ("camera", "Photo Booth"),
    ("ajustes", "System Settings"),
    ("ajustes do sistema", "System Settings"),
    ("configuracoes", "System Settings"),
    ("configuracoes do sistema", "System Settings"),
    ("preferencias do sistema", "System Settings"),
    ("monitor de atividade", "Activity Monitor"),
    ("gerenciador de tarefas", "Activity Monitor"),
    ("explorador de arquivos", "Finder"),
    ("explorador", "Finder"),
    ("gerenciador de arquivos", "Finder"),
];

/// O nome, no disco do Mac, do programa falado (ver [`NOMES_NO_MAC`]).
fn nome_no_mac(nome: &str) -> Option<&'static str> {
    let n = normalizar(nome);
    let n = ["o ", "a ", "os ", "as "]
        .iter()
        .find_map(|artigo| n.strip_prefix(artigo))
        .unwrap_or(&n);
    NOMES_NO_MAC
        .iter()
        .find(|(falado, _)| *falado == n)
        .map(|(_, disco)| *disco)
}

/// Como [`achar`], e antes, no Mac, pelos nomes de lá.
pub fn procurar<'a>(nome: &str, lista: &'a [AppInfo]) -> Option<&'a AppInfo> {
    let no_mac = if cfg!(target_os = "macos") {
        nome_no_mac(nome)
    } else {
        None
    };
    no_mac
        .and_then(|disco| lista.iter().find(|a| a.name.eq_ignore_ascii_case(disco)))
        .or_else(|| achar(nome, lista))
}

/// O programa da lista que a pessoa quis dizer com `nome`.
///
/// Igual vence; depois, o nome falado inteiro dentro do nome do programa
/// ("word" em "Microsoft Word"); depois, o nome do programa dentro do falado
/// ("o spotify aí"). Entre empatados, o que tem menos palavras a mais e, depois,
/// o que **termina** no nome falado — o fabricante costuma vir antes ("Microsoft
/// Word", "Google Chrome"), e a variante depois ("Word Mobile").
pub fn achar<'a>(nome: &str, lista: &'a [AppInfo]) -> Option<&'a AppInfo> {
    let n = normalizar(nome);
    if n.len() < 2 {
        return None;
    }
    let cercado = |s: &str| format!(" {s} ");
    let palavras = |s: &str| s.split(' ').count();
    let com_nome: Vec<(String, &AppInfo)> =
        lista.iter().map(|a| (normalizar(&a.name), a)).collect();
    let melhor = |filtro: &dyn Fn(&str) -> bool| {
        com_nome
            .iter()
            .filter(|(p, _)| !p.is_empty() && filtro(p))
            .min_by_key(|(p, _)| {
                (
                    palavras(p).abs_diff(palavras(&n)),
                    !p.ends_with(&n),
                    p.len(),
                )
            })
            .map(|(_, a)| *a)
    };
    let junto = |s: &str| s.replace(' ', "");
    let n_junto = junto(&n);
    melhor(&|p| p == n)
        .or_else(|| melhor(&|p| cercado(p).contains(&cercado(&n))))
        .or_else(|| melhor(&|p| p.len() >= 3 && cercado(&n).contains(&cercado(p))))
        // Falado separado ou junto de outro jeito: "power point" e "PowerPoint".
        .or_else(|| melhor(&|p| n_junto.len() >= 4 && junto(p).contains(&n_junto)))
        // Uma letra errada no nome falado (duas, em nomes longos): "spotfy".
        .or_else(|| {
            let tolera = |len: usize| match len {
                0..=4 => 0,
                5..=7 => 1,
                _ => 2,
            };
            com_nome
                .iter()
                .filter_map(|(p, a)| {
                    let distancia = std::iter::once(p.as_str())
                        .chain(p.split(' '))
                        .map(|parte| distancia_de_edicao(parte, &n))
                        .min()?;
                    (distancia >= 1 && distancia <= tolera(n.chars().count())).then_some((
                        distancia,
                        p.len(),
                        *a,
                    ))
                })
                .min_by_key(|(d, len, _)| (*d, *len))
                .map(|(_, _, a)| a)
        })
}

/// A automação que a pessoa quis dizer, com a mesma tolerância dos nomes de
/// programa (ver [`achar`]).
fn achar_automacao(nome: &str, lista: &[(String, bool)]) -> Option<usize> {
    let como_apps: Vec<AppInfo> = lista
        .iter()
        .enumerate()
        .map(|(i, (n, _))| AppInfo {
            id: i.to_string(),
            name: n.clone(),
            icon: None,
        })
        .collect();
    achar(nome, &como_apps).and_then(|a| a.id.parse().ok())
}

/// Quantas letras trocar, pôr ou tirar para ir de `a` a `b` (Levenshtein).
fn distancia_de_edicao(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut linha: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut anterior = linha[0];
        linha[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let guardado = linha[j + 1];
            linha[j + 1] = if ca == *cb {
                anterior
            } else {
                1 + anterior.min(linha[j]).min(linha[j + 1])
            };
            anterior = guardado;
        }
    }
    linha[b.len()]
}

/// O programa **aberto** que a pessoa quis dizer. A lista de abertos vem pelo
/// nome do processo (`notepad`, `winword`), então "bloco de notas" passa pela
/// tabela `assets/voz/programas.json` antes da busca comum.
pub fn achar_aberto<'a>(nome: &str, lista: &'a [AppInfo]) -> Option<&'a AppInfo> {
    use std::collections::HashMap;
    use std::sync::OnceLock;
    static TABELA: OnceLock<HashMap<String, serde_json::Value>> = OnceLock::new();
    let tabela = TABELA.get_or_init(|| {
        serde_json::from_str(include_str!("../../assets/voz/programas.json"))
            .expect("assets/voz/programas.json inválido")
    });
    let mut n = normalizar(nome);
    for artigo in ["o ", "a "] {
        if let Some(resto) = n.strip_prefix(artigo) {
            n = resto.to_string();
        }
    }
    if let Some(processos) = tabela.get(&n).and_then(|v| v.as_array()) {
        let processos: Vec<&str> = processos.iter().filter_map(|p| p.as_str()).collect();
        if let Some(a) = lista
            .iter()
            .find(|a| processos.contains(&normalizar(&a.name).as_str()))
        {
            return Some(a);
        }
    }
    procurar(nome, lista)
}

fn nome_do_lugar(onde: Lugar) -> &'static str {
    match onde {
        Lugar::Google => "no Google",
        Lugar::Youtube => "no YouTube",
        Lugar::Imagens => "nas imagens do Google",
        Lugar::Mapas => "no mapa",
        Lugar::Wikipedia => "na Wikipédia",
        Lugar::Netflix => "na Netflix",
        Lugar::Spotify => "no Spotify",
    }
}

/// A frase de uma ação, no gerúndio ("Abrindo o Spotify").
pub fn descrever(acao: &Acao) -> String {
    use super::acoes::{ComandoBrilho as B, ComandoMidia as M, ComandoVolume as V};
    match acao {
        Acao::Pesquisar { onde, termos } => {
            format!("Pesquisando \"{termos}\" {}", nome_do_lugar(*onde))
        }
        Acao::AbrirSite { site } => format!("Abrindo {site}"),
        Acao::AbrirPrograma { nome } => format!("Abrindo {nome}"),
        Acao::FecharPrograma { nome } => format!("Fechando {nome}"),
        Acao::FocarPrograma { nome } => match posicao_na_pagina(nome) {
            Some(Atalho::FimDaPagina) => "Indo para o fim da página".into(),
            Some(_) => "Voltando para o começo da página".into(),
            None => format!("Trazendo {nome} para a frente"),
        },
        Acao::Midia {
            comando: M::TocarPausar,
        } => "Tocando/pausando".into(),
        Acao::Midia {
            comando: M::Proxima,
        } => "Próxima faixa".into(),
        Acao::Midia {
            comando: M::Anterior,
        } => "Faixa anterior".into(),
        Acao::Volume {
            comando: V::Aumentar,
        } => "Aumentando o volume".into(),
        Acao::Volume {
            comando: V::Diminuir,
        } => "Diminuindo o volume".into(),
        Acao::Volume { comando: V::Mudo } => "Silenciando".into(),
        Acao::Brilho {
            comando: B::Aumentar,
            ..
        } => "Aumentando o brilho".into(),
        Acao::Brilho {
            comando: B::Diminuir,
            ..
        } => "Diminuindo o brilho".into(),
        Acao::Brilho {
            comando: B::Definir,
            valor,
        } => format!("Brilho em {valor}%"),
        Acao::Digitar { texto } => format!("Digitando \"{texto}\""),
        Acao::Atalho {
            nome: Atalho::RolarParaBaixo,
        } => "Descendo a página".into(),
        Acao::Atalho {
            nome: Atalho::RolarParaCima,
        } => "Subindo a página".into(),
        Acao::Atalho {
            nome: Atalho::InicioDaPagina,
        } => "Indo para o começo da página".into(),
        Acao::Atalho {
            nome: Atalho::FimDaPagina,
        } => "Indo para o fim da página".into(),
        Acao::Atalho { nome } => {
            let n = serde_json::to_value(nome)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            format!("Atalho: {}", n.replace('_', " "))
        }
        Acao::LerEClicar { alvo } => format!("Clicando em \"{alvo}\""),
        Acao::Energia {
            comando: ComandoEnergia::Desligar,
        } => "Desligando o computador".into(),
        Acao::Energia {
            comando: ComandoEnergia::Reiniciar,
        } => "Reiniciando o computador".into(),
        Acao::Energia {
            comando: ComandoEnergia::Suspender,
        } => "Suspendendo o computador".into(),
        Acao::AbrirLocal { lugar } => format!("Abrindo {}", lugar.nome()),
        Acao::Tema {
            modo: ModoDoTema::Escuro,
        } => "Ligando o modo escuro".into(),
        Acao::Tema {
            modo: ModoDoTema::Claro,
        } => "Ligando o modo claro".into(),
        Acao::RodarAutomacao { nome } => format!("Rodando a automação \"{nome}\""),
        Acao::EscreverEm { campo, texto } => format!("Escrevendo \"{texto}\" em \"{campo}\""),
        // A frase é a própria resposta, montada na hora (ver `responder`).
        Acao::Informar { .. } | Acao::NaoConsigo { .. } | Acao::Recusar { .. } => String::new(),
    }
}

/// A resposta a uma pergunta sobre o computador, numa frase.
pub fn responder(
    o_que: Informacao,
    m: &crate::system_info::SystemSnapshot,
    abertos: &[AppInfo],
) -> String {
    let gb = |b: u64| format!("{:.1}", b as f64 / 1_073_741_824.0).replace('.', ",");
    let pct = |parte: u64, todo: u64| (parte * 100).checked_div(todo).unwrap_or(0);
    match o_que {
        Informacao::Bateria => match (m.battery_percent, m.on_battery) {
            (Some(p), Some(true)) => format!("Bateria em {p}%, sem a tomada."),
            (Some(p), _) => format!("Bateria em {p}%, na tomada."),
            (None, _) => "Este computador não tem bateria (ou o sistema não a informa).".into(),
        },
        Informacao::Memoria => format!(
            "Memória: {} GB de {} GB em uso ({}%).",
            gb(m.memory_used),
            gb(m.memory_total),
            pct(m.memory_used, m.memory_total)
        ),
        Informacao::Processador => format!("Processador em {:.0}%.", m.cpu_percent),
        Informacao::Disco => {
            let nome = m.disk_name.trim_end_matches(['\\', '/']);
            let dois_pontos = if nome.ends_with(':') { "" } else { ":" };
            format!(
                "Disco {nome}{dois_pontos} {} GB livres de {} GB.",
                gb(m.disk_total.saturating_sub(m.disk_used)),
                gb(m.disk_total)
            )
        }
        Informacao::ProgramasAbertos => {
            let mut nomes: Vec<&str> = Vec::new();
            for a in abertos {
                if !nomes.iter().any(|n| n.eq_ignore_ascii_case(&a.name)) {
                    nomes.push(&a.name);
                }
            }
            match nomes.len() {
                0 => "Nenhum programa aberto.".into(),
                n if n <= 8 => format!("Abertos: {}.", nomes.join(", ")),
                n => format!("Abertos: {} e mais {}.", nomes[..8].join(", "), n - 8),
            }
        }
    }
}

/// O que aconteceu com o pedido.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Relato {
    pub desfecho: Desfecho,
    /// A linha que o app mostra.
    pub mensagem: String,
}

fn juntar(feitas: &[String]) -> String {
    feitas.join(", ")
}

/// Como terminou uma ação.
#[derive(Debug, PartialEq)]
enum Passo {
    Feito,
    /// Feito, com uma frase própria no lugar da descrição (a resposta de uma
    /// pergunta, o nome do campo achado).
    Resposta(String),
    /// A IA não consegue com precisão: para ali, com o aviso.
    Aviso,
    /// A trava de segurança barrou (a frase vai ao app).
    Barrado(&'static str),
}

/// `ler_e_clicar`: lê a janela, escolhe pela regra (o modelo só desempata) e
/// aciona. Logo depois de abrir um site, lê de novo até a página aparecer.
fn ler_e_clicar(
    alvo: &str,
    esperar_pagina: bool,
    pc: &mut dyn Computador,
) -> Result<Passo, String> {
    let inicio = std::time::Instant::now();
    if esperar_pagina {
        pc.esperar(PRIMEIRA_ESPERA);
    }
    // Pelo relógio e pela contagem: cada leitura de uma página pesada leva
    // quase um segundo, e a espera não pode virar o dobro.
    let mut leituras = 0u32;
    let espera = if esperar_pagina {
        ESPERA_DA_PAGINA
    } else {
        ESPERA_DA_LISTA
    };
    let maximo = (espera.as_millis() / ENTRE_LEITURAS.as_millis()) as u32;
    loop {
        leituras += 1;
        let leitura = pc.ler_janela()?;
        // Camada 2 da trava: em página de pagamento ou de banco, nada.
        if clicar::janela_de_pagamento(&leitura) {
            return Ok(Passo::Barrado(AVISO_FINANCEIRO));
        }
        let escolhido = match clicar::escolher_entre(alvo, &leitura, |i| i.tipo != Tipo::Campo) {
            Escolha::Item(i) => i,
            // A página já tem candidatos: o modelo decide, e não se espera
            // mais (cada desempate custa segundos no processador).
            Escolha::Duvida(candidatos) => {
                let nomes: Vec<String> = candidatos
                    .iter()
                    .map(|&i| leitura.itens[i].nome.clone())
                    .collect();
                match pc.desempatar(alvo, &nomes) {
                    Some(n) => candidatos[n],
                    None => return Ok(Passo::Aviso),
                }
            }
            Escolha::Nenhum if leituras < maximo && inicio.elapsed() < espera => {
                pc.esperar(ENTRE_LEITURAS);
                continue;
            }
            Escolha::Nenhum => return Ok(Passo::Aviso),
        };
        if clicar::item_de_transacao(&leitura.itens[escolhido]) {
            return Ok(Passo::Barrado(AVISO_FINANCEIRO));
        }
        pc.acionar(escolhido)?;
        return Ok(Passo::Feito);
    }
}

/// `escrever_em`: acha o campo pelo nome, põe o cursor nele e escreve.
/// Como o clique: lê de novo por um tempo se o campo ainda não apareceu.
fn escrever_em(
    campo: &str,
    texto: &str,
    esperar_pagina: bool,
    pc: &mut dyn Computador,
) -> Result<Passo, String> {
    if esperar_pagina {
        pc.esperar(PRIMEIRA_ESPERA);
    }
    let espera = if esperar_pagina {
        ESPERA_DA_PAGINA
    } else {
        ESPERA_DA_LISTA
    };
    let inicio = std::time::Instant::now();
    let maximo = (espera.as_millis() / ENTRE_LEITURAS.as_millis()) as u32;
    let mut leituras = 0u32;
    loop {
        leituras += 1;
        let leitura = pc.ler_janela()?;
        if clicar::janela_de_pagamento(&leitura) {
            return Ok(Passo::Barrado(AVISO_FINANCEIRO));
        }
        let escolhido = match clicar::escolher_entre(campo, &leitura, |i| i.tipo == Tipo::Campo) {
            Escolha::Item(i) => i,
            Escolha::Duvida(candidatos) => {
                let nomes: Vec<String> = candidatos
                    .iter()
                    .map(|&i| leitura.itens[i].nome.clone())
                    .collect();
                match pc.desempatar(campo, &nomes) {
                    Some(n) => candidatos[n],
                    None => return Ok(Passo::Aviso),
                }
            }
            Escolha::Nenhum if leituras < maximo && inicio.elapsed() < espera => {
                pc.esperar(ENTRE_LEITURAS);
                continue;
            }
            Escolha::Nenhum => return Ok(Passo::Aviso),
        };
        pc.focar_item(escolhido)?;
        // O campo pode ser de senha, mesmo com outro nome: o foco diz.
        if pc.campo_de_senha() {
            return Ok(Passo::Barrado(AVISO_SENHA));
        }
        pc.teclas(&crate::input::InputAction::KeyText {
            text: texto.to_string(),
        })?;
        return Ok(Passo::Resposta(format!(
            "Escrevendo \"{texto}\" em \"{}\"",
            leitura.itens[escolhido].nome
        )));
    }
}

/// Abre o programa instalado; sem ele, o site do mesmo nome ("abre o gmail"
/// sai às vezes como programa).
fn abrir_programa_ou_site(nome: &str, pc: &mut dyn Computador) -> Result<(), String> {
    let lista = pc.instalados();
    if let Some(app) = procurar(nome, &lista) {
        return pc.abrir(&app.id);
    }
    match resolver_site(nome) {
        Some(dominio) => pc.abrir_url(&format!("https://{dominio}")),
        None => Err(format!("não achei o programa {nome}")),
    }
}

/// "Topo", "começo", "fim": um lugar da página, não um programa.
fn posicao_na_pagina(nome: &str) -> Option<Atalho> {
    let n = normalizar(nome);
    let palavras: Vec<&str> = n.split(' ').collect();
    let tem = |lista: &[&str]| palavras.iter().any(|p| lista.contains(p));
    if tem(&["topo", "comeco", "inicio"]) {
        Some(Atalho::InicioDaPagina)
    } else if tem(&["fim", "final", "rodape"]) {
        Some(Atalho::FimDaPagina)
    } else {
        None
    }
}

/// Executa uma ação. `esperar_pagina`: uma ação anterior do mesmo pedido
/// acabou de abrir um site ou programa.
fn uma(acao: &Acao, esperar_pagina: bool, pc: &mut dyn Computador) -> Result<Passo, String> {
    match acao {
        Acao::Pesquisar { onde, termos } => pc.abrir_url(&url_de_pesquisa(*onde, termos))?,
        Acao::AbrirSite { site } => match resolver_site(site) {
            Some(dominio) => pc.abrir_url(&format!("https://{dominio}"))?,
            // Sem endereço conhecido: pesquisar o nome é melhor que adivinhar.
            None => pc.abrir_url(&url_de_pesquisa(Lugar::Google, site))?,
        },
        Acao::AbrirPrograma { nome } => abrir_programa_ou_site(nome, pc)?,
        Acao::FecharPrograma { nome } => {
            let lista = pc.abertos();
            let app =
                achar_aberto(nome, &lista).ok_or_else(|| format!("{nome} não está aberto"))?;
            pc.fechar(&app.id)?
        }
        Acao::FocarPrograma { nome } => {
            if let Some(atalho) = posicao_na_pagina(nome) {
                // "Volta pro topo": o modelo confunde com "volta pro Chrome".
                pc.atalho(atalho)?
            } else {
                let lista = pc.abertos();
                match achar_aberto(nome, &lista) {
                    Some(app) => pc.focar(&app.id)?,
                    // Fechado: trazer para a frente é abrir.
                    None => abrir_programa_ou_site(nome, pc)?,
                }
            }
        }
        Acao::Midia { comando } => pc.midia(comando.tecla())?,
        Acao::Volume { comando } => pc.midia(comando.tecla())?,
        Acao::Brilho { comando, valor } => {
            let (nivel, passo) = comando.ajuste(*valor);
            pc.brilho(nivel, passo)?
        }
        Acao::Digitar { texto } => {
            // Camada 3 da trava: campo de senha, nunca.
            if pc.campo_de_senha() {
                return Ok(Passo::Barrado(AVISO_SENHA));
            }
            pc.teclas(&crate::input::InputAction::KeyText {
                text: texto.clone(),
            })?
        }
        Acao::Atalho { nome } => pc.atalho(*nome)?,
        Acao::Energia { comando } => pc.energia(match comando {
            ComandoEnergia::Desligar => crate::protocol::PowerAction::Shutdown,
            ComandoEnergia::Reiniciar => crate::protocol::PowerAction::Restart,
            ComandoEnergia::Suspender => crate::protocol::PowerAction::Suspend,
        })?,
        Acao::LerEClicar { alvo } => return ler_e_clicar(alvo, esperar_pagina, pc),
        Acao::EscreverEm { campo, texto } => return escrever_em(campo, texto, esperar_pagina, pc),
        Acao::Informar { o_que } => {
            let medida = pc.medir();
            let abertos = if *o_que == Informacao::ProgramasAbertos {
                pc.abertos()
            } else {
                Vec::new()
            };
            return Ok(Passo::Resposta(responder(*o_que, &medida, &abertos)));
        }
        Acao::AbrirLocal { lugar } => pc.abrir_local(lugar.destino())?,
        Acao::Tema { modo } => pc.tema(*modo == ModoDoTema::Escuro)?,
        Acao::RodarAutomacao { nome } => {
            let lista = pc.automacoes();
            let i = achar_automacao(nome, &lista)
                .ok_or_else(|| format!("não achei a automação \"{nome}\""))?;
            let falhas = pc.rodar_automacao(i)?;
            let feita = format!("Rodando a automação \"{}\"", lista[i].0);
            return Ok(Passo::Resposta(match falhas {
                0 => feita,
                1 => format!("{feita} (1 etapa não deu certo)"),
                n => format!("{feita} ({n} etapas não deram certo)"),
            }));
        }
        Acao::NaoConsigo { .. } | Acao::Recusar { .. } => return Ok(Passo::Aviso),
    }
    Ok(Passo::Feito)
}

/// Executa a sequência. Sem `confirmado`, uma ação destrutiva faz voltar
/// [`Desfecho::Confirmar`] antes de qualquer coisa acontecer.
pub fn executar(acoes: &[Acao], confirmado: bool, pc: &mut dyn Computador) -> Relato {
    if acoes.iter().any(|a| matches!(a, Acao::Recusar { .. })) {
        return Relato {
            desfecho: Desfecho::Recusado,
            mensagem: AVISO_FINANCEIRO.into(),
        };
    }
    if !confirmado {
        // Uma automação que fecha programas ou mexe na energia pede o mesmo
        // cuidado que pedir isso direto.
        let automacoes = if acoes
            .iter()
            .any(|a| matches!(a, Acao::RodarAutomacao { .. }))
        {
            pc.automacoes()
        } else {
            Vec::new()
        };
        let perigosas: Vec<String> = acoes
            .iter()
            .filter(|a| match a {
                Acao::RodarAutomacao { nome } => {
                    achar_automacao(nome, &automacoes).is_some_and(|i| automacoes[i].1)
                }
                outra => outra.destrutiva(),
            })
            .map(descrever)
            .collect();
        if !perigosas.is_empty() {
            let tudo: Vec<String> = acoes
                .iter()
                .map(descrever)
                .filter(|d| !d.is_empty())
                .collect();
            return Relato {
                desfecho: Desfecho::Confirmar,
                mensagem: format!("Confirmar: {}?", juntar(&tudo)),
            };
        }
    }
    let mut feitas = Vec::new();
    let mut abriu = false;
    for (k, acao) in acoes.iter().enumerate() {
        // Abrir um programa e depois digitar (ou um atalho): as teclas vão
        // para a janela da frente, que precisa ser a do programa.
        let antes = match acao {
            Acao::AbrirPrograma { .. }
                if acoes[k + 1..].iter().any(|a| {
                    matches!(
                        a,
                        Acao::Digitar { .. } | Acao::Atalho { .. } | Acao::EscreverEm { .. }
                    )
                }) =>
            {
                Some(pc.janela_da_frente().map(|(j, _)| j))
            }
            _ => None,
        };
        let passo = match uma(acao, abriu, pc) {
            Ok(Passo::Feito) => match (antes, acao) {
                (Some(antes), Acao::AbrirPrograma { nome })
                    if !esperar_o_programa(pc, antes, nome) =>
                {
                    // Digitar na janela errada é pior que não digitar.
                    feitas.push(descrever(acao));
                    Ok(Passo::Aviso)
                }
                _ => Ok(Passo::Feito),
            },
            outro => outro,
        };
        if passo == Ok(Passo::Aviso) && matches!(acao, Acao::AbrirPrograma { .. }) {
            let mensagem = format!(
                "{}, mas não consigo fazer o resto com precisão. \
                 Faça esse passo pelo controle remoto.",
                juntar(&feitas)
            );
            return Relato {
                desfecho: Desfecho::Aviso,
                mensagem,
            };
        }
        match passo {
            Ok(Passo::Feito | Passo::Resposta(_)) => {
                feitas.push(match passo {
                    Ok(Passo::Resposta(frase)) => frase,
                    _ => descrever(acao),
                });
                abriu |= matches!(
                    acao,
                    Acao::Pesquisar { .. }
                        | Acao::AbrirSite { .. }
                        | Acao::AbrirPrograma { .. }
                        | Acao::FocarPrograma { .. }
                        | Acao::LerEClicar { .. }
                        | Acao::AbrirLocal { .. }
                );
            }
            Ok(Passo::Barrado(aviso)) => {
                let mensagem = if feitas.is_empty() {
                    aviso.to_string()
                } else {
                    format!("{}. {aviso}", juntar(&feitas))
                };
                return Relato {
                    desfecho: Desfecho::Recusado,
                    mensagem,
                };
            }
            Ok(Passo::Aviso) => {
                let mensagem = if feitas.is_empty() {
                    AVISO.to_string()
                } else {
                    format!(
                        "{}, mas não consigo fazer o resto com precisão. \
                         Faça esse passo pelo controle remoto.",
                        juntar(&feitas)
                    )
                };
                return Relato {
                    desfecho: Desfecho::Aviso,
                    mensagem,
                };
            }
            Err(e) => {
                let antes = if feitas.is_empty() {
                    String::new()
                } else {
                    format!("{}, mas ", juntar(&feitas))
                };
                return Relato {
                    desfecho: Desfecho::Erro,
                    mensagem: format!("{antes}não deu: {e}"),
                };
            }
        }
    }
    Relato {
        desfecho: Desfecho::Feito,
        mensagem: juntar(&feitas),
    }
}

/// Uma automação da conta, como o servidor manda junto do pedido de voz.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutomacaoDeVoz {
    pub nome: String,
    pub passos: Vec<crate::automacao::Passo>,
}

impl AutomacaoDeVoz {
    /// Fecha programas ou mexe na energia: a voz confirma antes.
    pub fn destrutiva(&self) -> bool {
        use crate::automacao::Acao as P;
        self.passos
            .iter()
            .any(|p| matches!(p.acao, P::Close { .. } | P::CloseAll | P::Power { .. }))
    }
}

/// O computador de verdade.
pub struct Real {
    injetor: Box<dyn crate::injector::InputInjector>,
    /// A última leitura da janela, para acionar o item escolhido nela.
    janela: Option<super::acessibilidade::Janela>,
    automacoes: Vec<AutomacaoDeVoz>,
}

impl Real {
    pub fn novo() -> Real {
        Real {
            injetor: crate::injector::controller(),
            janela: None,
            automacoes: Vec::new(),
        }
    }

    /// As automações da conta, para "roda a automação X".
    pub fn com_automacoes(mut self, automacoes: Vec<AutomacaoDeVoz>) -> Real {
        self.automacoes = automacoes;
        self
    }
}

impl Default for Real {
    fn default() -> Self {
        Real::novo()
    }
}

/// A lista de instalados demora (menu Iniciar + PowerShell): guardada por
/// alguns minutos.
pub fn instalados_em_cache() -> Vec<AppInfo> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<Option<(Instant, Vec<AppInfo>)>> = Mutex::new(None);
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((quando, lista)) = c.as_ref() {
        if quando.elapsed() < Duration::from_secs(600) {
            return lista.clone();
        }
    }
    #[allow(unused_mut)]
    let mut lista = crate::apps::list(crate::apps::AppKind::Installed);
    // O Finder não fica na pasta de Aplicativos, e é o que a pessoa chama de
    // "explorador de arquivos".
    #[cfg(target_os = "macos")]
    lista.push(AppInfo {
        id: "/System/Library/CoreServices/Finder.app".into(),
        name: "Finder".into(),
        icon: None,
    });
    *c = Some((Instant::now(), lista.clone()));
    lista
}

/// Abre o endereço no navegador padrão.
///
/// No Windows, pelo `ShellExecuteW` com "open", que é o que o próprio sistema
/// faz ao clicar num link. Antes era `explorer.exe <endereço>`, e num
/// computador de verdade isso abriu o **explorador de arquivos** em vez do
/// YouTube: o Explorer só repassa o endereço ao navegador em certas condições
/// (sessão, elevação, a instância que já está aberta), e quando não repassa
/// abre a pasta padrão, sem erro nenhum.
#[cfg(windows)]
fn abrir_no_navegador(url: &str) -> Result<(), String> {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let endereco = HSTRING::from(url);
    // SAFETY: as duas strings vivem até a chamada voltar, e o resto é nulo.
    let r = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &endereco,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // A documentação: acima de 32 é sucesso; o resto é um código de erro.
    let codigo = r.0 as isize;
    if codigo > 32 {
        Ok(())
    } else {
        Err(format!("o Windows não abriu (erro {codigo})"))
    }
}

/// Pelo `open`, que faz o mesmo que um clique no endereço ou na pasta.
#[cfg(target_os = "macos")]
fn abrir_com_o_mac(alvo: &str) -> Result<(), String> {
    let saida = std::process::Command::new("/usr/bin/open")
        .arg(alvo)
        .output()
        .map_err(|e| format!("não abri: {e}"))?;
    if saida.status.success() {
        Ok(())
    } else {
        Err("o Mac não abriu".into())
    }
}

#[cfg(target_os = "macos")]
fn abrir_no_navegador(url: &str) -> Result<(), String> {
    abrir_com_o_mac(url)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn abrir_no_navegador(url: &str) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("não abri o navegador: {e}"))
}

impl Computador for Real {
    fn abrir_url(&mut self, url: &str) -> Result<(), String> {
        // Só endereços que nós mesmos montamos: https e já codificados. Vai
        // como argumento de processo, sem passar por um shell.
        if !url.starts_with("https://") || url.contains(char::is_whitespace) {
            return Err("endereço inválido".into());
        }
        abrir_no_navegador(url)
    }
    fn instalados(&mut self) -> Vec<AppInfo> {
        instalados_em_cache()
    }
    fn abertos(&mut self) -> Vec<AppInfo> {
        crate::apps::list(crate::apps::AppKind::Running)
    }
    fn abrir(&mut self, id: &str) -> Result<(), String> {
        crate::apps::launch(id)
    }
    fn fechar(&mut self, pid: &str) -> Result<(), String> {
        // No Mac, pedindo: o programa pergunta sobre o que não foi salvo.
        #[cfg(target_os = "macos")]
        {
            let pid = pid.parse().map_err(|_| "programa inválido".to_string())?;
            crate::mac::pedir_para_fechar(pid)
        }
        #[cfg(not(target_os = "macos"))]
        crate::apps::close(pid)
    }
    fn focar(&mut self, pid: &str) -> Result<(), String> {
        let pid = pid
            .parse::<u32>()
            .map_err(|_| "programa inválido".to_string())?;
        crate::janelas::focar(pid)
    }
    #[cfg(target_os = "macos")]
    fn atalho(&mut self, atalho: Atalho) -> Result<(), String> {
        use super::acessibilidade::{janela_do_mac, NaJanela};
        // Pelos botões da própria janela: ⌘W fecharia só a aba, e maximizar
        // não tem tecla.
        let feito = match atalho {
            Atalho::FecharJanela => janela_do_mac(NaJanela::Fechar),
            Atalho::MinimizarJanela => janela_do_mac(NaJanela::Minimizar),
            Atalho::MaximizarJanela => janela_do_mac(NaJanela::Maximizar),
            _ => return self.teclas(&atalho.teclas()),
        };
        feito.or_else(|e| {
            crate::diario(&format!("IA por voz: {e}; indo pelas teclas"));
            self.teclas(&atalho.teclas())
        })
    }
    fn teclas(&mut self, acao: &crate::input::InputAction) -> Result<(), String> {
        use crate::input::{InputAction, Modifier};
        // Sem a permissão, o Mac joga fora cliques e teclas sem avisar: dizer
        // "feito" seria mentira.
        #[cfg(target_os = "macos")]
        super::acessibilidade::exigir_permissao()?;
        // Um texto ditado vai **colado** (área de transferência + Ctrl+V), e
        // não digitado. No MateBook, digitado como caracteres Unicode, ele
        // saiu trocado no Bloco de Notas — de uma vez ("oi " e só "o"
        // depois) e até letra por letra ("oi oo   rrrrio") — porque algo no
        // caminho (o método de entrada, as sugestões do teclado de tablet)
        // mexe nessas teclas. Colar não depende de teclado nem de idioma.
        if let InputAction::KeyText { text } = acao {
            let mut area = crate::clipboard::Clipboard::new();
            let antes = area.read();
            if area.write(text).is_ok() {
                if super::acessibilidade::colar().is_err() {
                    self.injetor.apply(&InputAction::KeyCombo {
                        modifiers: vec![Modifier::Ctrl],
                        key: "v".into(),
                    })?;
                }
                crate::diario(&format!(
                    "IA por voz: texto colado ({} letras)",
                    text.chars().count()
                ));
                // O programa lê a área de transferência quando recebe o
                // Ctrl+V; trocar antes disso colaria o texto antigo.
                std::thread::sleep(ANTES_DE_DEVOLVER);
                if let Some(t) = antes {
                    let _ = area.write(&t);
                }
                return Ok(());
            }
            // Sem a área de transferência (outro programa a segurando):
            // letra por letra, como antes.
            crate::diario("IA por voz: área de transferência ocupada; digitando letra por letra");
            for (i, c) in text.chars().enumerate() {
                if i > 0 {
                    std::thread::sleep(ENTRE_LETRAS);
                }
                self.injetor.apply(&InputAction::KeyText {
                    text: c.to_string(),
                })?;
            }
            return Ok(());
        }
        self.injetor.apply(acao)
    }
    fn midia(&mut self, acao: crate::input::MediaAction) -> Result<(), String> {
        self.injetor.media(acao)
    }
    fn brilho(&mut self, nivel: Option<u8>, passo: Option<i16>) -> Result<(), String> {
        crate::brightness::ajustar(nivel, passo).map(|_| ())
    }
    fn energia(&mut self, acao: crate::protocol::PowerAction) -> Result<(), String> {
        crate::power::apply(acao)
    }
    fn ler_janela(&mut self) -> Result<Leitura, String> {
        let inicio = std::time::Instant::now();
        let janela = super::acessibilidade::ler()?;
        // Só quantidades no diário: os nomes da página são da pessoa.
        crate::diario(&format!(
            "IA por voz: janela lida em {:.1} s ({} itens)",
            inicio.elapsed().as_secs_f32(),
            janela.leitura.itens.len()
        ));
        let leitura = janela.leitura.clone();
        self.janela = Some(janela);
        Ok(leitura)
    }
    fn acionar(&mut self, i: usize) -> Result<(), String> {
        let janela = self
            .janela
            .as_ref()
            .ok_or_else(|| "a janela não foi lida".to_string())?;
        super::acessibilidade::acionar(janela, i)
    }
    fn campo_de_senha(&mut self) -> bool {
        super::acessibilidade::campo_de_senha()
    }
    fn desempatar(&mut self, alvo: &str, nomes: &[String]) -> Option<usize> {
        super::desempatar(alvo, nomes)
    }
    fn esperar(&mut self, tempo: std::time::Duration) {
        std::thread::sleep(tempo);
    }
    fn janela_da_frente(&mut self) -> Option<(isize, String)> {
        super::acessibilidade::janela_da_frente()
    }
    fn focar_item(&mut self, i: usize) -> Result<(), String> {
        let janela = self
            .janela
            .as_ref()
            .ok_or_else(|| "a janela não foi lida".to_string())?;
        super::acessibilidade::focar(janela, i)
    }
    fn medir(&mut self) -> crate::system_info::SystemSnapshot {
        // O uso do processador é a diferença entre duas medidas.
        let mut monitor = crate::system_info::Monitor::new();
        std::thread::sleep(std::time::Duration::from_millis(300));
        monitor.snapshot()
    }
    fn abrir_local(&mut self, destino: &str) -> Result<(), String> {
        // Só o que a tabela fixa de `acoes::Local` produz.
        if cfg!(windows) && (destino.starts_with("shell:") || destino.starts_with("ms-settings:")) {
            return abrir_no_navegador(destino);
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(pasta) = destino.strip_prefix("pasta:") {
                // `join` com um caminho que começa em "/" fica só com ele.
                let casa = std::env::var_os("HOME").ok_or("não achei a sua pasta")?;
                let caminho = std::path::PathBuf::from(casa).join(pasta);
                return abrir_com_o_mac(&caminho.to_string_lossy());
            }
            if destino.starts_with("x-apple.systempreferences:") {
                return abrir_com_o_mac(destino);
            }
        }
        Err("lugar inválido".into())
    }
    fn tema(&mut self, escuro: bool) -> Result<(), String> {
        #[cfg(windows)]
        {
            use crate::sem_janela::SemJanela;
            let valor = if escuro { "0" } else { "1" };
            for chave in ["AppsUseLightTheme", "SystemUsesLightTheme"] {
                let ok = std::process::Command::new("reg")
                    .sem_janela()
                    .args([
                        "add",
                        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                        "/v",
                        chave,
                        "/t",
                        "REG_DWORD",
                        "/d",
                        valor,
                        "/f",
                    ])
                    .status()
                    .map_err(|e| format!("não troquei o tema: {e}"))?
                    .success();
                if !ok {
                    return Err("o Windows não aceitou trocar o tema".into());
                }
            }
            // Sem o aviso, os programas e a barra de tarefas só trocam de
            // cor quando o Windows reler a configuração (às vezes, só ao
            // entrar de novo).
            use windows::Win32::Foundation::{LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::{
                SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
            };
            let area: Vec<u16> = "ImmersiveColorSet\0".encode_utf16().collect();
            // SAFETY: `area` vive até o fim da chamada, que espera no máximo 2 s.
            unsafe {
                let _ = SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    WPARAM(0),
                    LPARAM(area.as_ptr() as isize),
                    SMTO_ABORTIFHUNG,
                    2000,
                    None,
                );
            }
            Ok(())
        }
        #[cfg(target_os = "macos")]
        {
            crate::mac::tema_escuro(escuro)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = escuro;
            Err("trocar o tema não existe neste sistema".into())
        }
    }
    fn automacoes(&mut self) -> Vec<(String, bool)> {
        self.automacoes
            .iter()
            .map(|a| (a.nome.clone(), a.destrutiva()))
            .collect()
    }
    fn rodar_automacao(&mut self, i: usize) -> Result<usize, String> {
        let automacao = self
            .automacoes
            .get(i)
            .ok_or_else(|| "a automação sumiu".to_string())?;
        let resultados = crate::automacao::executar(
            &automacao.passos,
            std::thread::sleep,
            crate::client::executar_passo,
        );
        Ok(resultados.iter().filter(|r| !r.ok).count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voz::acoes::{Atalho, ComandoVolume};

    #[derive(Default)]
    struct Falso {
        feito: Vec<String>,
        falhar: bool,
        /// O que cada leitura da janela devolve, em ordem (a última se repete).
        leituras: Vec<Leitura>,
        lidas: usize,
        senha: bool,
        /// A resposta do modelo ao desempate.
        desempate: Option<usize>,
        desempates: usize,
        esperas: usize,
        /// A janela da frente a cada olhada.
        frentes: Vec<(isize, String)>,
        /// (nome, destrutiva) de cada automação da conta.
        automacoes_da_conta: Vec<(String, bool)>,
        medida: crate::system_info::SystemSnapshot,
    }

    fn app(id: &str, nome: &str) -> AppInfo {
        AppInfo {
            id: id.into(),
            name: nome.into(),
            icon: None,
        }
    }

    impl Computador for Falso {
        fn abrir_url(&mut self, url: &str) -> Result<(), String> {
            self.feito.push(format!("url {url}"));
            Ok(())
        }
        fn instalados(&mut self) -> Vec<AppInfo> {
            vec![
                app("spotify.lnk", "Spotify"),
                app("word.lnk", "Word"),
                app("wm", "Word Mobile"),
            ]
        }
        fn abertos(&mut self) -> Vec<AppInfo> {
            vec![app("42", "Google Chrome")]
        }
        fn abrir(&mut self, id: &str) -> Result<(), String> {
            if self.falhar {
                return Err("sem permissão".into());
            }
            self.feito.push(format!("abrir {id}"));
            Ok(())
        }
        fn fechar(&mut self, pid: &str) -> Result<(), String> {
            self.feito.push(format!("fechar {pid}"));
            Ok(())
        }
        fn focar(&mut self, pid: &str) -> Result<(), String> {
            self.feito.push(format!("focar {pid}"));
            Ok(())
        }
        fn teclas(&mut self, acao: &crate::input::InputAction) -> Result<(), String> {
            self.feito.push(format!("teclas {acao:?}"));
            Ok(())
        }
        fn midia(&mut self, acao: crate::input::MediaAction) -> Result<(), String> {
            self.feito.push(format!("midia {acao:?}"));
            Ok(())
        }
        fn brilho(&mut self, nivel: Option<u8>, passo: Option<i16>) -> Result<(), String> {
            self.feito.push(format!("brilho {nivel:?} {passo:?}"));
            Ok(())
        }
        fn energia(&mut self, acao: crate::protocol::PowerAction) -> Result<(), String> {
            self.feito.push(format!("energia {acao:?}"));
            Ok(())
        }
        fn ler_janela(&mut self) -> Result<Leitura, String> {
            let i = self.lidas.min(self.leituras.len().saturating_sub(1));
            self.lidas += 1;
            Ok(self.leituras.get(i).cloned().unwrap_or_default())
        }
        fn acionar(&mut self, i: usize) -> Result<(), String> {
            let ultima = (self.lidas - 1).min(self.leituras.len() - 1);
            let nome = self.leituras[ultima].itens[i].nome.clone();
            self.feito.push(format!("acionar {nome}"));
            Ok(())
        }
        fn campo_de_senha(&mut self) -> bool {
            self.senha
        }
        fn desempatar(&mut self, _alvo: &str, _nomes: &[String]) -> Option<usize> {
            self.desempates += 1;
            self.desempate
        }
        fn esperar(&mut self, _tempo: std::time::Duration) {
            self.esperas += 1;
        }
        fn focar_item(&mut self, i: usize) -> Result<(), String> {
            let ultima = (self.lidas - 1).min(self.leituras.len() - 1);
            let nome = self.leituras[ultima].itens[i].nome.clone();
            self.feito.push(format!("focar campo {nome}"));
            Ok(())
        }
        fn medir(&mut self) -> crate::system_info::SystemSnapshot {
            self.medida.clone()
        }
        fn abrir_local(&mut self, destino: &str) -> Result<(), String> {
            self.feito.push(format!("local {destino}"));
            Ok(())
        }
        fn tema(&mut self, escuro: bool) -> Result<(), String> {
            self.feito.push(format!("tema escuro={escuro}"));
            Ok(())
        }
        fn automacoes(&mut self) -> Vec<(String, bool)> {
            self.automacoes_da_conta.clone()
        }
        fn rodar_automacao(&mut self, i: usize) -> Result<usize, String> {
            self.feito
                .push(format!("automação {}", self.automacoes_da_conta[i].0));
            Ok(0)
        }
        fn janela_da_frente(&mut self) -> Option<(isize, String)> {
            // Cada olhada tira uma da fila; vazia, fica a última.
            if self.frentes.len() > 1 {
                Some(self.frentes.remove(0))
            } else {
                self.frentes.first().cloned()
            }
        }
    }

    #[test]
    fn acha_o_programa_pelo_nome_falado() {
        let lista = vec![
            app("1", "Microsoft Word"),
            app("2", "Word Mobile"),
            app("3", "Spotify"),
        ];
        assert_eq!(achar("word", &lista).unwrap().id, "1");
        assert_eq!(achar("Spotify", &lista).unwrap().id, "3");
        assert_eq!(achar("o spotify aí", &lista).unwrap().id, "3");
        assert!(achar("excel", &lista).is_none());
        assert!(achar("o", &lista).is_none());
    }

    #[test]
    fn acha_o_aberto_pelo_nome_do_processo() {
        let abertos = vec![
            app("10", "notepad"),
            app("11", "WINWORD"),
            app("12", "chrome"),
        ];
        assert_eq!(achar_aberto("bloco de notas", &abertos).unwrap().id, "10");
        assert_eq!(achar_aberto("o Word", &abertos).unwrap().id, "11");
        assert_eq!(achar_aberto("google chrome", &abertos).unwrap().id, "12");
        assert!(achar_aberto("excel", &abertos).is_none());
    }

    #[test]
    fn a_tabela_de_programas_e_valida() {
        let t: serde_json::Value =
            serde_json::from_str(include_str!("../../assets/voz/programas.json")).unwrap();
        for (nome, processos) in t.as_object().unwrap() {
            if nome.starts_with('_') {
                continue;
            }
            assert_eq!(&normalizar(nome), nome, "chave não normalizada: {nome}");
            assert!(
                !processos.as_array().unwrap().is_empty(),
                "{nome} sem processo"
            );
        }
    }

    #[test]
    fn pesquisa_e_programa_na_sequencia() {
        let mut pc = Falso::default();
        let r = executar(
            &[
                Acao::AbrirPrograma {
                    nome: "spotify".into(),
                },
                Acao::Volume {
                    comando: ComandoVolume::Aumentar,
                },
            ],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Feito);
        assert_eq!(r.mensagem, "Abrindo spotify, Aumentando o volume");
        assert_eq!(pc.feito, ["abrir spotify.lnk", "midia VolumeUp"]);
    }

    #[test]
    fn site_conhecido_abre_o_dominio_e_desconhecido_pesquisa() {
        let mut pc = Falso::default();
        executar(
            &[Acao::AbrirSite {
                site: "gmail".into(),
            }],
            false,
            &mut pc,
        );
        executar(
            &[Acao::AbrirSite {
                site: "padaria do zé".into(),
            }],
            false,
            &mut pc,
        );
        assert_eq!(pc.feito[0], "url https://mail.google.com");
        assert!(pc.feito[1].starts_with("url https://www.google.com/search?q=padaria"));
    }

    #[test]
    fn aviso_depois_de_fazer_a_parte_segura() {
        let mut pc = Falso::default();
        let r = executar(
            &[
                Acao::Pesquisar {
                    onde: Lugar::Youtube,
                    termos: "lofi".into(),
                },
                Acao::LerEClicar {
                    alvo: "primeiro vídeo".into(),
                },
            ],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Aviso);
        assert!(r
            .mensagem
            .starts_with("Pesquisando \"lofi\" no YouTube, mas não consigo"));
        assert!(
            !r.mensagem.contains("tela"),
            "o aviso não fala de tela: {}",
            r.mensagem
        );
        assert_eq!(pc.feito.len(), 1);
    }

    use crate::voz::clicar::{Item, Tipo};

    fn video(nome: &str, v: &str) -> Item {
        Item {
            nome: nome.into(),
            tipo: Tipo::Link,
            endereco: Some(format!("https://www.youtube.com/watch?v={v}")),
        }
    }

    fn botao(nome: &str) -> Item {
        Item {
            nome: nome.into(),
            tipo: Tipo::Botao,
            endereco: None,
        }
    }

    fn pagina(endereco: &str, itens: Vec<Item>) -> Leitura {
        Leitura {
            titulo: "YouTube".into(),
            endereco: Some(endereco.into()),
            itens,
        }
    }

    #[test]
    fn pesquisa_e_clica_quando_a_pagina_aparece() {
        // A primeira leitura ainda pega a página vazia; a segunda, a busca.
        let mut pc = Falso {
            leituras: vec![
                pagina("youtube.com", vec![]),
                pagina(
                    "youtube.com/results?search_query=lofi",
                    vec![video("Lofi para estudar", "a"), video("Lofi chuva", "b")],
                ),
            ],
            ..Default::default()
        };
        let r = executar(
            &[
                Acao::Pesquisar {
                    onde: Lugar::Youtube,
                    termos: "lofi".into(),
                },
                Acao::LerEClicar {
                    alvo: "primeiro vídeo".into(),
                },
            ],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Feito, "{}", r.mensagem);
        assert_eq!(pc.feito.last().unwrap(), "acionar Lofi para estudar");
        // A espera antes da primeira leitura e mais uma entre as duas.
        assert_eq!(pc.esperas, 2);
    }

    #[test]
    fn sem_o_item_avisa_depois_de_esperar_a_pagina() {
        let mut pc = Falso {
            leituras: vec![pagina("youtube.com", vec![botao("Pesquisar")])],
            ..Default::default()
        };
        let r = executar(
            &[
                Acao::Pesquisar {
                    onde: Lugar::Youtube,
                    termos: "lofi".into(),
                },
                Acao::LerEClicar {
                    alvo: "primeiro vídeo".into(),
                },
            ],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Aviso);
        assert_eq!(pc.lidas, 16, "lê até o limite e desiste");
    }

    #[test]
    fn clique_sozinho_espera_pouco() {
        let mut pc = Falso {
            leituras: vec![pagina("youtube.com/watch?v=a", vec![botao("Inscrever-se")])],
            ..Default::default()
        };
        let clicar = |alvo: &str| Acao::LerEClicar { alvo: alvo.into() };
        let r = executar(&[clicar("pular anúncio")], false, &mut pc);
        // Sem abrir site: lê de novo por até 3 s (6 leituras) e avisa.
        assert_eq!((r.desfecho, pc.lidas, pc.esperas), (Desfecho::Aviso, 6, 5));
        let r = executar(&[clicar("inscrever-se")], false, &mut pc);
        assert_eq!(r.desfecho, Desfecho::Feito);
        assert_eq!(r.mensagem, "Clicando em \"inscrever-se\"");
    }

    #[test]
    fn primeira_leitura_sem_a_pagina() {
        // Como no Gmail do MateBook: a primeira leitura só tem a barra do
        // navegador; a segunda, a lista de e-mails.
        let barra = pagina("mail.google.com/mail/u/0/#inbox", vec![botao("Recarregar")]);
        let lista = pagina(
            "mail.google.com/mail/u/0/#inbox",
            vec![
                botao("Recarregar"),
                Item {
                    nome: "AliExpress".into(),
                    tipo: Tipo::ItemDeLista,
                    endereco: None,
                },
            ],
        );
        let mut pc = Falso {
            leituras: vec![barra, lista],
            ..Default::default()
        };
        let r = executar(
            &[Acao::LerEClicar {
                alvo: "email do Ali Express".into(),
            }],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Feito, "{}", r.mensagem);
        assert_eq!(pc.feito.last().unwrap(), "acionar AliExpress");
    }

    #[test]
    fn desempate_pelo_modelo() {
        let lista = pagina(
            "mail.google.com",
            vec![
                Item {
                    nome: "João Silva, Reunião amanhã".into(),
                    tipo: Tipo::ItemDeLista,
                    endereco: None,
                },
                Item {
                    nome: "João Pedro, Fotos".into(),
                    tipo: Tipo::ItemDeLista,
                    endereco: None,
                },
            ],
        );
        let alvo = Acao::LerEClicar {
            alvo: "email do joão pedro".into(),
        };
        // Os dois têm "joão"; só um tem "pedro" também: a regra resolve.
        let mut pc = Falso {
            leituras: vec![lista.clone()],
            ..Default::default()
        };
        assert_eq!(executar(&[alvo], false, &mut pc).desfecho, Desfecho::Feito);
        assert_eq!(pc.desempates, 0);

        // "email do joão": dois candidatos, o modelo escolhe o segundo.
        let mut pc = Falso {
            leituras: vec![lista.clone()],
            desempate: Some(1),
            ..Default::default()
        };
        let r = executar(
            &[Acao::LerEClicar {
                alvo: "email do joão".into(),
            }],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Feito);
        assert_eq!(pc.desempates, 1);
        assert!(pc.feito.last().unwrap().starts_with("acionar João"));

        // O modelo não escolhe nenhum: aviso, sem clicar.
        let mut pc = Falso {
            leituras: vec![lista],
            desempate: None,
            ..Default::default()
        };
        let r = executar(
            &[Acao::LerEClicar {
                alvo: "email do joão".into(),
            }],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Aviso);
        assert!(pc.feito.is_empty());
    }

    #[test]
    fn nunca_clica_em_compra_nem_em_pagina_de_pagamento() {
        let mut pc = Falso {
            leituras: vec![pagina("loja.com.br/produto", vec![botao("Comprar agora")])],
            ..Default::default()
        };
        let clicar = Acao::LerEClicar {
            alvo: "comprar agora".into(),
        };
        let r = executar(std::slice::from_ref(&clicar), false, &mut pc);
        assert_eq!(
            (r.desfecho, r.mensagem.as_str()),
            (Desfecho::Recusado, AVISO_FINANCEIRO)
        );
        assert!(pc.feito.is_empty());

        let mut pc = Falso {
            leituras: vec![pagina("loja.com.br/checkout", vec![botao("Continuar")])],
            ..Default::default()
        };
        let r = executar(
            &[Acao::LerEClicar {
                alvo: "continuar".into(),
            }],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Recusado);
        assert!(pc.feito.is_empty());
    }

    #[test]
    fn abre_o_programa_e_espera_ele_aparecer_para_digitar() {
        let pedido = [
            Acao::AbrirPrograma {
                nome: "word".into(),
            },
            Acao::Digitar { texto: "oi".into() },
        ];
        // O terminal na frente; na terceira olhada, o Word.
        let mut pc = Falso {
            frentes: vec![
                (1, "Windows PowerShell".into()),
                (1, "Windows PowerShell".into()),
                (1, "Windows PowerShell".into()),
                (2, "Documento1 - Word".into()),
            ],
            ..Default::default()
        };
        let r = executar(&pedido, false, &mut pc);
        assert_eq!(r.desfecho, Desfecho::Feito, "{}", r.mensagem);
        assert!(pc.feito.last().unwrap().starts_with("teclas"));

        // O programa nunca aparece: não digita no terminal.
        let mut pc = Falso {
            frentes: vec![(1, "Windows PowerShell".into())],
            ..Default::default()
        };
        let r = executar(&pedido, false, &mut pc);
        assert_eq!(r.desfecho, Desfecho::Aviso);
        assert!(r.mensagem.starts_with("Abrindo"), "{}", r.mensagem);
        assert!(!pc.feito.iter().any(|f| f.starts_with("teclas")));

        // Já estava aberto e na frente: o título basta.
        let mut pc = Falso {
            frentes: vec![(3, "Sem título - Word".into())],
            ..Default::default()
        };
        assert_eq!(executar(&pedido, false, &mut pc).desfecho, Desfecho::Feito);
    }

    #[test]
    fn nomes_dos_programas_do_mac() {
        assert_eq!(nome_no_mac("a Calculadora"), Some("Calculator"));
        assert_eq!(nome_no_mac("calendário"), Some("Calendar"));
        assert_eq!(nome_no_mac("Pré-visualização"), Some("Preview"));
        assert_eq!(nome_no_mac("explorador de arquivos"), Some("Finder"));
        assert_eq!(nome_no_mac("spotify"), None);
        // Todos já escritos como a comparação os vê.
        for (falado, _) in NOMES_NO_MAC {
            assert_eq!(normalizar(falado), *falado);
        }
        let lista = [app("1", "Notes"), app("2", "TextEdit")];
        let achado = procurar("bloco de notas", &lista).map(|a| a.id.as_str());
        assert_eq!(
            achado,
            cfg!(target_os = "macos").then_some("2"),
            "o nome do Mac só vale no Mac"
        );
    }

    #[test]
    fn nome_de_programa_falado_errado() {
        let lista = vec![
            app("1", "Spotify"),
            app("2", "PowerPoint"),
            app("3", "Microsoft Word"),
            app("4", "Paint"),
        ];
        assert_eq!(achar("spotfy", &lista).map(|a| a.id.as_str()), Some("1"));
        assert_eq!(
            achar("power point", &lista).map(|a| a.id.as_str()),
            Some("2")
        );
        assert_eq!(achar("words", &lista).map(|a| a.id.as_str()), Some("3"));
        // Nome curto: só igual ("pint" não vira Paint).
        assert!(achar("pint", &lista).is_none());
        assert_eq!(distancia_de_edicao("spotify", "spotfy"), 1);
    }

    #[test]
    fn perguntas_sobre_o_computador() {
        let m = crate::system_info::SystemSnapshot {
            cpu_percent: 23.4,
            memory_used: 8 * 1_073_741_824,
            memory_total: 16 * 1_073_741_824,
            disk_used: 300 * 1_073_741_824,
            disk_total: 476 * 1_073_741_824,
            disk_name: "C:\\".into(),
            battery_percent: Some(76),
            on_battery: Some(false),
            ..Default::default()
        };
        assert_eq!(
            responder(Informacao::Bateria, &m, &[]),
            "Bateria em 76%, na tomada."
        );
        assert_eq!(
            responder(Informacao::Memoria, &m, &[]),
            "Memória: 8,0 GB de 16,0 GB em uso (50%)."
        );
        assert_eq!(
            responder(Informacao::Processador, &m, &[]),
            "Processador em 23%."
        );
        assert_eq!(
            responder(Informacao::Disco, &m, &[]),
            "Disco C: 176,0 GB livres de 476,0 GB."
        );
        let abertos = vec![app("1", "Chrome"), app("2", "chrome"), app("3", "Spotify")];
        assert_eq!(
            responder(Informacao::ProgramasAbertos, &m, &abertos),
            "Abertos: Chrome, Spotify."
        );
        let mut pc = Falso {
            medida: m,
            ..Default::default()
        };
        let r = executar(
            &[Acao::Informar {
                o_que: Informacao::Bateria,
            }],
            false,
            &mut pc,
        );
        assert_eq!(
            (r.desfecho, r.mensagem.as_str()),
            (Desfecho::Feito, "Bateria em 76%, na tomada.")
        );
    }

    #[test]
    fn volta_pro_topo_e_programa_que_e_site() {
        let mut pc = Falso::default();
        let r = executar(
            &[Acao::FocarPrograma {
                nome: "topo".into(),
            }],
            false,
            &mut pc,
        );
        assert_eq!(r.mensagem, "Voltando para o começo da página");
        assert_eq!(
            pc.feito,
            vec![format!("teclas {:?}", Atalho::InicioDaPagina.teclas())]
        );

        // "Abre o gmail" como programa: abre o site.
        let mut pc = Falso::default();
        let r = executar(
            &[Acao::AbrirPrograma {
                nome: "gmail".into(),
            }],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Feito);
        assert_eq!(pc.feito, vec!["url https://mail.google.com"]);

        // Trazer para a frente o que está fechado: abre.
        let mut pc = Falso::default();
        executar(
            &[Acao::FocarPrograma {
                nome: "youtube".into(),
            }],
            false,
            &mut pc,
        );
        assert_eq!(pc.feito, vec!["url https://youtube.com"]);
    }

    #[test]
    fn pastas_configuracoes_e_tema() {
        use crate::voz::acoes::Local;
        let mut pc = Falso::default();
        let r = executar(
            &[
                Acao::AbrirLocal {
                    lugar: Local::Downloads,
                },
                Acao::Tema {
                    modo: ModoDoTema::Escuro,
                },
            ],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Feito);
        assert_eq!(
            r.mensagem,
            "Abrindo a pasta Downloads, Ligando o modo escuro"
        );
        assert_eq!(
            pc.feito,
            vec![
                format!("local {}", Local::Downloads.destino()),
                "tema escuro=true".into()
            ]
        );
    }

    #[test]
    fn automacao_pelo_nome_e_confirmacao_quando_perigosa() {
        let rodar = |nome: &str| [Acao::RodarAutomacao { nome: nome.into() }];
        let mut pc = Falso {
            automacoes_da_conta: vec![
                ("Modo Reunião".into(), false),
                ("Fim do expediente".into(), true),
            ],
            ..Default::default()
        };
        let r = executar(&rodar("modo reuniao"), false, &mut pc);
        assert_eq!(r.desfecho, Desfecho::Feito);
        assert_eq!(r.mensagem, "Rodando a automação \"Modo Reunião\"");
        // Fecha programas ou suspende: confirma antes.
        let r = executar(&rodar("fim do expediente"), false, &mut pc);
        assert_eq!(r.desfecho, Desfecho::Confirmar);
        assert_eq!(pc.feito, vec!["automação Modo Reunião"]);
        let r = executar(&rodar("fim do expediente"), true, &mut pc);
        assert_eq!(r.desfecho, Desfecho::Feito);
        // Nome que não existe: erro com o nome.
        let r = executar(&rodar("modo festa"), false, &mut pc);
        assert_eq!(r.desfecho, Desfecho::Erro);
        assert!(r.mensagem.contains("modo festa"));
    }

    #[test]
    fn escreve_no_campo_pelo_nome() {
        let campo = |nome: &str| Item {
            nome: nome.into(),
            tipo: Tipo::Campo,
            endereco: None,
        };
        let gmail = pagina(
            "mail.google.com/mail/u/0/#inbox?compose=new",
            vec![
                botao("Assunto do e-mail"),
                campo("Para destinatários"),
                campo("Assunto"),
                campo("Corpo da mensagem"),
            ],
        );
        let mut pc = Falso {
            leituras: vec![gmail],
            ..Default::default()
        };
        let r = executar(
            &[Acao::EscreverEm {
                campo: "assunto".into(),
                texto: "reunião amanhã".into(),
            }],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Feito, "{}", r.mensagem);
        assert_eq!(r.mensagem, "Escrevendo \"reunião amanhã\" em \"Assunto\"");
        assert_eq!(pc.feito[0], "focar campo Assunto");
        assert!(pc.feito[1].starts_with("teclas"));

        // O clique não pega campos: "clica em assunto" acha o botão.
        let mut pc = Falso {
            leituras: vec![pagina(
                "x.com",
                vec![campo("Assunto"), botao("Assunto do e-mail")],
            )],
            ..Default::default()
        };
        let r = executar(
            &[Acao::LerEClicar {
                alvo: "assunto".into(),
            }],
            false,
            &mut pc,
        );
        assert_eq!(
            pc.feito.last().unwrap(),
            "acionar Assunto do e-mail",
            "{}",
            r.mensagem
        );

        // Campo de senha (o foco diz): não escreve.
        let mut pc = Falso {
            leituras: vec![pagina("x.com", vec![campo("Código")])],
            senha: true,
            ..Default::default()
        };
        let r = executar(
            &[Acao::EscreverEm {
                campo: "código".into(),
                texto: "123".into(),
            }],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Recusado);
        assert!(!pc.feito.iter().any(|f| f.starts_with("teclas")));
    }

    #[test]
    fn nao_digita_em_campo_de_senha() {
        let mut pc = Falso {
            senha: true,
            ..Default::default()
        };
        let r = executar(
            &[Acao::Digitar {
                texto: "minhasenha".into(),
            }],
            false,
            &mut pc,
        );
        assert_eq!(
            (r.desfecho, r.mensagem.as_str()),
            (Desfecho::Recusado, AVISO_SENHA)
        );
        assert!(pc.feito.is_empty());
    }

    #[test]
    fn aviso_sozinho() {
        let mut pc = Falso::default();
        let r = executar(&[Acao::NaoConsigo { motivo: "x".into() }], false, &mut pc);
        assert_eq!((r.desfecho, r.mensagem.as_str()), (Desfecho::Aviso, AVISO));
    }

    #[test]
    fn recusa_nao_faz_nada() {
        let mut pc = Falso::default();
        let r = executar(
            &[
                Acao::AbrirSite {
                    site: "ifood".into(),
                },
                Acao::Recusar { motivo: "x".into() },
            ],
            true,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Recusado);
        assert!(pc.feito.is_empty());
    }

    #[test]
    fn destrutiva_pede_confirmacao_antes_de_tudo() {
        let mut pc = Falso::default();
        let acoes = [
            Acao::Atalho {
                nome: Atalho::NovaAba,
            },
            Acao::FecharPrograma {
                nome: "chrome".into(),
            },
        ];
        let r = executar(&acoes, false, &mut pc);
        assert_eq!(r.desfecho, Desfecho::Confirmar);
        assert!(pc.feito.is_empty(), "nada antes de confirmar");
        assert!(r.mensagem.contains("Fechando chrome"));

        let r = executar(&acoes, true, &mut pc);
        assert_eq!(r.desfecho, Desfecho::Feito);
        assert_eq!(pc.feito.last().unwrap(), "fechar 42");
    }

    #[test]
    fn falha_diz_o_que_ja_foi_feito() {
        let mut pc = Falso {
            falhar: true,
            ..Default::default()
        };
        let r = executar(
            &[
                Acao::Volume {
                    comando: ComandoVolume::Mudo,
                },
                Acao::AbrirPrograma {
                    nome: "word".into(),
                },
            ],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Erro);
        assert_eq!(r.mensagem, "Silenciando, mas não deu: sem permissão");
    }

    #[test]
    fn programa_que_nao_existe() {
        let mut pc = Falso::default();
        let r = executar(
            &[Acao::AbrirPrograma {
                nome: "photoshop".into(),
            }],
            false,
            &mut pc,
        );
        assert_eq!(r.desfecho, Desfecho::Erro);
        assert!(r.mensagem.contains("não achei o programa photoshop"));
    }
}
