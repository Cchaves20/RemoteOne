//! O que o clique e a escrita por voz leem no Linux: o AT-SPI, a mesma via do
//! leitor de tela (Orca), por D-Bus. Funciona igual no Wayland e no X11.
//!
//! Cada programa publica a própria árvore de itens num barramento só da
//! acessibilidade, e cada pergunta é uma mensagem. Por isso a leitura não desce
//! no que está fora da tela, e tem um prazo: um programa travado não pode
//! travar o agente junto.
//!
//! O Chrome e os parecidos (Edge, Brave) só publicam a página quando abertos
//! com `--force-renderer-accessibility`: é assim que a IA os abre (ver
//! `apps_linux::abrir_url`). Um que já estava aberto precisa ser reaberto, e
//! [`ler`] diz isso. O Firefox e os programas do GNOME e do KDE respondem à
//! acessibilidade do sistema, que o agente liga ao preparar a IA ([`ligar`]).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use zbus::blocking::{connection::Builder, Connection};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Type};

use super::{Janela, MAXIMO_DE_ITENS};
use crate::voz::clicar::{Item, Leitura, Tipo};
use crate::voz::idioma::t;

/// Quanto esperar cada resposta de um programa.
const RESPOSTA: Duration = Duration::from_millis(1500);
/// Quanto esperar a janela de um programa que acabou de abrir.
const ESPERA_DA_JANELA: Duration = Duration::from_secs(5);
/// Entre a primeira leitura de um navegador e as seguintes.
const ENTRE_LEITURAS: Duration = Duration::from_millis(400);
/// Quanto a leitura de uma janela leva, no máximo.
const LEITURA: Duration = Duration::from_secs(4);
/// Itens visitados, no máximo (os lidos têm o próprio limite).
const VISITAS: usize = 6_000;

const RAIZ: &str = "/org/a11y/atspi/accessible/root";
const ACESSIVEL: &str = "org.a11y.atspi.Accessible";
const PROPRIEDADES: &str = "org.freedesktop.DBus.Properties";

/// Estados (`AtspiStateType`), pela posição do bit.
const ATIVA: u32 = 1;
const COM_FOCO: u32 = 12;
const MOSTRANDO: u32 = 25;

/// Papéis (`AtspiRole`).
mod papel {
    pub const CAIXA_DE_MARCAR: u32 = 7;
    pub const CAIXA_DE_ESCOLHA: u32 = 11;
    pub const DIALOGO: u32 = 16;
    pub const JANELA_COM_BORDA: u32 = 23;
    pub const ITEM_DE_LISTA: u32 = 32;
    pub const ITEM_DE_MENU: u32 = 35;
    pub const ABA: u32 = 37;
    pub const SENHA: u32 = 40;
    pub const BOTAO: u32 = 43;
    pub const BOTAO_DE_OPCAO: u32 = 44;
    pub const TEXTO: u32 = 61;
    pub const BOTAO_LIGA_DESLIGA: u32 = 62;
    pub const JANELA: u32 = 69;
    pub const CAMPO: u32 = 79;
    pub const LINK: u32 = 88;
    pub const LINHA_DE_TABELA: u32 = 90;
    pub const ITEM_DE_ARVORE: u32 = 91;
    pub const PAGINA: u32 = 95;
}

/// Um item da árvore: de qual programa (o nome no barramento) e onde.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
pub struct Elemento(String, OwnedObjectPath);

/// Liga a acessibilidade no sistema, como faz um leitor de tela.
pub fn ligar() {
    let feito = Connection::session().and_then(|c| {
        c.call_method(
            Some("org.a11y.Bus"),
            "/org/a11y/bus",
            Some(PROPRIEDADES),
            "Set",
            &(
                "org.a11y.Status",
                "IsEnabled",
                zbus::zvariant::Value::from(true),
            ),
        )
        .map(|_| ())
    });
    if let Err(e) = feito {
        crate::diario(&format!("IA por voz: não liguei a acessibilidade: {e}"));
    }
}

