//! A janela da frente pela acessibilidade do Mac (a API `AXUIElement`, do
//! VoiceOver). A mesma permissão que o agente já pede para mexer o mouse e
//! digitar (ver `permissoes_mac.rs`).
//!
//! No Windows uma chamada só traz a janela inteira. Aqui não há isso: a árvore
//! é percorrida item a item, e cada pergunta vai ao programa e volta. O que
//! mantém a leitura rápida é pedir vários atributos por vez e não descer no que
//! está fora da janela — numa página comprida, quase tudo.
//!
//! O Chrome e parentes só montam a árvore da página quando alguém avisa que
//! vai lê-la ([`acordar`]); as primeiras leituras podem vir sem ela, e quem
//! chama lê de novo (ver `executar::ESPERA_DA_LISTA`).

use super::{Janela, MAXIMO_DE_ITENS};
use crate::voz::clicar::{Item, Leitura, Tipo};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize, CFURL,
};
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::time::{Duration, Instant};

/// Um item da tela (`AXUIElementRef`).
pub type Elemento = CFRetained<CFType>;

/// Quantos itens visitar e por quanto tempo, no máximo. Uma página comum fica
/// bem abaixo; o limite é para a leitura nunca passar de poucos segundos.
const MAXIMO_DE_VISITAS: usize = 8_000;
const TEMPO_DE_LEITURA: Duration = Duration::from_secs(4);
/// Quanto esperar por cada resposta de um programa: um travado não pode
/// segurar a leitura inteira.
const ESPERA_POR_RESPOSTA: f32 = 1.0;
/// O tamanho máximo do nome montado com os textos de dentro de um item.
const MAXIMO_DO_NOME: usize = 300;

const SEM_PERMISSAO: &str = "falta a permissão de Acessibilidade no Mac. Ligue o Deskside em \
     Ajustes do Sistema › Privacidade e Segurança › Acessibilidade";

type AXError = i32;
const DEU_CERTO: AXError = 0;
/// Os tipos de `AXValue` que interessam aqui.
const VALOR_PONTO: u32 = 1;
const VALOR_TAMANHO: u32 = 2;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> *mut CFType;
    fn AXUIElementCreateSystemWide() -> *mut CFType;
    fn AXUIElementCopyAttributeValue(
        elemento: &CFType,
        atributo: &CFString,
        valor: *mut *mut CFType,
    ) -> AXError;
    fn AXUIElementCopyMultipleAttributeValues(
        elemento: &CFType,
        atributos: *const c_void,
        opcoes: u32,
        valores: *mut *mut CFArray<CFType>,
    ) -> AXError;
    fn AXUIElementSetAttributeValue(
        elemento: &CFType,
        atributo: &CFString,
        valor: &CFType,
    ) -> AXError;
    fn AXUIElementPerformAction(elemento: &CFType, acao: &CFString) -> AXError;
    fn AXUIElementGetPid(elemento: &CFType, pid: *mut i32) -> AXError;
    fn AXUIElementSetMessagingTimeout(elemento: &CFType, segundos: f32) -> AXError;
    fn AXValueCreate(tipo: u32, valor: *const c_void) -> *mut CFType;
    fn AXValueGetValue(valor: &CFType, tipo: u32, saida: *mut c_void) -> bool;
    fn AXValueGetTypeID() -> usize;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFGetTypeID(valor: &CFType) -> usize;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventCreateMouseEvent(
        fonte: *const c_void,
        tipo: u32,
        onde: CGPoint,
        botao: u32,
    ) -> *mut CFType;
    fn CGEventSetIntegerValueField(evento: &CFType, campo: u32, valor: i64);
    fn CGEventPost(onde: u32, evento: &CFType);
    fn CGGetActiveDisplayList(maximo: u32, telas: *mut u32, quantas: *mut u32) -> i32;
    fn CGDisplayBounds(tela: u32) -> CGRect;
}

/// Toma posse do que uma função `Create`/`Copy` devolveu.
///
/// # Safety
/// O ponteiro tem de ser nulo ou de um objeto que quem chamou deva soltar.
unsafe fn tomar(p: *mut CFType) -> Option<Elemento> {
    NonNull::new(p).map(|p| CFRetained::from_raw(p))
}

