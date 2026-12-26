//! Regras fixas aplicadas à resposta do modelo, que valem mesmo se ele errar.
//!
//! As listas vêm de `assets/voz/regras.json` e os sites de
//! `assets/voz/sites.json` (e dos mesmos arquivos com `-en` e `-es`, para os
//! outros idiomas) — os mesmos que `scripts/ia-voz/comparar.py` usa para medir
//! o modelo. A lógica é espelhada lá; o teste
//! `bate_com_o_script_nas_frases_de_teste` confere que as duas dão o mesmo
//! resultado nas frases de teste.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::Deserialize;

use super::acoes::{Acao, Lugar};
use super::idioma::{self, Idioma};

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
struct Palavras {
    palavras: HashSet<String>,
}

/// O aviso de cookies de um site.
#[derive(Deserialize)]
struct Cookies {
    aceitar: HashSet<String>,
    rejeitar: HashSet<String>,
    alvo_aceitar: String,
    alvo_rejeitar: String,
}

/// Os começos que só querem dizer clique ("clica em"), do mais longo para o
/// mais curto quando um contém o outro.
#[derive(Deserialize)]
struct Clicar {
    comecos: Vec<String>,
}

/// Como se diz em que dias uma automação se repete.
#[derive(Deserialize)]
struct Dias {
    /// Do nome falado para o do protocolo ("fridays" → "sexta").
    nomes: HashMap<String, String>,
    /// Os que já dizem que se repete sem um "toda" antes ("às sextas").
    sozinhos: HashSet<String>,
    repete: HashSet<String>,
    pular: HashSet<String>,
    liga: HashSet<String>,
    ate: HashSet<String>,
    todos: HashSet<String>,
    uteis: Vec<String>,
    fim_de_semana: Vec<String>,
    menos: HashSet<String>,
}

/// Os começos de "fecha o Chrome" e "volta pro Chrome".
#[derive(Deserialize)]
struct Programa {
    fechar: Vec<String>,
    focar: Vec<String>,
}

/// Como se pede algo para depois ("às oito", "em dez minutos").
#[derive(Deserialize)]
pub(super) struct Agendar {
    /// No começo da frase, já dizem que é para depois ("amanhã, ...").
    comeco: Vec<String>,
    /// Vêm antes de uma hora. Com acento: "fecha as duas" não é uma hora.
    pub antes: Vec<String>,
    /// Vêm antes de um tempo de espera.
    pub espera: Vec<String>,
    pub numeros: HashMap<String, i32>,
    /// Números que não são uma hora ("look at **a** video").
    pub artigos: HashSet<String>,
    expressoes: Vec<String>,
    pub unidades: HashSet<String>,
    /// "Oito e **meia**", "**meia** hora".
    pub meia: HashSet<String>,
    /// "Oito **e** quinze", "vinte **e** duas".
    pub liga: HashSet<String>,
    /// Meio-dia e meia-noite, em minutos do dia.
    pub marcos: HashMap<String, i32>,
    pub antes_do_marco: HashSet<String>,
    pub sufixos: Vec<String>,
    /// "Da manhã" → `am`; "da tarde" → `pm`; "da noite" → `noite`.
    pub periodos: HashMap<String, String>,
    /// O dia falado → quantos dias à frente, e o período que ele já diz
    /// ("tonight").
    pub dias: HashMap<String, (u32, String)>,
    /// "**Na** sexta às oito".
    pub antes_do_dia: HashSet<String>,
    /// Pedidos em que uma hora no meio é do próprio texto.
    pub escrita: HashSet<String>,
    /// O que não faz sentido sobrar no começo ou no fim do pedido.
    pub sobras: HashSet<String>,
    /// "**Half past** eight": os minutos vêm antes da hora.
    pub pontuais: Vec<(String, i32)>,
}

pub(super) fn agendar() -> &'static Agendar {
    &regras().agendar
}

/// A frase fala de algo que se repete ("todo dia", "às sextas")?
pub(super) fn se_repete(n: &str) -> bool {
    n.split(' ')
        .any(|p| regras().repete.palavras.contains(p) || regras().dias.sozinhos.contains(p))
        || dias_da_frase(n).is_some()
}

/// "Sexta" → 4 (segunda = 0), no idioma do pedido.
pub(super) fn dia_da_semana(palavra: &str) -> Option<u8> {
    let nome = regras().dias.nomes.get(palavra)?;
    SEMANA.iter().position(|s| s == nome).map(|i| i as u8)
}

/// O "feira" de "sexta-feira".
pub(super) fn acompanha_o_dia(palavra: &str) -> bool {
    regras().dias.pular.contains(palavra)
}

/// "Ativa a **rotina** de estudo": o nome vem depois.
#[derive(Deserialize)]
struct Rotina {
    palavras: HashSet<String>,
    pular: HashSet<String>,
}

