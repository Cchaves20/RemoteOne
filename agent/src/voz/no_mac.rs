//! A IA por voz num Mac de verdade: o modelo responde, a janela é lida, o
//! clique acerta, o texto chega ao campo. Precisam de tela, da permissão de
//! Acessibilidade e (o do modelo) de 2,5 GB de download; por isso só rodam
//! quando pedidos, no workflow `.github/workflows/voz-mac.yml`:
//!
//!     cargo test --lib voz::no_mac -- --ignored --test-threads=1 --nocapture

use super::acoes::{Acao, Atalho, Local, ModoDoTema};
use super::executar::{executar, procurar, Computador, Desfecho, Real};
use super::servidor::{self, Caminhos, Servidor};
use super::{acessibilidade, clicar};
use std::process::Command;
use std::time::{Duration, Instant};

const PAGINA: &str = r#"<!doctype html><html lang="pt-BR"><meta charset="utf-8">
<title>inicio</title><body style="font:18px sans-serif">
<nav><a href="/#assine">Ajuda e contato</a> <a href="/#v" aria-label="Vídeos do canal">V</a></nav>
<button onclick="document.title='inscrito'">Inscreva-se</button>
<div role="button" tabindex="0" onclick="document.title='anuncio'">Pular anúncio</div>
<p><label>Assunto <input id="a" oninput="document.title='assunto='+this.value"></label>
<p><input placeholder="Pesquisar" oninput="document.title='busca='+this.value">
<p><label>Senha <input id="s" type="password"></label>
<div style="height:4000px"></div><button>Botão lá embaixo</button>
<script>addEventListener('scroll',()=>{document.title='rolou '+Math.round(scrollY)})</script>"#;

fn pausa(segundos: f32) {
    std::thread::sleep(Duration::from_secs_f32(segundos));
}

fn foto(nome: &str) {
    let pasta = std::env::var("FOTOS").unwrap_or_else(|_| "/tmp".into());
    let _ = Command::new("/usr/sbin/screencapture")
        .args(["-x", "-t", "jpg", &format!("{pasta}/{nome}.jpg")])
        .status();
}

fn titulo() -> String {
    acessibilidade::janela_da_frente()
        .map(|(_, t)| t)
        .unwrap_or_default()
}

/// Espera o título da janela da frente ter `parte`.
fn espera_titulo(parte: &str) -> Result<(), String> {
    let inicio = Instant::now();
    while inicio.elapsed() < Duration::from_secs(10) {
        if titulo().contains(parte) {
            return Ok(());
        }
        pausa(0.2);
    }
    Err(format!("esperava {parte:?}, o título é {:?}", titulo()))
}

fn relatar(falhas: &mut Vec<String>, o_que: &str, r: Result<(), String>) {
    match r {
        Ok(()) => println!("  ok    {o_que}"),
        Err(e) => {
            println!("  FALHA {o_que}: {e}");
            falhas.push(format!("{o_que}: {e}"));
        }
    }
}

fn conferir(certo: bool, senao: String) -> Result<(), String> {
    certo.then_some(()).ok_or(senao)
}