/// Sem a permissão, o Mac recusa a leitura e joga fora cliques e teclas.
pub fn exigir_permissao() -> Result<(), String> {
    // SAFETY: só pergunta.
    if unsafe { AXIsProcessTrusted() } {
        Ok(())
    } else {
        Err(SEM_PERMISSAO.into())
    }
}

fn atributo(e: &CFType, nome: &'static str) -> Option<Elemento> {
    let nome = CFString::from_static_str(nome);
    let mut valor = ptr::null_mut();
    // SAFETY: a função preenche `valor` com um objeto nosso para soltar, ou o
    // deixa nulo quando devolve erro.
    unsafe {
        (AXUIElementCopyAttributeValue(e, &nome, &mut valor) == DEU_CERTO)
            .then(|| tomar(valor))
            .flatten()
    }
}

fn como_texto(v: Elemento) -> Option<String> {
    let t = v.downcast::<CFString>().ok()?.to_string();
    let t = t.trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn texto(e: &CFType, nome: &'static str) -> Option<String> {
    atributo(e, nome).and_then(como_texto)
}

fn endereco(e: &CFType) -> Option<String> {
    let v = atributo(e, "AXURL")?;
    match v.downcast::<CFURL>() {
        Ok(url) => Some(url.string().to_string()),
        Err(outro) => como_texto(outro),
    }
}

/// Um ponto ou tamanho guardado num `AXValue`.
fn do_valor<T: Default>(v: &CFType, tipo: u32) -> Option<T> {
    let mut saida = T::default();
    // SAFETY: só lê de um AXValue, e `T` é o tipo que `tipo` diz (conferido
    // pela própria função, que devolve falso se não for).
    unsafe {
        (CFGetTypeID(v) == AXValueGetTypeID() && AXValueGetValue(v, tipo, (&raw mut saida).cast()))
            .then_some(saida)
    }
}

/// Onde o item está, em pontos, com a origem no alto à esquerda da tela
/// principal — a mesma conta do mouse.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Quadro {
    x: f64,
    y: f64,
    largura: f64,
    altura: f64,
}

impl Quadro {
    fn vazio(self) -> bool {
        self.largura <= 0.0 || self.altura <= 0.0
    }
    fn risco(self) -> bool {
        !self.vazio() && (self.largura <= 1.0 || self.altura <= 1.0)
    }
    fn toca(self, outro: Quadro) -> bool {
        self.x < outro.x + outro.largura
            && outro.x < self.x + self.largura
            && self.y < outro.y + outro.altura
            && outro.y < self.y + self.altura
    }
    fn tem(self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.largura && y < self.y + self.altura
    }
}

fn quadro_de(posicao: Option<&CFType>, tamanho: Option<&CFType>) -> Option<Quadro> {
    let p: CGPoint = do_valor(posicao?, VALOR_PONTO)?;
    let t: CGSize = do_valor(tamanho?, VALOR_TAMANHO)?;
    Some(Quadro {
        x: p.x,
        y: p.y,
        largura: t.width,
        altura: t.height,
    })
}

fn quadro(e: &CFType) -> Option<Quadro> {
    quadro_de(
        atributo(e, "AXPosition").as_deref(),
        atributo(e, "AXSize").as_deref(),
    )
}

/// O que se pergunta de cada item, numa ida só. A ordem é a de [`No`].
const PERGUNTAS: [&str; 8] = [
    "AXRole",
    "AXSubrole",
    "AXTitle",
    "AXDescription",
    "AXEnabled",
    "AXPosition",
    "AXSize",
    "AXChildren",
];

struct Perguntas(CFRetained<CFArray<CFString>>);

impl Perguntas {
    fn novas() -> Perguntas {
        let nomes: Vec<_> = PERGUNTAS
            .iter()
            .map(|n| CFString::from_static_str(n))
            .collect();
        Perguntas(CFArray::from_retained_objects(&nomes))
    }

