//! Executa as ações já filtradas pelas regras fixas e monta a frase que o app
//! mostra ("Pesquisando 'lofi' no YouTube").
//!
//! As ações que fazem algo no computador passam por [`Computador`], para que
//! a sequência (parar no aviso, pedir confirmação, juntar as frases) seja
//! testada sem mexer em nada de verdade.

use serde::{Deserialize, Serialize};

use super::acoes::{url_de_pesquisa, Acao, ComandoEnergia, Lugar};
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

/// Executa uma ação. `Ok(false)` = é um aviso (não executa, e para ali).
fn uma(acao: &Acao, pc: &mut dyn Computador) -> Result<bool, String> {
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
        Acao::Digitar { texto } => pc.teclas(&crate::input::InputAction::KeyText {
            text: texto.clone(),
        })?,
        Acao::Atalho { nome } => pc.teclas(&nome.teclas())?,
        Acao::Energia { comando } => pc.energia(match comando {
            ComandoEnergia::Desligar => crate::protocol::PowerAction::Shutdown,
            ComandoEnergia::Reiniciar => crate::protocol::PowerAction::Restart,
            ComandoEnergia::Suspender => crate::protocol::PowerAction::Suspend,
        })?,
        // Clicar por acessibilidade é o passo 4 do desenho; até lá, aviso.
        Acao::LerEClicar { .. } | Acao::NaoConsigo { .. } | Acao::Recusar { .. } => {
            return Ok(false)
        }
    }
    Ok(true)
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
    for acao in acoes {
        match uma(acao, pc) {
            Ok(true) => feitas.push(descrever(acao)),
            Ok(false) => {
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
}

impl Real {
    pub fn novo() -> Real {
        Real {
            injetor: crate::injector::controller(),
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voz::acoes::{Atalho, ComandoVolume};

    #[derive(Default)]
    struct Falso {
        feito: Vec<String>,
        falhar: bool,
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
