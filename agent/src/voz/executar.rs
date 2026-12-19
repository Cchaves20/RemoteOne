//! Executa as ações já filtradas pelas regras fixas e monta a frase que o app
//! mostra ("Pesquisando 'lofi' no YouTube").
//!
//! As ações que fazem algo no computador passam por [`Computador`], para que
//! a sequência (parar no aviso, pedir confirmação, juntar as frases) seja
//! testada sem mexer em nada de verdade.

use serde::{Deserialize, Serialize};

use super::acoes::{url_de_pesquisa, Acao, ComandoEnergia, Lugar};
use super::clicar::{self, Escolha, Leitura};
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
        achar(nome, &lista).map(|a| a.name.clone()),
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
    melhor(&|p| p == n)
        .or_else(|| melhor(&|p| cercado(p).contains(&cercado(&n))))
        .or_else(|| melhor(&|p| p.len() >= 3 && cercado(&n).contains(&cercado(p))))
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
    achar(nome, lista)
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
        Acao::FocarPrograma { nome } => format!("Trazendo {nome} para a frente"),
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
        Acao::NaoConsigo { .. } | Acao::Recusar { .. } => String::new(),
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
        let escolhido = match clicar::escolher(alvo, &leitura) {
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
        Acao::AbrirPrograma { nome } => {
            let lista = pc.instalados();
            let app = achar(nome, &lista).ok_or_else(|| format!("não achei o programa {nome}"))?;
            pc.abrir(&app.id)?
        }
        Acao::FecharPrograma { nome } => {
            let lista = pc.abertos();
            let app =
                achar_aberto(nome, &lista).ok_or_else(|| format!("{nome} não está aberto"))?;
            pc.fechar(&app.id)?
        }
        Acao::FocarPrograma { nome } => {
            let lista = pc.abertos();
            let app =
                achar_aberto(nome, &lista).ok_or_else(|| format!("{nome} não está aberto"))?;
            pc.focar(&app.id)?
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
        Acao::Atalho { nome } => pc.teclas(&nome.teclas())?,
        Acao::Energia { comando } => pc.energia(match comando {
            ComandoEnergia::Desligar => crate::protocol::PowerAction::Shutdown,
            ComandoEnergia::Reiniciar => crate::protocol::PowerAction::Restart,
            ComandoEnergia::Suspender => crate::protocol::PowerAction::Suspend,
        })?,
        Acao::LerEClicar { alvo } => return ler_e_clicar(alvo, esperar_pagina, pc),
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
        let perigosas: Vec<String> = acoes
            .iter()
            .filter(|a| a.destrutiva())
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
                if acoes[k + 1..]
                    .iter()
                    .any(|a| matches!(a, Acao::Digitar { .. } | Acao::Atalho { .. })) =>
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
            Ok(Passo::Feito) => {
                feitas.push(descrever(acao));
                abriu |= matches!(
                    acao,
                    Acao::Pesquisar { .. }
                        | Acao::AbrirSite { .. }
                        | Acao::AbrirPrograma { .. }
                        | Acao::FocarPrograma { .. }
                        | Acao::LerEClicar { .. }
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

/// O computador de verdade.
pub struct Real {
    injetor: Box<dyn crate::injector::InputInjector>,
    /// A última leitura da janela, para acionar o item escolhido nela.
    janela: Option<super::acessibilidade::Janela>,
}

impl Real {
    pub fn novo() -> Real {
        Real {
            injetor: crate::injector::controller(),
            janela: None,
        }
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
    let lista = crate::apps::list(crate::apps::AppKind::Installed);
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
        Err(format!("não abri o navegador (erro {codigo})"))
    }
}

#[cfg(not(windows))]
fn abrir_no_navegador(url: &str) -> Result<(), String> {
    let programa = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(programa)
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
        crate::apps::close(pid)
    }
    fn focar(&mut self, pid: &str) -> Result<(), String> {
        let pid = pid
            .parse::<u32>()
            .map_err(|_| "programa inválido".to_string())?;
        crate::janelas::focar(pid)
    }
    fn teclas(&mut self, acao: &crate::input::InputAction) -> Result<(), String> {
        use crate::input::{InputAction, Modifier};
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