/// O barramento da acessibilidade, aberto na primeira vez.
fn barramento() -> Result<Connection, String> {
    static ABERTO: Mutex<Option<Connection>> = Mutex::new(None);
    let mut aberto = ABERTO.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = aberto.as_ref() {
        // O barramento pode ter sido reiniciado (fim da sessão gráfica).
        if filhos(c, &raiz()).is_ok() {
            return Ok(c.clone());
        }
    }
    let abrir = || -> zbus::Result<Connection> {
        let endereco: String = Connection::session()?
            .call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.a11y.Bus"),
                "GetAddress",
                &(),
            )?
            .body()
            .deserialize()?;
        Builder::address(endereco.as_str())?
            .method_timeout(RESPOSTA)
            .build()
    };
    let c = abrir().map_err(|e| {
        crate::diario(&format!("IA por voz: sem o barramento do AT-SPI: {e}"));
        t(
            "este Linux está sem a acessibilidade (pacote at-spi2-core)",
            "this Linux has no accessibility service (at-spi2-core package)",
            "este Linux no tiene el servicio de accesibilidad (paquete at-spi2-core)",
        )
        .to_string()
    })?;
    *aberto = Some(c.clone());
    Ok(c)
}

fn raiz() -> Elemento {
    Elemento(
        "org.a11y.atspi.Registry".into(),
        OwnedObjectPath::try_from(RAIZ).expect("caminho fixo"),
    )
}

/// Chama um método de um item e lê a resposta.
fn chamar<A, R>(c: &Connection, e: &Elemento, onde: &str, metodo: &str, args: &A) -> zbus::Result<R>
where
    A: serde::Serialize + zbus::zvariant::DynamicType,
    R: serde::de::DeserializeOwned + Type,
{
    c.call_method(Some(e.0.as_str()), &e.1, Some(onde), metodo, args)?
        .body()
        .deserialize()
}

fn propriedade(c: &Connection, e: &Elemento, onde: &str, nome: &str) -> Option<OwnedValue> {
    chamar(c, e, PROPRIEDADES, "Get", &(onde, nome)).ok()
}

/// Um item que veio dentro de uma propriedade.
fn de_valor(v: OwnedValue) -> Option<Elemento> {
    let par = zbus::zvariant::Structure::try_from(v).ok()?;
    let [programa, caminho] = par.fields() else {
        return None;
    };
    Some(Elemento(
        programa.try_clone().ok()?.try_into().ok()?,
        OwnedObjectPath::from(
            zbus::zvariant::ObjectPath::try_from(caminho.try_clone().ok()?).ok()?,
        ),
    ))
}

