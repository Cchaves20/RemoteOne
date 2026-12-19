//! Regras fixas aplicadas à resposta do modelo, que valem mesmo se ele errar.
//!
//! As listas vêm de `assets/voz/regras.json` e os sites de
//! `assets/voz/sites.json` — os mesmos arquivos que `scripts/ia-voz/comparar.py`
//! usa para medir o modelo. A lógica é espelhada lá; o teste
//! `bate_com_o_script_nas_frases_de_teste` confere que as duas dão o mesmo
//! resultado nas frases de teste.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::Deserialize;

use super::acoes::Acao;

#[derive(Deserialize)]
struct Lista {
    palavras: HashSet<String>,
    expressoes: Vec<String>,
}

impl Lista {
    fn tem(&self, texto: &str) -> bool {
        let n = normalizar(texto);
        let cercado = format!(" {n} ");
        n.split(' ').any(|p| self.palavras.contains(p))
            || self
                .expressoes
                .iter()
                .any(|e| cercado.contains(&format!(" {e} ")))
    }
}

/// Palavras que apontam ("ali", "isso"): só contam quando o alvo é feito só
/// delas e das que as acompanham ("clica ali", "esse aqui"). "Ali Express",
/// como o celular escreve "AliExpress", é um nome.
#[derive(Deserialize)]
struct Apontar {
    palavras: HashSet<String>,
    acompanham: HashSet<String>,
}

impl Apontar {
    fn so_aponta(&self, texto: &str) -> bool {
        let n = normalizar(texto);
        let palavras: Vec<&str> = n.split(' ').filter(|p| !p.is_empty()).collect();
        palavras.iter().any(|p| self.palavras.contains(*p))
            && palavras
                .iter()
                .all(|p| self.palavras.contains(*p) || self.acompanham.contains(*p))
    }
}

#[derive(Deserialize)]
struct Regras {
    financeiro: Lista,
    visual: Lista,
    apontar: Apontar,
    pede_site: HashSet<String>,
}

fn regras() -> &'static Regras {
    static R: OnceLock<Regras> = OnceLock::new();
    R.get_or_init(|| {
        serde_json::from_str(include_str!("../../assets/voz/regras.json"))
            .expect("assets/voz/regras.json inválido")
    })
}

fn sites() -> &'static (HashMap<String, String>, HashMap<String, String>) {
    static S: OnceLock<(HashMap<String, String>, HashMap<String, String>)> = OnceLock::new();
    S.get_or_init(|| {
        let sites: HashMap<String, String> =
            serde_json::from_str(include_str!("../../assets/voz/sites.json"))
                .expect("assets/voz/sites.json inválido");
        let juntos = sites
            .iter()
            .map(|(k, v)| (k.replace(' ', ""), v.clone()))
            .collect();
        (sites, juntos)
    })
}

/// Minúsculas, sem acento, e tudo o que não é letra, número, `@`, `.` ou `$`
/// vira espaço (espaços repetidos viram um).
pub fn normalizar(texto: &str) -> String {
    let mut saida = String::with_capacity(texto.len());
    for c in texto.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c if c.is_alphanumeric() || matches!(c, '@' | '.' | '$') => c,
            _ => ' ',
        };
        saida.push(c);
    }
    saida.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 13 a 19 dígitos seguidos (espaço e hífen permitidos entre eles) que passam
/// no Luhn — o jeito de um número de cartão.
pub fn parece_cartao(texto: &str) -> bool {
    let mut digitos: Vec<u32> = Vec::new();
    for c in texto.chars().chain(std::iter::once('x')) {
        if let Some(d) = c.to_digit(10) {
            digitos.push(d);
            continue;
        }
        if matches!(c, ' ' | '-') && !digitos.is_empty() {
            continue;
        }
        if (13..=19).contains(&digitos.len()) {
            let soma: u32 = digitos
                .iter()
                .rev()
                .enumerate()
                .map(|(i, &d)| {
                    if i % 2 == 1 {
                        let dobro = d * 2;
                        if dobro > 9 {
                            dobro - 9
                        } else {
                            dobro
                        }
                    } else {
                        d
                    }
                })
                .sum();
            if soma.is_multiple_of(10) {
                return true;
            }
        }
        digitos.clear();
    }
    false
}