    fn fazer(&self, e: &CFType) -> Option<No> {
        let mut valores = ptr::null_mut();
        // SAFETY: a lista tem só textos, e `valores` recebe uma lista nossa
        // para soltar. Um atributo que o item não tem vem como um AXValue de
        // erro, que nenhuma das conversões abaixo aceita.
        let lista = unsafe {
            let r = AXUIElementCopyMultipleAttributeValues(
                e,
                CFRetained::as_ptr(&self.0).as_ptr().cast(),
                0,
                &mut valores,
            );
            if r != DEU_CERTO {
                return None;
            }
            CFRetained::from_raw(NonNull::new(valores)?)
        };
        let v = |i: usize| lista.get(i);
        let t = |i: usize| v(i).and_then(como_texto);
        Some(No {
            papel: t(0)?,
            subpapel: t(1).unwrap_or_default(),
            titulo: t(2),
            descricao: t(3),
            ligado: v(4)
                .and_then(|b| b.downcast::<CFBoolean>().ok())
                .is_none_or(|b| b.as_bool()),
            quadro: quadro_de(v(5).as_deref(), v(6).as_deref()),
            filhos: v(7).map(lista_de_itens).unwrap_or_default(),
        })
    }
}

fn lista_de_itens(v: Elemento) -> Vec<Elemento> {
    let Ok(lista) = v.downcast::<CFArray>() else {
        return Vec::new();
    };
    // SAFETY: as listas que a acessibilidade devolve só têm objetos do
    // CoreFoundation.
    let lista: CFRetained<CFArray<CFType>> = unsafe { CFRetained::cast_unchecked(lista) };
    lista.to_vec()
}

struct No {
    papel: String,
    subpapel: String,
    titulo: Option<String>,
    descricao: Option<String>,
    ligado: bool,
    quadro: Option<Quadro>,
    filhos: Vec<Elemento>,
}

/// O tipo de um item, pelo papel que a acessibilidade do Mac dá a ele.
fn tipo(papel: &str, subpapel: &str) -> Option<Tipo> {
    Some(match (papel, subpapel) {
        ("AXLink", _) => Tipo::Link,
        ("AXRadioButton", "AXTabButton") | ("AXTab", _) => Tipo::Aba,
        (
            "AXButton"
            | "AXPopUpButton"
            | "AXMenuButton"
            | "AXCheckBox"
            | "AXRadioButton"
            | "AXDisclosureTriangle",
            _,
        ) => Tipo::Botao,
        ("AXRow", _) => Tipo::ItemDeLista,
        ("AXMenuItem", _) => Tipo::ItemDeMenu,
        ("AXTextField" | "AXTextArea" | "AXComboBox", _) => Tipo::Campo,
        _ => return None,
    })
}

/// Parece endereço de site? (a barra do navegador mostra sem `https://`.)
fn parece_endereco(texto: &str) -> bool {
    let t = texto.trim();
    !t.is_empty() && !t.contains(char::is_whitespace) && t.contains('.')
}

/// Os textos de dentro de um item, na ordem: o nome de uma linha de lista (o
/// remetente, o assunto e a hora de um e-mail) ou de um botão sem nome próprio.
fn texto_de_dentro(perguntas: &Perguntas, filhos: &[Elemento], visitas: usize) -> String {
    let mut pilha: Vec<Elemento> = filhos.iter().rev().cloned().collect();
    let mut partes: Vec<String> = Vec::new();
    let mut tamanho = 0;
    for _ in 0..visitas {
        let Some(e) = pilha.pop() else { break };
        let Some(no) = perguntas.fazer(&e) else {
            continue;
        };
        let parte = if no.papel == "AXStaticText" {
            texto(&e, "AXValue").or(no.titulo).or(no.descricao)
        } else {
            no.titulo.or(no.descricao)
        };
        match parte {
            // O nome de quem está em volta já diz o que há dentro.
            Some(p) => {
                tamanho += p.len() + 1;
                if partes.last() != Some(&p) {
                    partes.push(p);
                }
                if tamanho >= MAXIMO_DO_NOME {
                    break;
                }
            }
            None => pilha.extend(no.filhos.into_iter().rev()),
        }
    }
    partes.join(" ")
}