fn nome(c: &Connection, e: &Elemento) -> String {
    propriedade(c, e, ACESSIVEL, "Name")
        .and_then(|v| String::try_from(v).ok())
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn filhos(c: &Connection, e: &Elemento) -> zbus::Result<Vec<Elemento>> {
    chamar(c, e, ACESSIVEL, "GetChildren", &())
}

fn qual_papel(c: &Connection, e: &Elemento) -> u32 {
    chamar(c, e, ACESSIVEL, "GetRole", &()).unwrap_or(0)
}

fn estados(c: &Connection, e: &Elemento) -> Vec<u32> {
    chamar(c, e, ACESSIVEL, "GetState", &()).unwrap_or_default()
}

fn tem(estados: &[u32], bit: u32) -> bool {
    estados
        .get((bit / 32) as usize)
        .is_some_and(|palavra| palavra & (1 << (bit % 32)) != 0)
}

/// A janela da frente, de qualquer programa menos o próprio Deskside e a barra
/// do GNOME.
///
/// Quase todo programa marca a sua como ativa. Os de GTK 4 (o editor de texto
/// e os Arquivos do GNOME novo) não marcavam até há pouco: neles, a janela da
/// frente é a que tem o cursor em algum item. Sem nenhum dos dois sinais, a do
/// programa aberto por último.
fn ativa(c: &Connection) -> Option<Elemento> {
    let mut outras = Vec::new();
    for app in filhos(c, &raiz()).ok()? {
        if app.0.is_empty() || matches!(nome(c, &app).as_str(), "gnome-shell" | "deskside-agent") {
            continue;
        }
        let Ok(janelas) = filhos(c, &app) else {
            continue;
        };
        for janela in janelas {
            if !matches!(
                qual_papel(c, &janela),
                papel::JANELA_COM_BORDA | papel::JANELA | papel::DIALOGO
            ) {
                continue;
            }
            let estados = estados(c, &janela);
            if tem(&estados, ATIVA) {
                return Some(janela);
            }
            if tem(&estados, MOSTRANDO) {
                outras.push(janela);
            }
        }
    }
    let com_cursor = outras.iter().position(|janela| {
        let mut achou = false;
        percorrer(c, janela, |_, _, estados| {
            achou = tem(estados, COM_FOCO);
            !achou
        });
        achou
    });
    match com_cursor {
        Some(i) => Some(outras.swap_remove(i)),
        // Sem sinal nenhum, a do programa que abriu por último.
        None => outras.pop(),
    }
}

fn sem_janela() -> String {
    t(
        "não consegui ler a janela da frente. Se for o navegador, feche-o e peça para eu \
         abri-lo de novo",
        "I couldn't read the front window. If it's the browser, close it and ask me to open it \
         again",
        "no pude leer la ventana de delante. Si es el navegador, ciérralo y pídeme que lo abra \
         de nuevo",
    )
    .into()
}

fn tipo(papel: u32) -> Option<Tipo> {
    Some(match papel {
        papel::LINK => Tipo::Link,
        papel::BOTAO
        | papel::BOTAO_LIGA_DESLIGA
        | papel::CAIXA_DE_MARCAR
        | papel::BOTAO_DE_OPCAO
        | papel::CAIXA_DE_ESCOLHA => Tipo::Botao,
        papel::ABA => Tipo::Aba,
        papel::ITEM_DE_LISTA | papel::LINHA_DE_TABELA | papel::ITEM_DE_ARVORE => Tipo::ItemDeLista,
        papel::ITEM_DE_MENU => Tipo::ItemDeMenu,
        papel::CAMPO | papel::TEXTO | papel::SENHA => Tipo::Campo,
        _ => return None,
    })
}

/// Quantos itens perguntar de uma vez. Um por um, uma página de vídeos numa
/// máquina virtual passava do prazo antes de chegar ao primeiro.
const DE_UMA_VEZ: usize = 24;

struct Visto {
    estados: Vec<u32>,
    papel: u32,
    filhos: Vec<Elemento>,
}

/// Pergunta estado, papel e filhos de vários itens ao mesmo tempo.
fn olhar(c: &Connection, itens: &[Elemento]) -> Vec<Visto> {
    use futures_util::future::{join3, join_all};
    async fn um<R: serde::de::DeserializeOwned + Type>(
        c: &zbus::Connection,
        e: &Elemento,
        metodo: &str,
    ) -> Option<R> {
        c.call_method(Some(e.0.as_str()), &e.1, Some(ACESSIVEL), metodo, &())
            .await
            .ok()?
            .body()
            .deserialize()
            .ok()
    }
    let c = c.inner();
    zbus::block_on(join_all(itens.iter().map(|e| async move {
        let (estados, papel, filhos) = join3(
            um(c, e, "GetState"),
            um(c, e, "GetRole"),
            um(c, e, "GetChildren"),
        )
        .await;
        Visto {
            estados: estados.unwrap_or_default(),
            papel: papel.unwrap_or(0),
            filhos: filhos.unwrap_or_default(),
        }
    })))
}

/// Visita a árvore do que aparece na tela, na ordem da página. `ver` devolve
/// `false` para parar.
fn percorrer(
    c: &Connection,
    janela: &Elemento,
    mut ver: impl FnMut(&Elemento, u32, &[u32]) -> bool,
) {
    let inicio = Instant::now();
    let mut visitados = 0;
    // Cada item, se está dentro da página, e o que já se perguntou dele.
    let mut pilha: Vec<(Elemento, bool, Option<Visto>)> = vec![(janela.clone(), false, None)];
    while let Some((e, na_pagina, visto)) = pilha.pop() {
        let visto = match visto {
            Some(v) => v,
            None => {
                // Este e os próximos da fila, que serão visitados logo depois.
                let quais: Vec<usize> = (0..pilha.len())
                    .rev()
                    .filter(|&i| pilha[i].2.is_none())
                    .take(DE_UMA_VEZ - 1)
                    .collect();
                let itens: Vec<Elemento> = std::iter::once(e.clone())
                    .chain(quais.iter().map(|&i| pilha[i].0.clone()))
                    .collect();
                let mut vistos = olhar(c, &itens).into_iter();
                let Some(primeiro) = vistos.next() else {
                    return;
                };
                for (i, v) in quais.into_iter().zip(vistos) {
                    pilha[i].2 = Some(v);
                }
                primeiro
            }
        };
        visitados += 1;
        if visitados > VISITAS || inicio.elapsed() > LEITURA {
            crate::diario(&format!(
                "IA por voz: leitura da janela interrompida em {visitados} itens"
            ));
            return;
        }
        // A própria janela nem sempre se diz "mostrando".
        let mostrando = &e == janela || tem(&visto.estados, MOSTRANDO);
        // Fora da página, o que não aparece é menu fechado ou outra aba, com
        // tudo dentro. **Na página não**: um bloco de altura zero, com o
        // conteúdo transbordando dele, conta como fora da tela com os filhos à
        // vista. Pulando-o, de uma página de vídeos só se liam os botões do
        // navegador (visto numa VM com Ubuntu em 29/12).
        if !mostrando && !na_pagina {
            continue;
        }
        if mostrando && !ver(&e, visto.papel, &visto.estados) {
            return;
        }
        let na_pagina = na_pagina || visto.papel == papel::PAGINA;
        pilha.extend(
            visto
                .filhos
                .into_iter()
                .rev()
                .filter(|f| !f.0.is_empty())
                .map(|f| (f, na_pagina, None)),
        );
    }
}

/// O endereço da página, de um documento de navegador.
fn endereco_da_pagina(c: &Connection, e: &Elemento) -> Option<String> {
    ["DocURL", "URI"].iter().find_map(|nome| {
        chamar::<_, String>(
            c,
            e,
            "org.a11y.atspi.Document",
            "GetAttributeValue",
            &(*nome,),
        )
        .ok()
        .filter(|u| !u.is_empty())
    })
}

/// Lê os itens da janela, e de novo enquanto a página não vier inteira.
///
/// O Firefox só prepara os nomes e os endereços da página quando alguém os
/// pergunta: a primeira leitura de todas vem com buracos (visto no Firefox
/// 162: de dois links, faltava um), e a seguinte vem certa. Depois disso ele
/// os mantém prontos, então basta uma vez por programa.
fn ler_ate_completar(c: &Connection, janela: &Elemento) -> (Leitura, Vec<Elemento>) {
    static JA_LIDOS: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut lida = ler_itens(c, janela);
    if lida.0.endereco.is_none() {
        return lida;
    }
    let mut ja_lidos = JA_LIDOS.lock().unwrap_or_else(|e| e.into_inner());
    if ja_lidos.contains(&janela.0) {
        return lida;
    }
    ja_lidos.push(janela.0.clone());
    let quantos = |l: &(Leitura, Vec<Elemento>)| {
        let com_endereco = l.0.itens.iter().filter(|i| i.endereco.is_some()).count();
        (l.0.itens.len(), com_endereco)
    };
    for _ in 0..4 {
        std::thread::sleep(ENTRE_LEITURAS);
        let nova = ler_itens(c, janela);
        let igual = quantos(&nova) == quantos(&lida);
        lida = nova;
        if igual {
            break;
        }
    }
    lida
}

fn ler_itens(c: &Connection, janela: &Elemento) -> (Leitura, Vec<Elemento>) {
    let mut leitura = Leitura {
        titulo: nome(c, janela),
        ..Leitura::default()
    };
    let mut elementos = Vec::new();
    percorrer(c, janela, |e, papel, _| {
        if papel == papel::PAGINA && leitura.endereco.is_none() {
            leitura.endereco = endereco_da_pagina(c, e);
        }
        if let Some(tipo) = tipo(papel) {
            let nome = nome(c, e);
            if !nome.is_empty() {
                let endereco = (tipo == Tipo::Link)
                    .then(|| {
                        chamar::<_, String>(c, e, "org.a11y.atspi.Hyperlink", "GetURI", &(0i32,))
                            .ok()
                    })
                    .flatten()
                    .filter(|u| !u.is_empty());
                leitura.itens.push(Item {
                    nome,
                    tipo,
                    endereco,
                });
                elementos.push(e.clone());
            }
        }
        elementos.len() < MAXIMO_DE_ITENS as usize
    });
    (leitura, elementos)
}

pub fn ler() -> Result<Janela, String> {
    let c = barramento()?;
    // Um programa que acabou de abrir leva alguns segundos para se mostrar (o
    // Firefox empacotado do Ubuntu, numa máquina virtual, mais de cinco).
    let inicio = Instant::now();
    let janela = loop {
        match ativa(&c) {
            Some(j) => break j,
            None if inicio.elapsed() < ESPERA_DA_JANELA => {
                std::thread::sleep(Duration::from_millis(300));
            }
            None => {
                let vistos = filhos(&c, &raiz()).map_or(0, |f| f.len());
                crate::diario(&format!(
                    "IA por voz: nenhuma janela legível ({vistos} programas na acessibilidade)"
                ));
                return Err(sem_janela());
            }
        }
    };
    let (leitura, elementos) = ler_ate_completar(&c, &janela);
    // O Chrome aberto sem a leitura ligada mostra a janela e um filho que não
    // existe.
    if elementos.is_empty()
        && filhos(&c, &janela).is_ok_and(|f| f.iter().any(|f| f.1.as_str().ends_with("/null")))
    {
        return Err(t(
            "o navegador precisa ser reaberto para a IA ler a página. Feche-o e peça para a IA \
             abri-lo",
            "the browser must be reopened so the AI can read the page. Close it and ask the AI \
             to open it",
            "hay que reabrir el navegador para que la IA lea la página. Ciérralo y pide a la IA \
             que lo abra",
        )
        .into());
    }
    Ok(Janela { leitura, elementos })
}

fn sumiu() -> String {
    t(
        "o item sumiu da janela",
        "the item is gone from the window",
        "el elemento desapareció de la ventana",
    )
    .into()
}

/// Aciona pela própria acessibilidade ("clique", "abrir"): no Wayland não se
/// sabe onde um item está na tela, então não dá para mandar o mouse até ele.
pub fn acionar(janela: &Janela, i: usize) -> Result<(), String> {
    let c = barramento()?;
    let e = janela.elementos.get(i).ok_or_else(sumiu)?;
    let quantas = propriedade(&c, e, "org.a11y.atspi.Action", "NActions")
        .and_then(|v| i32::try_from(v).ok())
        .unwrap_or(0);
    if quantas > 0
        && chamar::<_, bool>(&c, e, "org.a11y.atspi.Action", "DoAction", &(0i32,)).unwrap_or(false)
    {
        return Ok(());
    }
    // Uma linha de lista do GTK não tem ação: escolher é o que há.
    let pai: Option<Elemento> = propriedade(&c, e, ACESSIVEL, "Parent").and_then(de_valor);
    let indice: Option<i32> = chamar(&c, e, ACESSIVEL, "GetIndexInParent", &()).ok();
    if let (Some(pai), Some(indice)) = (pai, indice) {
        if chamar::<_, bool>(
            &c,
            &pai,
            "org.a11y.atspi.Selection",
            "SelectChild",
            &(indice,),
        )
        .unwrap_or(false)
        {
            return Ok(());
        }
    }
    Err(t(
        "este item não aceita o clique",
        "this item doesn't accept the click",
        "este elemento no acepta el clic",
    )
    .into())
}

pub fn focar(janela: &Janela, i: usize) -> Result<(), String> {
    let c = barramento()?;
    let e = janela.elementos.get(i).ok_or_else(sumiu)?;
    let foi: bool = chamar(&c, e, "org.a11y.atspi.Component", "GrabFocus", &()).unwrap_or(false);
    if !foi {
        return Err(t(
            "não pus o cursor no campo",
            "I couldn't put the cursor in the field",
            "no pude poner el cursor en el campo",
        )
        .into());
    }
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

pub fn janela_da_frente() -> Option<(isize, String)> {
    use std::hash::{Hash, Hasher};
    let c = barramento().ok()?;
    let janela = ativa(&c)?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&janela.0, janela.1.as_str()).hash(&mut h);
    Some((h.finish() as isize, nome(&c, &janela)))
}

/// O item com o foco. Achá-lo percorre a janela; as perguntas seguintes do
/// mesmo pedido (é senha? o que está escrito?) usam o que foi achado, se ele
/// ainda tiver o foco.
fn em_foco(c: &Connection) -> Option<(Elemento, u32)> {
    static ULTIMO: Mutex<Option<(Elemento, u32)>> = Mutex::new(None);
    let mut ultimo = ULTIMO.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((e, papel)) = ultimo.as_ref() {
        if tem(&estados(c, e), COM_FOCO) {
            return Some((e.clone(), *papel));
        }
    }
    let janela = ativa(c)?;
    let mut achado = None;
    // O mais fundo com o foco: a página também se diz focada, e o campo está
    // dentro dela.
    percorrer(c, &janela, |e, papel, estados| {
        if tem(estados, COM_FOCO) {
            achado = Some((e.clone(), papel));
        }
        true
    });
    ultimo.clone_from(&achado);
    achado
}

pub fn campo_de_senha() -> bool {
    barramento()
        .ok()
        .and_then(|c| em_foco(&c))
        .is_some_and(|(_, papel)| papel == papel::SENHA)
}

pub fn texto_em_foco() -> Option<String> {
    let c = barramento().ok()?;
    let (e, _) = em_foco(&c)?;
    const TEXTO: &str = "org.a11y.atspi.Text";
    let maximo = super::MAXIMO_DE_TEXTO as i32 + 1;
    // O Firefox devolve vazio para um fim além do texto.
    let fim = propriedade(&c, &e, TEXTO, "CharacterCount")
        .and_then(|v| i32::try_from(v).ok())
        .map_or(maximo, |n| n.min(maximo));
    chamar(&c, &e, TEXTO, "GetText", &(0i32, fim)).ok()
}