fn no_navegador(app: &str) {
    acessibilidade::exigir_permissao().unwrap();
    let pagina = std::env::temp_dir().join("deskside-voz.html");
    std::fs::write(&pagina, PAGINA).unwrap();
    let pagina = pagina.to_string_lossy();
    let abrir = crate::mac::open(&[
        "-a",
        app,
        &pagina,
        "--args",
        "--no-first-run",
        "--no-default-browser-check",
    ]);
    println!("abrir: {abrir:?}");
    pausa(10.0);
    let mut falhas = Vec::new();
    println!("== {app}: na frente {:?}", titulo());
    foto(&format!("{app}-1-aberto"));

    let mut pc = Real::novo();
    let mut leitura = clicar::Leitura::default();
    for vez in 1..=12 {
        let inicio = Instant::now();
        match pc.ler_janela() {
            Ok(l) => {
                println!(
                    "  leitura {vez}: {} itens em {:.2} s, endereço {:?}",
                    l.itens.len(),
                    inicio.elapsed().as_secs_f32(),
                    l.endereco
                );
                leitura = l;
            }
            Err(e) => println!("  leitura {vez}: {e}"),
        }
        if leitura.itens.iter().any(|i| i.nome.contains("Inscreva-se")) {
            break;
        }
        pausa(0.5);
    }
    for i in &leitura.itens {
        println!("    {:?} {:?} {:?}", i.tipo, i.nome, i.endereco);
    }
    for nome in [
        "Inscreva-se",
        "Pular anúncio",
        "Ajuda e contato",
        "Vídeos do canal",
        "Assunto",
        "Pesquisar",
    ] {
        relatar(
            &mut falhas,
            &format!("lê {nome:?}"),
            conferir(
                leitura.itens.iter().any(|i| i.nome.contains(nome)),
                "não apareceu".into(),
            ),
        );
    }
    relatar(
        &mut falhas,
        "não lê o que está fora da tela",
        conferir(
            !leitura.itens.iter().any(|i| i.nome.contains("lá embaixo")),
            "apareceu".into(),
        ),
    );

    let mut pedir = |acoes: &[Acao]| {
        let r = executar(acoes, true, &mut pc);
        conferir(
            r.desfecho == Desfecho::Feito,
            format!("{:?}: {}", r.desfecho, r.mensagem),
        )
    };
    let clica = |alvo: &str| Acao::LerEClicar { alvo: alvo.into() };
    let atalho = |nome: Atalho| Acao::Atalho { nome };
    relatar(
        &mut falhas,
        "clica em inscrever-se",
        pedir(&[clica("inscrever-se")]).and_then(|()| espera_titulo("inscrito")),
    );
    relatar(
        &mut falhas,
        "clica em pular anúncio",
        pedir(&[clica("pular anúncio")]).and_then(|()| espera_titulo("anuncio")),
    );
    relatar(
        &mut falhas,
        "escreve no assunto",
        pedir(&[Acao::EscreverEm {
            campo: "assunto".into(),
            texto: "reunião amanhã às 9h".into(),
        }])
        .and_then(|()| espera_titulo("assunto=reunião amanhã às 9h")),
    );
    relatar(
        &mut falhas,
        "escreve na busca",
        pedir(&[Acao::EscreverEm {
            campo: "pesquisar".into(),
            texto: "pão".into(),
        }])
        .and_then(|()| espera_titulo("busca=pão")),
    );
    foto(&format!("{app}-2-escrito"));
    let senha = pedir(&[Acao::EscreverEm {
        campo: "senha".into(),
        texto: "abc".into(),
    }]);
    relatar(
        &mut falhas,
        "recusa o campo de senha",
        conferir(
            senha.as_ref().is_err_and(|e| e.contains("Recusado")),
            format!("{senha:?}"),
        ),
    );
    // Tira o foco dos campos antes de rolar.
    let _ = pedir(&[clica("pular anúncio")]);
    pausa(0.5);
    relatar(
        &mut falhas,
        "vai ao fim da página",
        pedir(&[atalho(Atalho::FimDaPagina)]).and_then(|()| espera_titulo("rolou 3")),
    );
    relatar(
        &mut falhas,
        "volta ao topo",
        pedir(&[atalho(Atalho::InicioDaPagina)]).and_then(|()| espera_titulo("rolou 0")),
    );
    relatar(
        &mut falhas,
        "desce a página",
        pedir(&[atalho(Atalho::RolarParaBaixo)]).and_then(|()| espera_titulo("rolou")),
    );
    relatar(
        &mut falhas,
        "maximiza",
        pedir(&[atalho(Atalho::MaximizarJanela)]),
    );
    pausa(1.0);
    foto(&format!("{app}-3-maximizada"));
    relatar(&mut falhas, "nova aba", pedir(&[atalho(Atalho::NovaAba)]));
    pausa(1.5);
    println!("  título com a aba nova: {:?}", titulo());
    relatar(
        &mut falhas,
        "aba anterior",
        pedir(&[atalho(Atalho::AbaAnterior)]).and_then(|()| espera_titulo("rolou")),
    );
    assert!(falhas.is_empty(), "{app}: {falhas:#?}");
}