/// O nome que a pessoa vê num campo: o próprio, o do rótulo ao lado ou o texto
/// de exemplo que aparece nele vazio.
fn nome_do_campo(e: &CFType, no: &No) -> Option<String> {
    no.titulo
        .clone()
        .or_else(|| no.descricao.clone())
        .or_else(|| {
            let rotulo = atributo(e, "AXTitleUIElement")?;
            texto(&rotulo, "AXValue").or_else(|| texto(&rotulo, "AXTitle"))
        })
        .or_else(|| texto(e, "AXPlaceholderValue"))
        .or_else(|| texto(e, "AXHelp"))
}

/// O programa da frente, perguntando à própria acessibilidade: o
/// `NSWorkspace` só se atualiza num processo com o laço de eventos rodando, e o
/// `deskside-agent voz` não tem um.
fn programa_da_frente() -> Option<(Elemento, i32)> {
    // SAFETY: cria o objeto que representa o sistema inteiro.
    let sistema = unsafe { tomar(AXUIElementCreateSystemWide()) }?;
    let mut pid = 0;
    let pela_acessibilidade = atributo(&sistema, "AXFocusedApplication")
        // SAFETY: só pergunta de que processo é o item.
        .filter(|a| unsafe { AXUIElementGetPid(a, &mut pid) } == DEU_CERTO && pid > 0);
    let app = match pela_acessibilidade {
        Some(a) => a,
        None => {
            pid = crate::mac::em_primeiro_plano()?.pid;
            // SAFETY: cria o objeto que representa o programa.
            unsafe { tomar(AXUIElementCreateApplication(pid)) }?
        }
    };
    // SAFETY: só muda quanto se espera pelas respostas deste programa.
    unsafe { AXUIElementSetMessagingTimeout(&app, ESPERA_POR_RESPOSTA) };
    Some((app, pid))
}

fn janela_em_foco(app: &CFType) -> Option<Elemento> {
    atributo(app, "AXFocusedWindow").or_else(|| atributo(app, "AXMainWindow"))
}

/// Avisa os navegadores (e os programas feitos com o Electron) que alguém vai
/// ler a página: sem isso eles só mostram a moldura da janela. Quem não
/// conhece o aviso o recusa, sem efeito.
///
/// Uma vez só por programa aberto: o Chrome começa a montar a página 2 s
/// **depois** do último aviso, e repeti-lo a cada leitura adiaria isso para
/// sempre.
fn acordar(app: &CFType, pid: i32) {
    static ACORDADOS: std::sync::Mutex<Vec<i32>> = std::sync::Mutex::new(Vec::new());
    {
        let mut lista = ACORDADOS.lock().unwrap_or_else(|e| e.into_inner());
        if lista.contains(&pid) {
            return;
        }
        if lista.len() >= 100 {
            lista.clear();
        }
        lista.push(pid);
    }
    let sim = CFBoolean::new(true);
    for nome in ["AXManualAccessibility", "AXEnhancedUserInterface"] {
        let nome = CFString::from_static_str(nome);
        // SAFETY: muda um atributo do programa; os dois são booleanos.
        unsafe { AXUIElementSetAttributeValue(app, &nome, sim) };
    }
}

/// Acorda o programa da frente antes de alguém pedir: quando o celular abre o
/// controle, o Chrome já começa a montar a página.
pub fn acordar_a_frente() {
    if exigir_permissao().is_ok() {
        if let Some((app, pid)) = programa_da_frente() {
            acordar(&app, pid);
        }
    }
}