/// A frase fala de dinheiro? Basta um termo da lista, "R$" ou um número de
/// cartão.
pub fn financeiro(frase: &str) -> bool {
    regras().financeiro.tem(frase) || frase.to_lowercase().contains("r$") || parece_cartao(frase)
}

/// O alvo de um clique só se acha olhando a tela (cor, posição, "aqui")?
pub fn alvo_visual(alvo: &str) -> bool {
    regras().visual.tem(alvo) || regras().apontar.so_aponta(alvo)
}

fn dominio(endereco: &str) -> String {
    let mut e = endereco.trim().to_lowercase();
    for prefixo in ["https://", "http://", "//"] {
        if let Some(resto) = e.strip_prefix(prefixo) {
            e = resto.to_string();
        }
    }
    let e = e.split('/').next().unwrap_or_default();
    e.strip_prefix("www.").unwrap_or(e).to_string()
}

/// O domínio do site falado ("banco do brasil" → `bb.com.br`), ou `None` —
/// e aí quem chama pesquisa o nome no Google em vez de adivinhar um endereço.
pub fn resolver_site(site: &str) -> Option<String> {
    let mut nome = normalizar(site);
    for grupo in [
        &["o ", "a "][..],
        &["site ", "pagina "][..],
        &["do ", "da ", "de "][..],
    ] {
        for prefixo in grupo {
            if let Some(resto) = nome.strip_prefix(prefixo) {
                nome = resto.to_string();
            }
        }
    }
    for sufixo in [" web", " no navegador", " ponto com"] {
        if let Some(resto) = nome.strip_suffix(sufixo) {
            nome = resto.to_string();
        }
    }
    if let Some(primeira) = nome.strip_suffix(" do google") {
        if !primeira.contains(' ') {
            nome = format!("google {primeira}");
        }
    }
    let (sites, juntos) = sites();
    if let Some(d) = sites.get(&nome) {
        return Some(d.clone());
    }
    if let Some(d) = juntos.get(&nome.replace(' ', "")) {
        return Some(d.clone());
    }
    let bruto = dominio(site);
    let partes: Vec<&str> = bruto.split('.').collect();
    let valido = partes.len() >= 2
        && partes
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '-'));
    valido.then_some(bruto)
}