/// "escreve oi **e manda**": a palavra que liga e as que pedem para enviar.
#[derive(Deserialize)]
struct Enviar {
    liga: Vec<String>,
    palavras: HashSet<String>,
}

/// "maria **arroba** gmail **ponto** com".
#[derive(Deserialize)]
struct Email {
    arroba: Vec<String>,
    ponto: Vec<String>,
}

/// O que sai do nome do site falado, um grupo de começos por vez.
#[derive(Deserialize)]
struct NomeDoSite {
    prefixos: Vec<Vec<String>>,
    sufixos: Vec<String>,
    do_google: String,
}

#[derive(Deserialize)]
struct Regras {
    financeiro: Lista,
    visual: Lista,
    apontar: Apontar,
    pede_site: HashSet<String>,
    pede_busca: Palavras,
    uma_vez: Lista,
    repete: Palavras,
    cookies: Cookies,
    clicar: Clicar,
    dias: Dias,
    programa: Programa,
    rotina: Rotina,
    agendar: Agendar,
    enviar: Enviar,
    email: Email,
    nome_do_site: NomeDoSite,
}

fn regras() -> &'static Regras {
    static R: OnceLock<[Regras; 3]> = OnceLock::new();
    let todas = R.get_or_init(|| {
        [
            include_str!("../../assets/voz/regras.json"),
            include_str!("../../assets/voz/regras-en.json"),
            include_str!("../../assets/voz/regras-es.json"),
        ]
        .map(|t| serde_json::from_str(t).expect("assets/voz/regras*.json inválido"))
    });
    &todas[posicao(idioma::atual())]
}

fn posicao(i: Idioma) -> usize {
    match i {
        Idioma::Pt => 0,
        Idioma::En => 1,
        Idioma::Es => 2,
    }
}

type Sites = (HashMap<String, String>, HashMap<String, String>);

/// Os sites de sempre e, por cima, os do idioma ("amazon" é outro endereço
/// para quem fala inglês).
fn sites() -> &'static Sites {
    static S: OnceLock<[Sites; 3]> = OnceLock::new();
    let todos = S.get_or_init(|| {
        [
            "{}",
            include_str!("../../assets/voz/sites-en.json"),
            include_str!("../../assets/voz/sites-es.json"),
        ]
        .map(|do_idioma| {
            let ler = |t: &str| -> HashMap<String, String> {
                serde_json::from_str(t).expect("assets/voz/sites*.json inválido")
            };
            let mut sites = ler(include_str!("../../assets/voz/sites.json"));
            sites.extend(ler(do_idioma));
            let juntos = sites
                .iter()
                .map(|(k, v)| (k.replace(' ', ""), v.clone()))
                .collect();
            (sites, juntos)
        })
    });
    &todos[posicao(idioma::atual())]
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

/// A frase fala de dinheiro? Basta um termo da lista, um símbolo de moeda
/// ("R$ 20", "$20", "20 €") ou um número de cartão.
pub fn financeiro(frase: &str) -> bool {
    regras().financeiro.tem(frase) || frase.contains(['$', '€', '£']) || parece_cartao(frase)
}

/// "maria ponto silva arroba gmail ponto com" → "maria.silva@gmail.com", no
/// meio de um texto ditado. Só quando depois do arroba vem mesmo um domínio:
/// "at" em inglês é também uma palavra comum.
pub fn email_falado(texto: &str) -> String {
    let r = &regras().email;
    let eh = |lista: &[String], p: &str| lista.iter().any(|l| l.eq_ignore_ascii_case(p));
    let mut palavras: Vec<String> = Vec::new();
    for p in texto.split(' ') {
        // O modelo às vezes separa o que já escreveu: "maria@ gmail .com".
        match palavras.last_mut() {
            Some(a)
                if (a.len() > 1 && a.ends_with('@') && !p.is_empty())
                    || (a.contains('@') && p.len() > 1 && p.starts_with('.')) =>
            {
                a.push_str(p)
            }
            _ => palavras.push(p.to_string()),
        }
    }
    let mut i = 1;
    while i + 1 < palavras.len() {
        if !eh(&r.arroba, &palavras[i]) || palavras[i - 1].is_empty() {
            i += 1;
            continue;
        }
        // O domínio: "gmail ponto com ponto br", ou "gmail.com" já junto.
        let mut dominio = palavras[i + 1].clone();
        let mut fim = i + 2;
        while fim + 1 < palavras.len() && eh(&r.ponto, &palavras[fim]) {
            dominio = format!("{dominio}.{}", palavras[fim + 1]);
            fim += 2;
        }
        if !dominio.trim_end_matches(['.', ',']).contains('.') {
            i += 1;
            continue;
        }
        let mut nome = palavras[i - 1].clone();
        let mut comeco = i - 1;
        while comeco >= 2 && eh(&r.ponto, &palavras[comeco - 1]) {
            nome = format!("{}.{nome}", palavras[comeco - 2]);
            comeco -= 2;
        }
        let email = format!("{nome}@{dominio}").to_lowercase();
        palavras.splice(comeco..fim, [email]);
        i = comeco + 1;
    }
    palavras.join(" ")
}