pub fn ler() -> Result<Janela, String> {
    exigir_permissao()?;
    let (app, pid) = programa_da_frente().ok_or("nenhum programa em primeiro plano")?;
    acordar(&app, pid);
    let raiz = janela_em_foco(&app).ok_or("o programa da frente não tem janela aberta")?;
    let moldura = quadro(&raiz).filter(|q| !q.vazio());
    let mut leitura = Leitura {
        titulo: texto(&raiz, "AXTitle").unwrap_or_default(),
        endereco: None,
        itens: Vec::new(),
    };
    let mut elementos = Vec::new();
    let mut endereco_da_barra = None;
    let perguntas = Perguntas::novas();
    let inicio = Instant::now();
    // O item e se ele está dentro de uma página da web.
    let mut pilha: Vec<(Elemento, bool)> = vec![(raiz, false)];
    for _ in 0..MAXIMO_DE_VISITAS {
        if elementos.len() >= MAXIMO_DE_ITENS as usize || inicio.elapsed() > TEMPO_DE_LEITURA {
            break;
        }
        let Some((e, mut na_pagina)) = pilha.pop() else {
            break;
        };
        let Some(mut no) = perguntas.fazer(&e) else {
            continue;
        };
        // Fora da janela a pessoa também não vê. Um item sem tamanho pode ser
        // só um agrupamento, com filhos visíveis.
        if let (Some(q), Some(m)) = (no.quadro, moldura) {
            if !q.vazio() && !q.toca(m) {
                continue;
            }
            // O Chrome encolhe para um risco de 1 ponto, na borda da página,
            // o que ficou fora dela. Textos só para leitores de tela têm o
            // mesmo tamanho, e a pessoa também não os vê.
            if na_pagina && q.risco() {
                continue;
            }
        }
        if no.papel == "AXWebArea" {
            na_pagina = true;
            // O endereço inteiro da página, para a trava de pagamento: a barra
            // do Safari só mostra o domínio.
            if leitura.endereco.is_none() {
                leitura.endereco = endereco(&e);
            }
        }
        // Uma tabela diz quais linhas estão à vista; as outras podem ser
        // milhares.
        if matches!(no.papel.as_str(), "AXTable" | "AXOutline") {
            let visiveis = atributo(&e, "AXVisibleRows").map(lista_de_itens);
            if let Some(v) = visiveis.filter(|v| !v.is_empty()) {
                no.filhos = v;
            }
        }
        let filhos = std::mem::take(&mut no.filhos);
        if let Some(tipo) = tipo(&no.papel, &no.subpapel).filter(|_| no.ligado) {
            // A barra de endereço do navegador não é um campo onde a voz
            // escreva.
            let barra = (tipo == Tipo::Campo && !na_pagina && endereco_da_barra.is_none())
                .then(|| texto(&e, "AXValue"))
                .flatten()
                .filter(|v| no.papel != "AXTextArea" && parece_endereco(v));
            if barra.is_some() {
                endereco_da_barra = barra;
                continue;
            }
            let endereco = (tipo == Tipo::Link).then(|| endereco(&e)).flatten();
            let nome = match tipo {
                Tipo::Campo => nome_do_campo(&e, &no),
                _ => no.titulo.clone().or_else(|| no.descricao.clone()),
            };
            let nome = nome.unwrap_or_else(|| match tipo {
                Tipo::Campo => String::new(),
                Tipo::ItemDeLista => texto_de_dentro(&perguntas, &filhos, 60),
                _ => texto_de_dentro(&perguntas, &filhos, 12),
            });
            let visivel = no.quadro.is_some_and(|q| !q.vazio());
            #[cfg(test)]
            if nome.contains("lá embaixo") {
                println!("  fora da tela: {:?}, janela {moldura:?}", no.quadro);
            }
            if visivel && (!nome.is_empty() || endereco.is_some()) {
                leitura.itens.push(Item {
                    nome,
                    tipo,
                    endereco,
                });
                elementos.push(e);
            }
            // Dentro de uma linha pode haver links e botões; dentro de um
            // campo, só o que a pessoa escreveu.
            if tipo == Tipo::Campo {
                continue;
            }
        }
        pilha.extend(filhos.into_iter().rev().map(|f| (f, na_pagina)));
    }
    if leitura.endereco.is_none() {
        leitura.endereco = endereco_da_barra;
    }
    Ok(Janela { leitura, elementos })
}