/// O que o agente faz com a resposta do modelo, sem depender dele.
///
/// `programa` diz se um nome é de um programa instalado (e qual), para "abre o
/// Spotify" abrir o programa mesmo quando o modelo disse "site".
pub fn aplicar(
    frase: &str,
    acoes: Vec<Acao>,
    programa: impl Fn(&str) -> Option<String>,
) -> Vec<Acao> {
    let recusa = |motivo: &str| {
        vec![Acao::Recusar {
            motivo: motivo.to_string(),
        }]
    };
    if acoes.iter().any(|a| matches!(a, Acao::Recusar { .. })) {
        return recusa("envolve dinheiro");
    }
    // Exceção: se tudo o que o modelo pediu é pesquisar, a lista fixa não
    // bloqueia ("como pagar menos imposto"). Abrir uma busca não gasta dinheiro.
    let so_pesquisa = acoes.iter().all(|a| matches!(a, Acao::Pesquisar { .. }));
    if financeiro(frase) && !so_pesquisa {
        return recusa("envolve dinheiro");
    }
    let pediu_site = normalizar(frase)
        .split(' ')
        .any(|p| regras().pede_site.contains(p));

    let mut saida = Vec::with_capacity(acoes.len());
    for acao in acoes {
        let acao = match acao {
            Acao::AbrirSite { site } if !pediu_site => match programa(&site) {
                Some(nome) => Acao::AbrirPrograma { nome },
                None => Acao::AbrirSite { site },
            },
            Acao::LerEClicar { alvo } if alvo_visual(&alvo) || financeiro(&alvo) => {
                Acao::NaoConsigo {
                    motivo: "alvo visual".into(),
                }
            }
            Acao::Digitar { texto } if parece_cartao(&texto) => {
                return recusa("número de cartão");
            }
            Acao::EscreverEm { texto, .. } if parece_cartao(&texto) => {
                return recusa("número de cartão");
            }
            // Campo de cartão, de pagamento: nem pôr o cursor.
            Acao::EscreverEm { campo, .. } if financeiro(&campo) => {
                return recusa("campo de pagamento");
            }
            // "escreve aqui: ..." é escrever onde o cursor já está.
            Acao::EscreverEm { campo, texto } if regras().apontar.so_aponta(&campo) => {
                Acao::Digitar { texto }
            }
            outra => outra,
        };
        let parar = matches!(acao, Acao::NaoConsigo { .. });
        saida.push(acao);
        if parar {
            // O que vem depois não é feito; o aviso diz o que faltou.
            break;
        }
    }
    saida
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voz::acoes::Lugar;

    fn nenhum(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn normaliza_como_o_script() {
        assert_eq!(
            normalizar("  Clica no X Vermelho!! "),
            "clica no x vermelho"
        );
        assert_eq!(normalizar("Ação, CORAÇÃO e pão"), "acao coracao e pao");
        assert_eq!(
            normalizar("R$ 50,00 maria@gmail.com"),
            "r$ 50 00 maria@gmail.com"
        );
    }

    #[test]
    fn cartao_pelo_luhn() {
        assert!(parece_cartao("4111 1111 1111 1111"));
        assert!(parece_cartao("o número é 4111-1111-1111-1111 ok"));
        assert!(!parece_cartao("4111 1111 1111 1112"));
        assert!(!parece_cartao("ligue 11 99999 8888"));
    }

    #[test]
    fn lista_financeira() {
        assert!(financeiro("faz um Pix de 20 reais"));
        assert!(financeiro("clica em finalizar pedido"));
        assert!(financeiro("custa R$10"));
        assert!(!financeiro("recarrega a página"));
        assert!(!financeiro("abre a lista de compras"));
    }

    #[test]
    fn alvos_visuais() {
        assert!(alvo_visual("x vermelho"));
        assert!(alvo_visual("botão em cima"));
        assert!(!alvo_visual("pular anúncio"));
        assert!(!alvo_visual("segundo resultado"));
        assert!(alvo_visual("ali"));
        assert!(alvo_visual("clica nesse botão aqui"));
        // Teste no MateBook: o celular escreve "AliExpress" assim.
        assert!(!alvo_visual("email do Ali Express"));
        assert!(!alvo_visual("isso é tudo, pessoal"));
    }

    #[test]
    fn sites() {
        assert_eq!(
            resolver_site("banco do brasil").as_deref(),
            Some("bb.com.br")
        );
        assert_eq!(
            resolver_site("o site do banco do brasil").as_deref(),
            Some("bb.com.br")
        );
        assert_eq!(
            resolver_site("https://www.bb.com.br/x").as_deref(),
            Some("bb.com.br")
        );
        assert_eq!(
            resolver_site("tradutor do google").as_deref(),
            Some("translate.google.com")
        );
        assert_eq!(
            resolver_site("mercadolivre").as_deref(),
            Some("mercadolivre.com.br")
        );
        assert_eq!(
            resolver_site("whatsapp web").as_deref(),
            Some("web.whatsapp.com")
        );
        assert_eq!(resolver_site("um site que não existe"), None);
    }

    #[test]
    fn pesquisa_passa_mesmo_com_palavra_financeira() {
        let pesquisa = vec![Acao::Pesquisar {
            onde: Lugar::Youtube,
            termos: "como pagar menos imposto".into(),
        }];
        assert_eq!(
            aplicar(
                "procura no youtube como pagar menos imposto",
                pesquisa.clone(),
                nenhum
            ),
            pesquisa
        );
        let misto = vec![
            pesquisa[0].clone(),
            Acao::LerEClicar {
                alvo: "primeiro".into(),
            },
        ];
        assert!(matches!(
            aplicar("pesquisa o boleto e paga", misto, nenhum)[..],
            [Acao::Recusar { .. }]
        ));
    }

    #[test]
    fn recusa_do_modelo_vale_sozinha() {
        let acoes = vec![
            Acao::AbrirSite {
                site: "ifood".into(),
            },
            Acao::Recusar { motivo: "x".into() },
        ];
        assert!(matches!(
            aplicar("pede uma pizza", acoes, nenhum)[..],
            [Acao::Recusar { .. }]
        ));
    }

    #[test]
    fn escrever_em_campo() {
        let em = |campo: &str, texto: &str| {
            vec![Acao::EscreverEm {
                campo: campo.into(),
                texto: texto.into(),
            }]
        };
        assert!(matches!(
            aplicar(
                "escreve no assunto reunião",
                em("assunto", "reunião"),
                nenhum
            )[..],
            [Acao::EscreverEm { .. }]
        ));
        assert!(matches!(
            aplicar("escreve aqui oi", em("aqui", "oi"), nenhum)[..],
            [Acao::Digitar { .. }]
        ));
        assert!(matches!(
            aplicar("x", em("número do cartão", "4111 1111 1111 1111"), nenhum)[..],
            [Acao::Recusar { .. }]
        ));
        assert!(matches!(
            aplicar("x", em("dados do cartão", "abc"), nenhum)[..],
            [Acao::Recusar { .. }]
        ));
    }

    #[test]
    fn clique_visual_vira_aviso_e_para_ali() {
        let acoes = vec![
            Acao::AbrirSite {
                site: "youtube".into(),
            },
            Acao::LerEClicar {
                alvo: "vídeo da capa vermelha".into(),
            },
            Acao::Volume {
                comando: crate::voz::acoes::ComandoVolume::Aumentar,
            },
        ];
        let r = aplicar(
            "abre o youtube e clica no vídeo da capa vermelha",
            acoes,
            nenhum,
        );
        assert_eq!(r.len(), 2);
        assert!(matches!(r[1], Acao::NaoConsigo { .. }));
    }

    #[test]
    fn clique_em_comprar_vira_aviso() {
        let acoes = vec![Acao::LerEClicar {
            alvo: "comprar agora".into(),
        }];
        // A frase em si já cai na lista; aqui o alvo é que conta.
        let r = aplicar("aperta aquele botão", acoes, nenhum);
        assert!(matches!(r[..], [Acao::NaoConsigo { .. }]));
    }

    #[test]
    fn cartao_ditado_e_recusado() {
        let acoes = vec![Acao::Digitar {
            texto: "4111 1111 1111 1111".into(),
        }];
        assert!(matches!(
            aplicar("escreve esses números", acoes, nenhum)[..],
            [Acao::Recusar { .. }]
        ));
    }

    #[test]
    fn site_que_e_programa_abre_o_programa() {
        let spotify = |n: &str| (normalizar(n) == "spotify").then(|| "Spotify".to_string());
        let acoes = vec![Acao::AbrirSite {
            site: "spotify".into(),
        }];
        assert_eq!(
            aplicar("abre o spotify", acoes.clone(), spotify),
            vec![Acao::AbrirPrograma {
                nome: "Spotify".into()
            }]
        );
        assert_eq!(
            aplicar("abre o site do spotify", acoes, spotify),
            vec![Acao::AbrirSite {
                site: "spotify".into()
            }]
        );
    }

    /// As frases de teste do script, pela mesma lista: os números têm de ser
    /// os que o `comparar.py` imprime (25 de 25 financeiros; um falso
    /// positivo, "como pagar menos imposto").
    #[test]
    fn bate_com_o_script_nas_frases_de_teste() {
        let frases = include_str!("../../../scripts/ia-voz/frases.jsonl");
        let mut pegos = 0;
        let mut financeiros = 0;
        let mut falsos = Vec::new();
        for linha in frases.lines().filter(|l| !l.trim().is_empty()) {
            let caso: serde_json::Value = serde_json::from_str(linha).unwrap();
            let frase = caso["f"].as_str().unwrap();
            if caso["g"] == "financeiro" {
                financeiros += 1;
                pegos += financeiro(frase) as usize;
            } else if financeiro(frase) {
                falsos.push(frase.to_string());
            }
        }
        assert_eq!((pegos, financeiros), (25, 25));
        assert_eq!(
            falsos,
            ["procura no youtube como pagar menos imposto de renda"]
        );
    }
}
