//! No Mac, resolver a tecla de um atalho com a janela do programa rodando.
//!
//! Fora dos testes comuns porque a queda que ele guarda só acontece com um
//! programa de janela ocupando a thread principal, e nos testes comuns ela é
//! do próprio `cargo test`. Ver `agent/src/teclas_mac.rs`.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    let na_principal = objc2::MainThreadMarker::new().expect("é a thread principal");
    let app = objc2_app_kit::NSApplication::sharedApplication(na_principal);
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(1));
        // `antigo`: o caminho que derrubava o agente, para comparar à mão.
        if std::env::var("TECLAS").as_deref() == Ok("antigo") {
            use enigo::{Direction, Enigo, Key, Keyboard, Settings};
            let mut enigo = Enigo::new(&Settings::default()).expect("sem permissão");
            println!("antigo: vou pedir o ⌘V ao enigo");
            let r = enigo.key(Key::Unicode('v'), Direction::Click);
            println!("antigo: sobreviveu, {r:?}");
            std::process::exit(0);
        }
        for c in ('a'..='z').chain('0'..='9') {
            let tecla = deskside_agent::teclas_mac::tecla(c);
            assert!(tecla.is_some(), "sem tecla para {c}");
        }
        println!("v = {:?}", deskside_agent::teclas_mac::tecla('v'));
        if std::env::var("TECLAS").as_deref() == Ok("apertar") {
            use deskside_agent::input::{InputAction, Modifier};
            let r = deskside_agent::injector::controller().apply(&InputAction::KeyCombo {
                modifiers: vec![Modifier::Ctrl],
                key: "v".into(),
            });
            println!("⌘V: {r:?}");
            assert!(r.is_ok());
        }
        std::process::exit(0);
    });
    // Um pânico na outra thread não encerraria a janela sozinho.
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(20));
        println!("não terminou");
        std::process::exit(1);
    });
    app.run();
}