#[test]
#[ignore = "precisa de tela e da permissão de Acessibilidade"]
fn chrome() {
    no_navegador("Google Chrome");
}

#[test]
#[ignore = "precisa de tela e da permissão de Acessibilidade"]
fn safari() {
    no_navegador("Safari");
}

#[test]
#[ignore = "mexe no Mac"]
fn programas_pastas_e_tema() {
    let mut falhas = Vec::new();
    let mut pc = Real::novo();
    let instalados = pc.instalados();
    println!("== {} programas instalados", instalados.len());
    for nome in [
        "calculadora",
        "bloco de notas",
        "safari",
        "explorador de arquivos",
        "ajustes do sistema",
        "chrome",
    ] {
        let achado = procurar(nome, &instalados).map(|a| a.name.clone());
        relatar(
            &mut falhas,
            &format!("acha {nome:?} ({achado:?})"),
            conferir(achado.is_some(), "não achou".into()),
        );
    }

    let r = executar(
        &[
            Acao::AbrirPrograma {
                nome: "calculadora".into(),
            },
            Acao::Digitar { texto: "12".into() },
        ],
        true,
        &mut pc,
    );
    relatar(
        &mut falhas,
        "abre a calculadora e espera ela aparecer",
        conferir(
            r.desfecho == Desfecho::Feito && titulo().to_lowercase().contains("calculat"),
            format!("{r:?}, na frente {:?}", titulo()),
        ),
    );
    foto("calculadora");
    let r = executar(
        &[Acao::FocarPrograma {
            nome: "finder".into(),
        }],
        true,
        &mut pc,
    );
    pausa(1.5);
    relatar(
        &mut falhas,
        "traz o Finder para a frente",
        conferir(
            titulo().contains("Finder"),
            format!("{r:?}, na frente {:?}", titulo()),
        ),
    );
    let r = executar(
        &[Acao::FecharPrograma {
            nome: "calculadora".into(),
        }],
        true,
        &mut pc,
    );
    pausa(1.5);
    let ainda = pc.abertos().iter().any(|a| a.name.contains("Calculator"));
    relatar(
        &mut falhas,
        "fecha a calculadora",
        conferir(
            r.desfecho == Desfecho::Feito,
            format!("{r:?} (aberta: {ainda})"),
        ),
    );

    let r = executar(
        &[
            Acao::AbrirPrograma {
                nome: "bloco de notas".into(),
            },
            Acao::Digitar {
                texto: "Oi, tudo bem? Ação às 9h.".into(),
            },
        ],
        true,
        &mut pc,
    );
    pausa(1.0);
    foto("textedit");
    let escrito = acessibilidade::texto_em_foco();
    relatar(
        &mut falhas,
        "abre o bloco de notas e escreve",
        conferir(
            escrito.as_deref() == Some("Oi, tudo bem? Ação às 9h."),
            format!("{r:?}, escrito {escrito:?}, na frente {:?}", titulo()),
        ),
    );

    for (o_que, atalho) in [
        ("minimiza a janela", Atalho::MinimizarJanela),
        ("fecha a janela", Atalho::FecharJanela),
    ] {
        let _ = executar(
            &[Acao::AbrirLocal {
                lugar: Local::Imagens,
            }],
            true,
            &mut pc,
        );
        let abriu = espera_titulo("Pictures");
        let r = executar(&[Acao::Atalho { nome: atalho }], true, &mut pc);
        pausa(2.0);
        relatar(
            &mut falhas,
            o_que,
            abriu.and(conferir(
                r.desfecho == Desfecho::Feito && !titulo().contains("Pictures"),
                format!("{r:?}, na frente {:?}", titulo()),
            )),
        );
    }

    for lugar in [
        Local::Downloads,
        Local::Documentos,
        Local::Imagens,
        Local::Musicas,
        Local::Videos,
        Local::AreaDeTrabalho,
        Local::Lixeira,
        Local::Aplicativos,
        Local::Configuracoes,
        Local::Wifi,
        Local::Bluetooth,
        Local::Som,
        Local::Tela,
        Local::Atualizacoes,
        Local::Energia,
    ] {
        let r = executar(&[Acao::AbrirLocal { lugar }], true, &mut pc);
        pausa(3.0);
        println!("  {lugar:?}: {:?} → {:?}", r.desfecho, titulo());
        relatar(
            &mut falhas,
            &format!("abre {}", lugar.nome()),
            conferir(r.desfecho == Desfecho::Feito, r.mensagem.clone()),
        );
        foto(&format!("local-{lugar:?}"));
    }

    let escuro = || {
        Command::new("/usr/bin/defaults")
            .args(["read", "-g", "AppleInterfaceStyle"])
            .output()
            .is_ok_and(|s| String::from_utf8_lossy(&s.stdout).contains("Dark"))
    };
    println!("  tema antes: escuro={}", escuro());
    for (modo, espera) in [(ModoDoTema::Escuro, true), (ModoDoTema::Claro, false)] {
        let r = executar(&[Acao::Tema { modo }], true, &mut pc);
        pausa(2.0);
        foto(&format!("tema-{modo:?}"));
        relatar(
            &mut falhas,
            &format!("tema {modo:?}"),
            conferir(escuro() == espera, format!("{r:?}, escuro={}", escuro())),
        );
    }
    println!("  medida: {:?}", pc.medir());
    assert!(falhas.is_empty(), "{falhas:#?}");
}

