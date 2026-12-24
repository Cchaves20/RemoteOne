//! Grava quando o agente foi compilado e, no Windows, embute o ícone e os dados
//! de versão no executável.
//!
//! A data serve à atualização automática (`src/atualizacao.rs`): uma versão do
//! site publicada **antes** desta compilação é mais velha, e não a substitui.
//!
//! Sem isto o `.exe` fica com o ícone genérico do Windows, e todo atalho que
//! aponte para ele herda esse ícone - inclusive o do Menu Iniciar. Não é
//! enfeite: um programa que se propõe a ficar instalado e a receber controle
//! remoto da máquina precisa ser reconhecível de relance. Um binário sem cara
//! nenhuma é exatamente o que se espera de algo indesejado.
//!
//! Os dados de versão também aparecem em Detalhes, nas propriedades do
//! arquivo, e no aviso do SmartScreen: sem eles a caixa azul diz "Editor
//! desconhecido" e mais nada.

fn main() {
    // Só muda quando o código muda: sem mudança, o cargo não recompila, e a
    // data continua sendo a do executável que existe.
    for caminho in [
        "build.rs",
        "Cargo.toml",
        "Cargo.lock",
        "src",
        "assets",
        "vendor",
    ] {
        if std::path::Path::new(caminho).exists() {
            println!("cargo:rerun-if-changed={caminho}");
        }
    }
    let agora = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    println!("cargo:rustc-env=DESKSIDE_COMPILADO={agora}");

    // O recurso só existe no formato do Windows. Compilar isto ao rodar os
    // testes no Linux exigiria o `windres` do mingw, que não faz falta
    // nenhuma aqui - o alvo é outro.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut recurso = winresource::WindowsResource::new();
    recurso.set_icon("assets/deskside.ico");
    recurso.set("ProductName", "Deskside");
    recurso.set("FileDescription", "Agente do Deskside");
    recurso.set("CompanyName", "Deskside");
    recurso.set("LegalCopyright", "MIT");

    // Falhar aqui derrubaria a compilação inteira por causa de um ícone. O
    // aviso aparece, e o agente sai sem cara - que é o que já acontecia.
    if let Err(e) = recurso.compile() {
        println!("cargo:warning=não consegui embutir o ícone: {e}");
    }
}