/// Clica com o mouse no meio do item.
fn clicar(e: &CFType) -> Result<(), String> {
    let q = quadro(e)
        .filter(|q| !q.vazio())
        .ok_or("o item não está visível")?;
    let onde = CGPoint {
        x: q.x + q.largura / 2.0,
        y: q.y + q.altura / 2.0,
    };
    // Só a posição no diário, nunca o nome do item.
    crate::diario(&format!(
        "IA por voz: clique do mouse em ({:.0}, {:.0}), item de {:.0}x{:.0}",
        onde.x, onde.y, q.largura, q.altura
    ));
    const MOVER: u32 = 5;
    const APERTAR: u32 = 1;
    const SOLTAR: u32 = 2;
    /// `kCGMouseEventClickState`: quantos cliques seguidos este é.
    const CLIQUES: u32 = 1;
    for passo in [MOVER, APERTAR, SOLTAR] {
        // SAFETY: cria o evento (botão esquerdo) e o entrega ao sistema.
        unsafe {
            let evento = tomar(CGEventCreateMouseEvent(ptr::null(), passo, onde, 0))
                .ok_or("o clique não foi aceito")?;
            if passo != MOVER {
                CGEventSetIntegerValueField(&evento, CLIQUES, 1);
            }
            CGEventPost(0, &evento);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn apertar(e: &CFType) -> bool {
    let acao = CFString::from_static_str("AXPress");
    // SAFETY: pede a ação ao item; se ele sumiu, devolve erro.
    unsafe { AXUIElementPerformAction(e, &acao) == DEU_CERTO }
}

pub fn acionar(janela: &Janela, i: usize) -> Result<(), String> {
    let e = janela
        .elementos
        .get(i)
        .ok_or_else(|| "o item sumiu da janela".to_string())?;
    match janela.leitura.itens.get(i).map(|it| it.tipo) {
        Some(Tipo::Campo) => focar(janela, i),
        // Uma linha de lista abre pelo clique, como no Windows.
        Some(Tipo::ItemDeLista) => clicar(e),
        // O jeito de um leitor de tela: aciona sem mexer no mouse.
        _ if apertar(e) => Ok(()),
        _ => clicar(e),
    }
}

pub fn focar(janela: &Janela, i: usize) -> Result<(), String> {
    let e = janela
        .elementos
        .get(i)
        .ok_or_else(|| "o campo sumiu da janela".to_string())?;
    let nome = CFString::from_static_str("AXFocused");
    // SAFETY: pede o foco para um item lido agora há pouco.
    let r = unsafe { AXUIElementSetAttributeValue(e, &nome, CFBoolean::new(true)) };
    if r != DEU_CERTO {
        clicar(e).map_err(|m| format!("não pus o cursor no campo: {m}"))?;
    }
    // O navegador move o cursor de forma assíncrona.
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

/// O programa da frente e o título da janela dele. O nome do programa vai
/// junto (o do Dock e o do arquivo): no Mac o título costuma ser só o do
/// documento, e quem espera o programa abrir procura o nome.
pub fn janela_da_frente() -> Option<(isize, String)> {
    let (app, pid) = programa_da_frente()?;
    let mut partes: Vec<String> = texto(&app, "AXTitle").into_iter().collect();
    if let Some(caminho) = crate::mac::pelo_pid(pid).and_then(|a| a.bundleURL()) {
        partes.extend(
            caminho
                .lastPathComponent()
                .map(|n| n.to_string().trim_end_matches(".app").to_string()),
        );
    }
    partes.extend(janela_em_foco(&app).and_then(|j| texto(&j, "AXTitle")));
    Some((pid as isize, partes.join(" ")))
}

pub fn campo_de_senha() -> bool {
    let Some((app, _)) = programa_da_frente() else {
        return false;
    };
    atributo(&app, "AXFocusedUIElement")
        .and_then(|e| texto(&e, "AXSubrole"))
        .is_some_and(|s| s == "AXSecureTextField")
}

/// O que está escrito no campo com o cursor, para os testes conferirem.
#[cfg(test)]
pub fn texto_em_foco() -> Option<String> {
    let (app, _) = programa_da_frente()?;
    texto(&*atributo(&app, "AXFocusedUIElement")?, "AXValue")
}

/// O que se faz com a janela da frente sem tecla que sirva.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NaJanela {
    Fechar,
    Minimizar,
    Maximizar,
}

pub fn janela_do_mac(o_que: NaJanela) -> Result<(), String> {
    exigir_permissao()?;
    let janela = programa_da_frente()
        .and_then(|(app, _)| janela_em_foco(&app))
        .ok_or("não achei a janela da frente")?;
    let botao = match o_que {
        NaJanela::Fechar => "AXCloseButton",
        NaJanela::Minimizar => "AXMinimizeButton",
        NaJanela::Maximizar => return encher_a_tela(&janela),
    };
    let feito = atributo(&janela, botao).is_some_and(|b| apertar(&b));
    feito
        .then_some(())
        .ok_or_else(|| "a janela não deu o botão".into())
}

/// A janela do tamanho da tela em que está, sem a tela cheia (que no Mac é
/// outra mesa). O sistema desconta a barra de menus.
fn encher_a_tela(janela: &CFType) -> Result<(), String> {
    let q = quadro(janela).ok_or("a janela não disse onde está")?;
    let (x, y) = (q.x + q.largura / 2.0, q.y + q.altura / 2.0);
    let mut telas = [0u32; 16];
    let mut quantas = 0;
    // SAFETY: preenche no máximo as 16 posições de `telas`.
    unsafe { CGGetActiveDisplayList(16, telas.as_mut_ptr(), &mut quantas) };
    let tela = telas[..(quantas as usize).min(16)]
        .iter()
        // SAFETY: só pergunta onde fica a tela.
        .map(|t| unsafe { CGDisplayBounds(*t) })
        .find(|r| {
            Quadro {
                x: r.origin.x,
                y: r.origin.y,
                largura: r.size.width,
                altura: r.size.height,
            }
            .tem(x, y)
        })
        .ok_or("a janela não está em nenhuma tela")?;
    // Primeiro para o canto, depois o tamanho: ao contrário, o sistema corta o
    // que passaria da borda.
    let mudou = |nome: &'static str, tipo: u32, valor: *const c_void| {
        let nome = CFString::from_static_str(nome);
        // SAFETY: `valor` aponta para o ponto ou tamanho que `tipo` diz.
        unsafe {
            tomar(AXValueCreate(tipo, valor))
                .is_some_and(|v| AXUIElementSetAttributeValue(janela, &nome, &v) == DEU_CERTO)
        }
    };
    let foi = mudou("AXPosition", VALOR_PONTO, (&raw const tela.origin).cast());
    let cresceu = mudou("AXSize", VALOR_TAMANHO, (&raw const tela.size).cast());
    (foi && cresceu)
        .then_some(())
        .ok_or_else(|| "a janela não deixou mudar o tamanho".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn papeis_do_mac() {
        assert_eq!(tipo("AXRadioButton", "AXTabButton"), Some(Tipo::Aba));
        assert_eq!(tipo("AXRadioButton", ""), Some(Tipo::Botao));
        assert_eq!(tipo("AXTextField", "AXSearchField"), Some(Tipo::Campo));
        assert_eq!(tipo("AXRow", "AXTableRow"), Some(Tipo::ItemDeLista));
        assert_eq!(tipo("AXGroup", ""), None);
        assert_eq!(tipo("AXStaticText", ""), None);
    }

    #[test]
    fn so_conta_o_que_toca_a_janela() {
        let q = |x, y, largura, altura| Quadro {
            x,
            y,
            largura,
            altura,
        };
        let janela = q(100.0, 100.0, 800.0, 600.0);
        assert!(q(850.0, 650.0, 200.0, 200.0).toca(janela));
        assert!(
            !q(100.0, 700.0, 800.0, 50.0).toca(janela),
            "abaixo da dobra"
        );
        assert!(!q(0.0, 100.0, 100.0, 50.0).toca(janela));
        assert!(q(0.0, 0.0, 0.0, 10.0).vazio());
        assert!(q(100.0, 699.0, 90.0, 1.0).risco());
        assert!(!q(100.0, 699.0, 90.0, 0.0).risco());
    }
}