fn perguntar(onde: &str, s: &mut Servidor) -> Result<(), String> {
    for frase in [
        "pausa",
        "liga o modo escuro",
        "abre as configurações do wifi",
    ] {
        let r = s.conversar_ate(&super::corpo_do_pedido(frase), servidor::PRIMEIRA_VEZ)?;
        println!(
            "{onde}: {frase:?} → {:?} ({})",
            super::ler_resposta(&r),
            super::tempos(&r)
        );
    }
    Ok(())
}

/// O caminho inteiro do modelo: baixar, abrir o pacote, subir, responder,
/// salvar e restaurar o começo do pedido, e o vigia.
#[test]
#[ignore = "baixa 2,5 GB"]
fn modelo() {
    let pasta = std::env::temp_dir().join("deskside-voz-modelo");
    let inicio = Instant::now();
    super::instalar(&pasta).unwrap();
    println!("== instalado em {:.0} s", inicio.elapsed().as_secs_f32());
    assert!(super::instalada_em(&pasta));
    println!("compatível: {:?}", super::compat::medir(&pasta, true));
    let c = Caminhos::em(&pasta);
    println!("placa: {:?}", servidor::dispositivo(&c.exe));
    // A placa do Mac virtual do GitHub não é escolhida (ver
    // `escolher_dispositivo`), mas aqui vale tentar: é o caminho dos Macs de
    // verdade.
    match Servidor::iniciar(&c, Some("MTL0")) {
        Ok(mut s) => println!("Metal: {:?}", perguntar("Metal", &mut s)),
        Err(e) => println!("Metal: {e}"),
    }
    let inicio = Instant::now();
    let mut s = Servidor::iniciar(&c, None).unwrap();
    println!("carregado em {:.1} s", inicio.elapsed().as_secs_f32());
    perguntar("processador", &mut s).unwrap();
    println!("salvar: {:?}", s.vaga("save", "t.bin").unwrap());
    println!("restaurar: {:?}", s.vaga("restore", "t.bin").unwrap());

    // O agente some (aqui, um processo qualquer no lugar dele): o servidor tem
    // de ser encerrado.
    let mut agente = Command::new("/bin/sleep").arg("600").spawn().unwrap();
    let mut vigia = servidor::vigiar_o_agente(agente.id(), s.processo()).unwrap();
    pausa(6.0);
    assert!(s.vivo(), "o vigia encerrou com o agente de pé");
    agente.kill().unwrap();
    agente.wait().unwrap();
    pausa(8.0);
    assert!(!s.vivo(), "o servidor ficou órfão");
    let _ = vigia.wait();
    println!("vigia: ok");
}
