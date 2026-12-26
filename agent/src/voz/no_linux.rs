//! A acessibilidade num Linux de verdade: um servidor gráfico (o `Xvfb` serve),
//! um gerenciador de janelas, o `at-spi2-core` e os programas abertos pelos
//! testes. Fora do `cargo test` comum:
//!
//! ```text
//! dbus-run-session -- xvfb-run -s "-screen 0 1280x900x24" sh -c \
//!   'openbox & cargo test --lib voz::no_linux -- --ignored --nocapture --test-threads=1'
//! ```

use std::process::{Child, Command};
use std::time::{Duration, Instant};

use super::acessibilidade;
use super::acoes::Acao;
use super::clicar::Tipo;
use super::executar::{executar, Desfecho, Real};

struct Aberto(Child);

impl Drop for Aberto {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn abrir(programa: &str, args: &[&str]) -> Aberto {
    Aberto(
        Command::new(programa)
            .args(args)
            .spawn()
            .unwrap_or_else(|e| panic!("não abri {programa}: {e}")),
    )
}

fn esperar_titulo(parte: &str) {
    let inicio = Instant::now();
    while inicio.elapsed() < Duration::from_secs(20) {
        if acessibilidade::janela_da_frente().is_some_and(|(_, t)| t.contains(parte)) {
            std::thread::sleep(Duration::from_millis(500));
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    panic!(
        "a janela \"{parte}\" não veio para a frente; na frente: {:?}",
        acessibilidade::janela_da_frente()
    );
}

/// Um formulário do GTK: ler, escrever num campo pelo nome, a senha barrada e
/// o botão.
#[test]
#[ignore]
fn formulario_do_gtk() {
    acessibilidade::ligar();
    let mut janela = abrir(
        "zenity",
        &[
            "--forms",
            "--title=Cadastro",
            "--text=Dados",
            "--add-entry=Assunto",
            "--add-password=Senha",
        ],
    );
    esperar_titulo("Cadastro");
    let inicio = Instant::now();
    let l = acessibilidade::ler().unwrap().leitura;
    println!("lida em {:?}: {l:#?}", inicio.elapsed());
    assert!(l.itens.iter().any(|i| i.tipo == Tipo::Botao));

    let mut pc = Real::novo();
    let r = executar(
        &[Acao::Digitar {
            texto: "reunião às 9h".into(),
        }],
        true,
        &mut pc,
    );
    println!(
        "digitar: {r:?}; em foco: {:?}",
        acessibilidade::texto_em_foco()
    );
    assert_eq!(r.desfecho, Desfecho::Feito, "{}", r.mensagem);
    assert_eq!(
        acessibilidade::texto_em_foco().as_deref(),
        Some("reunião às 9h")
    );

    let botao = l
        .itens
        .iter()
        .find(|i| i.tipo == Tipo::Botao)
        .unwrap()
        .nome
        .clone();
    let r = executar(&[Acao::LerEClicar { alvo: botao }], true, &mut pc);
    assert_eq!(r.desfecho, Desfecho::Feito, "{}", r.mensagem);
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        janela.0.try_wait().unwrap().is_some(),
        "o botão não fechou a janela"
    );
}

/// Uma página no Chrome ou no Firefox (`NAVEGADOR` diz qual).
#[test]
#[ignore]
fn pagina_no_navegador() {
    acessibilidade::ligar();
    let Ok(navegador) = std::env::var("NAVEGADOR") else {
        panic!("diga onde está o navegador em NAVEGADOR");
    };
    let pasta = std::env::temp_dir().join("deskside-pagina");
    let _ = std::fs::remove_dir_all(&pasta);
    std::fs::create_dir_all(&pasta).unwrap();
    let pagina = pasta.join("pagina.html");
    std::fs::write(
        &pagina,
        r#"<title>Teste</title><h1>Receitas</h1>
        <a href="https://exemplo.com/1">Bolo de cenoura</a><br>
        <a href="https://exemplo.com/2">Pudim</a><br>
        <label>Busca <input id=b></label>
        <label>Senha <input type=password></label>
        <button onclick="document.title='Aceito'">Aceitar cookies</button>
        <button>Comprar agora</button>"#,
    )
    .unwrap();
    let perfil = pasta.join("perfil").display().to_string();
    let endereco = format!("file://{}", pagina.display());
    let dados = format!("--user-data-dir={perfil}");
    let argumentos = if navegador.contains("firefox") {
        std::fs::create_dir_all(&perfil).unwrap();
        // Sem as telas de boas-vindas, que tomam o lugar da página.
        std::fs::write(
            format!("{perfil}/user.js"),
            r#"user_pref("browser.aboutwelcome.enabled", false);
            user_pref("browser.preonboarding.enabled", false);
            user_pref("termsofuse.bypassNotification", true);
            user_pref("datareporting.policy.dataSubmissionEnabled", false);"#,
        )
        .unwrap();
        vec!["--new-instance", "--profile", &perfil, &endereco]
    } else {
        vec![
            "--no-sandbox",
            "--no-first-run",
            // Como o agente o abre (ver `apps_linux::abrir_url`).
            "--force-renderer-accessibility",
            &dados,
            &endereco,
        ]
    };
    let _janela = abrir(&navegador, &argumentos);
    esperar_titulo("Teste");
    // O navegador leva alguns segundos para publicar a página.
    let inicio = Instant::now();
    let l = loop {
        let antes = Instant::now();
        match acessibilidade::ler() {
            // O Firefox publica o nome do link um pouco antes do endereço.
            Ok(j)
                if j.leitura
                    .itens
                    .iter()
                    .any(|i| i.nome == "Pudim" && i.endereco.is_some()) =>
            {
                println!("lida em {:?}: {:#?}", antes.elapsed(), j.leitura);
                break j.leitura;
            }
            r if inicio.elapsed() > Duration::from_secs(20) => {
                panic!("a página não apareceu: {:?}", r.map(|j| j.leitura))
            }
            _ => std::thread::sleep(Duration::from_millis(500)),
        }
    };
    assert!(l
        .itens
        .iter()
        .any(|i| i.nome == "Pudim" && i.endereco.as_deref() == Some("https://exemplo.com/2")));

    let mut pc = Real::novo();
    let r = executar(
        &[Acao::EscreverEm {
            campo: "busca".into(),
            texto: "ação às 9h".into(),
        }],
        true,
        &mut pc,
    );
    println!(
        "escrever: {r:?}; em foco: {:?}",
        acessibilidade::texto_em_foco()
    );
    assert_eq!(r.desfecho, Desfecho::Feito, "{}", r.mensagem);
    assert_eq!(
        acessibilidade::texto_em_foco().as_deref(),
        Some("ação às 9h")
    );

    let r = executar(
        &[Acao::EscreverEm {
            campo: "senha".into(),
            texto: "abc".into(),
        }],
        true,
        &mut pc,
    );
    assert_eq!(r.desfecho, Desfecho::Recusado, "{}", r.mensagem);
    let r = executar(
        &[Acao::LerEClicar {
            alvo: "comprar agora".into(),
        }],
        true,
        &mut pc,
    );
    assert_eq!(r.desfecho, Desfecho::Recusado, "{}", r.mensagem);
    let r = executar(
        &[Acao::LerEClicar {
            alvo: "aceitar cookies".into(),
        }],
        true,
        &mut pc,
    );
    assert_eq!(r.desfecho, Desfecho::Feito, "{}", r.mensagem);
    esperar_titulo("Aceito");
}