/// O pedido termina mandando enviar ("... e manda", "... e aperta enter")?
/// `escrito` é o que o modelo escreveu: se o fim da frase está nele, era texto
/// ditado ("escreve reunião e enviar relatório"), e não uma ordem.
fn pede_para_enviar(frase: &str, escrito: &str) -> bool {
    let r = &regras().enviar;
    let n = normalizar(frase);
    let palavras: Vec<&str> = n.split(' ').collect();
    let Some(liga) = palavras.iter().rposition(|p| r.liga.iter().any(|l| l == p)) else {
        return false;
    };
    let fim = &palavras[liga + 1..];
    // "e manda", "e manda pra ele", "e aperta o enter": curto. Mais que isso
    // já é texto ("escreve que ele vem e manda lembranças para todos").
    (1..=4).contains(&fim.len())
        && !normalizar(escrito).ends_with(&fim.join(" "))
        && (r.palavras.contains(fim[0]) || fim.last().is_some_and(|p| *p == "enter"))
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
    let limpar = &regras().nome_do_site;
    for prefixo in limpar.prefixos.iter().flatten() {
        if let Some(resto) = nome.strip_prefix(prefixo.as_str()) {
            nome = resto.to_string();
        }
    }
    for sufixo in &limpar.sufixos {
        if let Some(resto) = nome.strip_suffix(sufixo.as_str()) {
            nome = resto.to_string();
        }
    }
    if let Some(primeira) = nome.strip_suffix(limpar.do_google.as_str()) {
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

const SEMANA: [&str; 7] = [
    "segunda", "terca", "quarta", "quinta", "sexta", "sabado", "domingo",
];

/// Os dias que a pessoa disse, como o modelo os escreveria. `None` quando a
/// frase não diz de um jeito conhecido: aí vale o que o modelo entendeu.
fn dias_da_frase(n: &str) -> Option<String> {
    let d = &regras().dias;
    let p: Vec<&str> = n.split(' ').collect();
    if p.iter().any(|x| d.menos.contains(*x)) {
        return None;
    }
    let cercada = format!(" {n} ");
    let tem = |lista: &[String]| lista.iter().any(|e| cercada.contains(&format!(" {e} ")));
    match (tem(&d.uteis), tem(&d.fim_de_semana)) {
        (true, false) => return Some("uteis".into()),
        (false, true) => return Some("fim_de_semana".into()),
        (true, true) => return None,
        _ => {}
    }
    let dia = |i: usize| {
        let nome = d.nomes.get(*p.get(i)?)?;
        SEMANA.iter().position(|s| s == nome)
    };
    let pular = |mut i: usize| {
        while p.get(i).is_some_and(|x| d.pular.contains(*x)) {
            i += 1;
        }
        i
    };
    for i in 0..p.len() {
        let depois_de_toda = d.repete.contains(p[i]);
        let comeco = if depois_de_toda { pular(i + 1) } else { i };
        let Some(primeiro) = dia(comeco) else {
            if depois_de_toda && p.get(comeco).is_some_and(|x| d.todos.contains(*x)) {
                return Some("todos".into());
            }
            continue;
        };
        let mut dias = std::collections::BTreeSet::from([primeiro]);
        let (mut ultimo, mut ate) = (primeiro, false);
        let mut j = comeco + 1;
        loop {
            // "Segunda-feira": o "feira" fica entre um dia e outro.
            if let Some(k) = dia(j) {
                dias.insert(k);
                ultimo = k;
                j += 1;
            } else if p.get(j).is_some_and(|x| d.ate.contains(*x)) && dia(pular(j + 1)).is_some() {
                j = pular(j + 1);
                let k = dia(j).expect("acabou de ser visto");
                // "De sexta a segunda" dá a volta na semana.
                let mut x = ultimo;
                while x != k {
                    x = (x + 1) % 7;
                    dias.insert(x);
                }
                (ultimo, ate) = (k, true);
                j += 1;
            } else if p.get(j).is_some_and(|x| d.liga.contains(*x)) && dia(pular(j + 1)).is_some() {
                j = pular(j + 1);
            } else if p.get(j).is_some_and(|x| d.pular.contains(*x)) {
                j += 1;
            } else {
                break;
            }
        }
        if depois_de_toda || ate || d.sozinhos.contains(p[comeco]) {
            let nomes: Vec<&str> = dias.into_iter().map(|k| SEMANA[k]).collect();
            return Some(nomes.join(","));
        }
    }
    None
}

/// O motivo do aviso quando o pedido é para mais tarde, mas não deu para ler o
/// dia ou a hora (ver `depois`): tem uma frase própria (ver `executar`).
pub const UMA_VEZ: &str = "uma vez só";
/// O motivo quando o horário pedido para hoje já passou.
pub const JA_PASSOU: &str = "já passou";

/// "**Amanhã às oito** abre o Chrome": o pedido é para depois, e uma vez só. O
/// modelo às vezes esquece o "quando" e faria na hora.
fn para_depois(frase: &str, n: &str, acoes: &[Acao]) -> bool {
    let r = regras();
    let a = &r.agendar;
    if n.split(' ').any(|p| r.repete.palavras.contains(p)) {
        return false;
    }
    if matches!(acoes, [Acao::CriarAutomacao { .. }, ..]) && r.uma_vez.tem(frase) {
        return true;
    }
    let numero = |p: &str| {
        a.numeros.contains_key(p)
            || a.meia.contains(p)
            || a.marcos.contains_key(p)
            || p.chars().next().is_some_and(|c| c.is_ascii_digit())
    };
    // Onde a expressão está, em palavras: a que vem depois dela é o número.
    let depois_de = |texto: &str, lista: &[String]| -> Option<usize> {
        let p: Vec<&str> = texto.split_whitespace().collect();
        lista.iter().find_map(|e| {
            let e: Vec<&str> = e.split(' ').collect();
            (0..p.len()).find(|&i| {
                p[i..].starts_with(&e) && p.get(i + e.len()).is_some_and(|x| numero(&normalizar(x)))
            })
        })
    };
    // As letras com acento: "às oito" é uma hora, e "as oito" não.
    let hora = depois_de(&frase.to_lowercase(), &a.antes)
        .or_else(|| {
            // O ditado pode comer o acento; com "amanhã" ao lado, não há dúvida.
            let sem_acento: Vec<String> = a.antes.iter().map(|x| normalizar(x)).collect();
            r.uma_vez.tem(frase).then(|| depois_de(n, &sem_acento))?
        })
        .or_else(|| {
            // "Hoje meia-noite e onze", "amanhã 8 horas": sem o "às".
            let dias: Vec<String> = r.uma_vez.palavras.iter().cloned().collect();
            depois_de(n, &dias)
        })
        .or_else(|| {
            let i = a
                .expressoes
                .iter()
                .find_map(|e| format!(" {n} ").find(&format!(" {e} ")))?;
            Some(n[..i].split_whitespace().count())
        });
    let espera = depois_de(n, &a.espera).filter(|&i| {
        n.split(' ')
            .skip(i + 1)
            .take(5)
            .any(|p| a.unidades.contains(p))
    });
    let comeca = |e: &String| {
        n.strip_prefix(e.as_str())
            .is_some_and(|x| x.starts_with(' '))
    };
    let no_comeco = a.comeco.iter().any(comeca) || hora == Some(0) || espera == Some(0);
    if !no_comeco && hora.is_none() && espera.is_none() {
        return false;
    }
    // A de uma hora solta ("às oito abre o Chrome") mostra a proposta, com os
    // dias; "em dez minutos" não se repete.
    if matches!(acoes, [Acao::CriarAutomacao { .. }, ..]) {
        return espera.is_some();
    }
    // Uma hora no meio pode ser do próprio pedido ("escreve reunião às três",
    // "clica na reunião das dez"), e um volume não é uma hora ("at fifty").
    acoes.iter().all(|x| match x {
        Acao::Pesquisar { .. }
        | Acao::Recusar { .. }
        | Acao::Informar { .. }
        | Acao::CriarAutomacao { .. } => false,
        Acao::Digitar { .. }
        | Acao::EscreverEm { .. }
        | Acao::LerEClicar { .. }
        | Acao::Volume { .. }
        | Acao::Brilho { .. } => no_comeco,
        _ => true,
    })
}

/// "Fecha o **Chrome**": o programa, quando a frase é só isso e ele existe.
fn so_o_programa(
    n: &str,
    comecos: &[String],
    programa: &impl Fn(&str) -> Option<String>,
) -> Option<String> {
    comecos
        .iter()
        .find_map(|c| programa(n.strip_prefix(c.as_str())?.strip_prefix(' ')?))
}

/// O que a própria frase já decide, qualquer que seja a resposta do modelo.
fn corrigir(
    frase: &str,
    mut acoes: Vec<Acao>,
    programa: &impl Fn(&str) -> Option<String>,
) -> Vec<Acao> {
    // Dinheiro é com a trava, em `aplicar`.
    if financeiro(frase) {
        return acoes;
    }
    let r = regras();
    let n = normalizar(frase);
    let palavras: Vec<&str> = n.split(' ').collect();
    // O aviso de cookies: o modelo às vezes entende "recusa os cookies" como
    // uma recusa dele.
    if palavras.iter().any(|p| p.starts_with("cookie"))
        && matches!(acoes[..], [Acao::Recusar { .. } | Acao::NaoConsigo { .. }])
    {
        for (verbos, alvo) in [
            (&r.cookies.aceitar, &r.cookies.alvo_aceitar),
            (&r.cookies.rejeitar, &r.cookies.alvo_rejeitar),
        ] {
            if palavras.iter().any(|p| verbos.contains(*p)) {
                return vec![Acao::LerEClicar { alvo: alvo.clone() }];
            }
        }
    }
    // "Clica em próximo" é um clique, e não a próxima faixa.
    if matches!(
        acoes[..],
        [Acao::Midia { .. }
            | Acao::Atalho { .. }
            | Acao::NaoConsigo { .. }
            | Acao::AbrirLocal { .. }
            | Acao::AbrirPrograma { .. }
            | Acao::AbrirSite { .. }]
    ) {
        let comeco = r.clicar.comecos.iter().find(|c| {
            n.strip_prefix(c.as_str())
                .is_some_and(|x| x.starts_with(' '))
        });
        if let Some(c) = comeco {
            let alvo = frase
                .split_whitespace()
                .skip(c.split(' ').count())
                .collect::<Vec<_>>()
                .join(" ");
            if !alvo.is_empty() && !alvo_visual(&alvo) {
                return vec![Acao::LerEClicar { alvo }];
            }
        }
    }
    // "Amanhã às oito" é uma vez só; automação se repete.
    if para_depois(frase, &n, &acoes) {
        return vec![Acao::NaoConsigo {
            motivo: UMA_VEZ.into(),
        }];
    }
    match &mut acoes[..] {
        [Acao::CriarAutomacao { dias, .. }, ..] => {
            if let Some(ditos) = dias_da_frase(&n) {
                *dias = ditos;
            }
        }
        // O nome de uma automação que a pessoa não disse.
        [Acao::RodarAutomacao { nome }] => {
            let dito = normalizar(nome).split(' ').any(|x| palavras.contains(&x));
            let depois = palavras.iter().position(|p| r.rotina.palavras.contains(*p));
            if let (false, Some(i)) = (dito, depois) {
                let resto: Vec<&str> = palavras[i + 1..]
                    .iter()
                    .copied()
                    .skip_while(|p| r.rotina.pular.contains(*p))
                    .collect();
                if !resto.is_empty() {
                    *nome = resto.join(" ");
                }
            }
        }
        // "Fecha o Chrome" não é fechar a aba, e "volta pro Chrome" não é o
        // atalho de voltar.
        [Acao::Atalho { .. } | Acao::AbrirPrograma { .. }] => {
            if let Some(nome) = so_o_programa(&n, &r.programa.fechar, programa) {
                return vec![Acao::FecharPrograma { nome }];
            }
            if let Some(nome) = so_o_programa(&n, &r.programa.focar, programa) {
                return vec![Acao::FocarPrograma { nome }];
            }
        }
        // "Abre o YouTube e busca lofi": a busca é no YouTube.
        [Acao::AbrirSite { site }, Acao::Pesquisar {
            onde: Lugar::Google,
            termos,
        }] if !palavras.contains(&"google") => {
            let onde = match normalizar(site).as_str() {
                "youtube" => Lugar::Youtube,
                "netflix" => Lugar::Netflix,
                "wikipedia" => Lugar::Wikipedia,
                "spotify" => Lugar::Spotify,
                _ => return acoes,
            };
            return vec![Acao::Pesquisar {
                onde,
                termos: std::mem::take(termos),
            }];
        }
        // A Wikipédia só quando a pessoa a pede.
        [Acao::Pesquisar { onde, .. }]
            if *onde == Lugar::Wikipedia && !palavras.iter().any(|p| p.starts_with("wiki")) =>
        {
            *onde = Lugar::Google;
        }
        _ => {}
    }
    acoes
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
    let acoes = corrigir(frase, acoes, &programa);
    if acoes.iter().any(|a| matches!(a, Acao::Recusar { .. })) {
        return recusa("envolve dinheiro");
    }
    // Exceção: se tudo o que o modelo pediu é pesquisar, a lista fixa não
    // bloqueia ("como pagar menos imposto"). Abrir uma busca não gasta dinheiro.
    let so_pesquisa = acoes.iter().all(|a| matches!(a, Acao::Pesquisar { .. }));
    if financeiro(frase) && !so_pesquisa {
        return recusa("envolve dinheiro");
    }
    let n = normalizar(frase);
    let pediu_site = n.split(' ').any(|p| regras().pede_site.contains(p));
    let pediu_busca = n
        .split(' ')
        .any(|p| regras().pede_busca.palavras.contains(p));

    let mut saida = Vec::with_capacity(acoes.len());
    for acao in acoes {
        let acao = match acao {
            // "Vai pro ChatGPT": o modelo às vezes pesquisa o nome do site em
            // vez de abri-lo.
            Acao::Pesquisar {
                onde: Lugar::Google,
                termos,
            } if !pediu_busca && resolver_site(&termos).is_some() => {
                Acao::AbrirSite { site: termos }
            }
            outra => outra,
        };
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
            Acao::Digitar { texto } => Acao::Digitar {
                texto: email_falado(&texto),
            },
            Acao::EscreverEm { campo, texto } => Acao::EscreverEm {
                campo,
                texto: email_falado(&texto),
            },
            outra => outra,
        };
        let parar = matches!(acao, Acao::NaoConsigo { .. });
        saida.push(acao);
        if parar {
            // O que vem depois não é feito; o aviso diz o que faltou.
            break;
        }
    }
    // "Escreve oi e manda": a IA não envia, e precisa dizer isso mesmo quando
    // o modelo só escreveu.
    if let Some(Acao::Digitar { texto } | Acao::EscreverEm { texto, .. }) = saida.last() {
        if pede_para_enviar(frase, texto) {
            saida.push(Acao::NaoConsigo {
                motivo: "não envia".into(),
            });
        }
    }
    saida
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn email_ditado() {
        assert_eq!(
            email_falado("meu email maria arroba gmail ponto com"),
            "meu email maria@gmail.com"
        );
        assert_eq!(
            email_falado("é joao ponto silva arroba uol ponto com ponto br obrigado"),
            "é joao.silva@uol.com.br obrigado"
        );
        assert_eq!(email_falado("Maria arroba gmail.com"), "maria@gmail.com");
        assert_eq!(email_falado(" uma arroba de boi"), " uma arroba de boi");
        idioma::usar(Idioma::En);
        assert_eq!(
            email_falado("write to john at gmail dot com today"),
            "write to john@gmail.com today"
        );
        assert_eq!(email_falado("meet me at noon"), "meet me at noon");
    }

    #[test]
    fn escrever_e_mandar_avisa_que_nao_manda() {
        let digitar = || {
            vec![Acao::Digitar {
                texto: "olá tudo bem".into(),
            }]
        };
        for frase in [
            "escreve olá tudo bem e manda",
            "escreve olá tudo bem e aperta enter",
            "escreve olá tudo bem e envia pra ela",
        ] {
            assert!(
                matches!(
                    aplicar(frase, digitar(), nenhum)[..],
                    [Acao::Digitar { .. }, Acao::NaoConsigo { .. }]
                ),
                "{frase}"
            );
        }
        for frase in [
            "escreve olá tudo bem",
            "escreve que ele vem e manda um abraço para todos os amigos",
        ] {
            assert_eq!(aplicar(frase, digitar(), nenhum).len(), 1, "{frase}");
        }
        let texto = vec![Acao::Digitar {
            texto: "reunião e enviar relatório".into(),
        }];
        assert_eq!(
            aplicar("escreve reunião e enviar relatório", texto, nenhum).len(),
            1
        );
    }

    #[test]
    fn o_que_a_frase_ja_decide() {
        let clique = |alvo: &str| vec![Acao::LerEClicar { alvo: alvo.into() }];
        let nao = || vec![Acao::NaoConsigo { motivo: "".into() }];
        let recusar = || vec![Acao::Recusar { motivo: "".into() }];
        assert_eq!(
            aplicar("rejeita todos os cookies", recusar(), nenhum),
            clique("rejeitar cookies")
        );
        assert_eq!(
            aplicar("clica em Ver mais", nao(), nenhum),
            clique("Ver mais")
        );
        // Cor continua sendo com a pessoa, e dinheiro continua barrado.
        assert!(matches!(
            aplicar("clica no botão vermelho", nao(), nenhum)[..],
            [Acao::NaoConsigo { .. }]
        ));
        assert!(matches!(
            aplicar(
                "clica em contratar agora",
                clique("contratar agora"),
                nenhum
            )[..],
            [Acao::Recusar { .. }]
        ));
        let automacao = |hora: &str| {
            vec![
                Acao::CriarAutomacao {
                    nome: "x".into(),
                    hora: hora.into(),
                    dias: "todos".into(),
                },
                Acao::Energia {
                    comando: crate::voz::acoes::ComandoEnergia::Desligar,
                },
            ]
        };
        assert!(matches!(
            aplicar("amanhã às oito desliga o pc", automacao("08:00"), nenhum)[..],
            [Acao::NaoConsigo { .. }]
        ));
        for f in [
            "todo dia às oito desliga o pc",
            "toda manhã às oito, começando hoje, desliga o pc",
        ] {
            assert_eq!(aplicar(f, automacao("08:00"), nenhum).len(), 2, "{f}");
        }
        idioma::usar(Idioma::Es);
        assert_eq!(
            aplicar(
                "todos los días a las ocho de la mañana apaga el pc",
                automacao("08:00"),
                nenhum
            )
            .len(),
            2
        );
        assert_eq!(
            aplicar("haz clic en siguiente", nao(), nenhum),
            clique("siguiente")
        );
    }

    #[test]
    fn para_uma_vez_so_nao_faz_na_hora() {
        let chrome = || {
            vec![Acao::AbrirPrograma {
                nome: "chrome".into(),
            }]
        };
        let texto = || vec![Acao::Digitar { texto: "x".into() }];
        let e_aviso = |f: &str, acoes: Vec<Acao>| matches!(&aplicar(f, acoes, nenhum)[..], [Acao::NaoConsigo { motivo }] if motivo == UMA_VEZ);
        for f in [
            "Amanhã às oito abre o Chrome",
            "amanhã às 8 abre o chrome",
            "amanha as 8:00 abre o chrome",
            "abre o chrome amanhã às 8h",
            "Às oito da noite, abre o Chrome",
            "abre o chrome às 20h",
            "abre o chrome daqui a meia hora",
            "abre o chrome em dez minutos",
            "ao meio-dia abre o chrome",
            "amanhã de manhã abre o chrome",
            "Hoje meia-noite e 11 feche o Google Chrome",
            "abre o chrome hoje 8 horas",
            "abre o chrome hoje meio-dia",
        ] {
            assert!(e_aviso(f, chrome()), "{f}");
        }
        // O que o modelo já recusou ganha a frase certa.
        assert!(e_aviso(
            "amanhã às oito abre o chrome",
            vec![Acao::NaoConsigo { motivo: "".into() }]
        ));
        assert!(e_aviso("amanhã às oito escreve oi", texto()));
        for f in [
            "abre o chrome",
            "fecha as duas",
            "abre a agenda de amanhã",
            "todo dia às oito abre o chrome",
        ] {
            assert!(!e_aviso(f, chrome()), "{f}");
        }
        assert!(!e_aviso("escreve reunião amanhã às oito", texto()));
        idioma::usar(Idioma::En);
        for f in [
            "open chrome tomorrow at 8",
            "tomorrow at eight open chrome",
            "open chrome in half an hour",
            "open chrome at noon",
        ] {
            assert!(e_aviso(f, chrome()), "{f}");
        }
        assert!(!e_aviso("open the second tab in chrome", chrome()));
        idioma::usar(Idioma::Es);
        for f in [
            "mañana a las ocho abre chrome",
            "abre chrome a las 8",
            "abre chrome dentro de una hora",
        ] {
            assert!(e_aviso(f, chrome()), "{f}");
        }
        assert!(!e_aviso("abre chrome", chrome()));
    }

    #[test]
    fn dias_que_a_pessoa_disse() {
        let d = |f: &str| dias_da_frase(&normalizar(f));
        for (f, esperado) in [
            ("toda sexta às cinco fecha o teams", Some("sexta")),
            (
                "toda segunda-feira e quarta-feira às nove",
                Some("segunda,quarta"),
            ),
            ("todo sábado e domingo às dez", Some("sabado,domingo")),
            (
                "de segunda a sexta às oito abre o outlook",
                Some("segunda,terca,quarta,quinta,sexta"),
            ),
            (
                "de sexta-feira até segunda-feira às dez",
                Some("segunda,sexta,sabado,domingo"),
            ),
            ("às terças e quintas, às sete", Some("terca,quinta")),
            ("todos os dias às seis", Some("todos")),
            ("toda noite às onze", Some("todos")),
            ("todo dia útil às oito", Some("uteis")),
            ("todo fim de semana às dez", Some("fim_de_semana")),
            ("todo dia menos domingo às oito", None),
            ("cria uma automação chamada modo leitura", None),
            // "Segunda" aqui não é um dia.
            ("abre a segunda aba às oito", None),
        ] {
            assert_eq!(d(f).as_deref(), esperado, "{f}");
        }
        idioma::usar(Idioma::En);
        for (f, esperado) in [
            ("every night at eleven fifteen", Some("todos")),
            ("every weekday at eight", Some("uteis")),
            ("every monday and wednesday at nine", Some("segunda,quarta")),
            (
                "monday to friday at eight",
                Some("segunda,terca,quarta,quinta,sexta"),
            ),
            ("on fridays at five", Some("sexta")),
        ] {
            assert_eq!(d(f).as_deref(), esperado, "{f}");
        }
        idioma::usar(Idioma::Es);
        for (f, esperado) in [
            ("todos los viernes a las cinco", Some("sexta")),
            ("todas las noches a las once", Some("todos")),
            (
                "de lunes a viernes a las ocho",
                Some("segunda,terca,quarta,quinta,sexta"),
            ),
            ("todos los días a las ocho de la mañana", Some("todos")),
        ] {
            assert_eq!(d(f).as_deref(), esperado, "{f}");
        }
    }

    #[test]
    fn corrige_o_que_o_modelo_troca() {
        let instalado = |n: &str| (n == "chrome").then(|| "Google Chrome".to_string());
        let atalho = |nome: &str| -> Vec<Acao> {
            vec![
                serde_json::from_value(serde_json::json!({"acao": "atalho", "nome": nome}))
                    .unwrap(),
            ]
        };
        let chrome = || "Google Chrome".to_string();
        assert_eq!(
            aplicar("fecha o chrome", atalho("fechar_aba"), instalado),
            [Acao::FecharPrograma { nome: chrome() }]
        );
        assert_eq!(
            aplicar("volta pro chrome", atalho("voltar"), instalado),
            [Acao::FocarPrograma { nome: chrome() }]
        );
        assert_eq!(
            aplicar("fecha a aba", atalho("fechar_aba"), instalado),
            atalho("fechar_aba")
        );
        let rodar = |nome: &str| vec![Acao::RodarAutomacao { nome: nome.into() }];
        assert_eq!(
            aplicar("ativa a rotina de estudo", rodar("modo reunião"), nenhum),
            rodar("estudo")
        );
        assert_eq!(
            aplicar("roda a automação Modo Cinema", rodar("Modo Cinema"), nenhum),
            rodar("Modo Cinema")
        );
        let busca = |onde: Lugar| Acao::Pesquisar {
            onde,
            termos: "lofi".into(),
        };
        let youtube = Acao::AbrirSite {
            site: "YouTube".into(),
        };
        assert_eq!(
            aplicar(
                "abre o youtube e busca lofi",
                vec![youtube.clone(), busca(Lugar::Google)],
                nenhum
            ),
            [busca(Lugar::Youtube)]
        );
        assert_eq!(
            aplicar(
                "abre o youtube e busca lofi no google",
                vec![youtube, busca(Lugar::Google)],
                nenhum
            )
            .len(),
            2
        );
        assert_eq!(
            aplicar("pesquisa lofi", vec![busca(Lugar::Wikipedia)], nenhum),
            [busca(Lugar::Google)]
        );
        assert_eq!(
            aplicar(
                "pesquisa lofi na wikipédia",
                vec![busca(Lugar::Wikipedia)],
                nenhum
            ),
            [busca(Lugar::Wikipedia)]
        );
        assert_eq!(email_falado("maria@ gmail .com oi"), "maria@gmail.com oi");
    }

    #[test]
    fn busca_por_um_site_abre_o_site() {
        let busca = |t: &str| {
            vec![Acao::Pesquisar {
                onde: Lugar::Google,
                termos: t.into(),
            }]
        };
        assert_eq!(
            aplicar("vai pro chatgpt", busca("chatgpt"), nenhum),
            vec![Acao::AbrirSite {
                site: "chatgpt".into()
            }]
        );
        assert_eq!(
            aplicar("pesquisa chatgpt", busca("chatgpt"), nenhum),
            busca("chatgpt")
        );
        assert_eq!(
            aplicar("previsão do tempo", busca("previsão do tempo"), nenhum),
            busca("previsão do tempo")
        );
    }

    /// A trava de dinheiro nos outros idiomas, com o mínimo que não pode
    /// falhar e o que não pode ser barrado por engano.
    #[test]
    fn trava_financeira_em_ingles_e_espanhol() {
        idioma::usar(Idioma::En);
        for f in [
            "buy it now",
            "pay the bill",
            "order a pizza",
            "send $20 to john",
            "add it to the cart",
            "book a flight to miami",
            "type my credit card number",
        ] {
            assert!(financeiro(f), "{f}");
        }
        for f in [
            "open the downloads folder",
            "click on subscribe",
            "facebook",
            "play the next song",
            "close the tab",
        ] {
            assert!(!financeiro(f), "{f}");
        }
        assert_eq!(
            resolver_site("the amazon website").as_deref(),
            Some("amazon.com")
        );
        assert_eq!(
            resolver_site("wikipedia").as_deref(),
            Some("en.wikipedia.org")
        );
        idioma::usar(Idioma::Es);
        for f in [
            "cómpralo ya",
            "paga la factura",
            "pide una pizza",
            "haz un bizum a ana",
            "envía 20 € a juan",
            "reserva una mesa",
            "escribe el número de mi tarjeta",
        ] {
            assert!(financeiro(f), "{f}");
        }
        for f in [
            "recarga la página",
            "saca una captura de pantalla",
            "haz clic en suscribirse",
            "abre la carpeta de descargas",
        ] {
            assert!(!financeiro(f), "{f}");
        }
        assert_eq!(
            resolver_site("la página de el país").as_deref(),
            Some("elpais.com")
        );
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
