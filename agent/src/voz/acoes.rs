//! As ações que a IA por voz pode pedir, e o que cada uma vira no computador.
//!
//! O formato é o do esquema em `assets/voz/esquema.json`: o llama-server só
//! deixa o modelo responder dentro dele, então tudo o que chega aqui já é uma
//! destas variantes. A lista é fechada de propósito — o modelo não tem como
//! pedir nada que não esteja nela.

use serde::{Deserialize, Serialize};

use super::idioma::t;
use crate::input::{InputAction, MediaAction, Modifier, SpecialKey};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "acao", rename_all = "snake_case")]
pub enum Acao {
    Pesquisar {
        onde: Lugar,
        termos: String,
    },
    AbrirSite {
        site: String,
    },
    AbrirPrograma {
        nome: String,
    },
    FecharPrograma {
        nome: String,
    },
    FocarPrograma {
        nome: String,
    },
    Midia {
        comando: ComandoMidia,
    },
    Volume {
        comando: ComandoVolume,
    },
    Brilho {
        comando: ComandoBrilho,
        valor: u8,
    },
    Digitar {
        texto: String,
    },
    Atalho {
        nome: Atalho,
    },
    LerEClicar {
        alvo: String,
    },
    Energia {
        comando: ComandoEnergia,
    },
    /// Uma pergunta sobre o próprio computador; a resposta vai ao celular.
    Informar {
        o_que: Informacao,
    },
    /// Uma pasta ou tela de configurações conhecida (lista fixa).
    AbrirLocal {
        lugar: Local,
    },
    Tema {
        modo: ModoDoTema,
    },
    /// Uma automação da conta, pelo nome.
    RodarAutomacao {
        nome: String,
    },
    /// Põe o cursor num campo da janela, pelo nome, e escreve nele.
    EscreverEm {
        campo: String,
        texto: String,
    },
    /// Vem primeiro: as ações seguintes são o que a automação vai fazer (ver
    /// `voz::automacao`). `hora` e `dias` podem vir vazios.
    CriarAutomacao {
        nome: String,
        hora: String,
        dias: String,
    },
    NaoConsigo {
        motivo: String,
    },
    Recusar {
        motivo: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Informacao {
    Bateria,
    Memoria,
    Processador,
    Disco,
    ProgramasAbertos,
}

/// Pastas e telas de configuração que a voz abre. Só abrir: nada aqui apaga, move
/// ou muda arquivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Local {
    Downloads,
    Documentos,
    Imagens,
    Musicas,
    Videos,
    AreaDeTrabalho,
    Lixeira,
    Configuracoes,
    Wifi,
    Bluetooth,
    Som,
    Tela,
    Atualizacoes,
    Energia,
    Aplicativos,
}

impl Local {
    /// O que se pede ao sistema para abrir. Lista fixa: o modelo escolhe um
    /// nome, nunca um caminho.
    pub fn destino(self) -> &'static str {
        if cfg!(target_os = "macos") {
            self.destino_no_mac()
        } else if cfg!(target_os = "linux") {
            self.destino_no_linux()
        } else {
            self.destino_no_windows()
        }
    }

    /// Pastas pelo `shell:`, telas pelo `ms-settings:`.
    pub fn destino_no_windows(self) -> &'static str {
        match self {
            Local::Downloads => "shell:Downloads",
            Local::Documentos => "shell:Personal",
            Local::Imagens => "shell:My Pictures",
            Local::Musicas => "shell:My Music",
            Local::Videos => "shell:My Video",
            Local::AreaDeTrabalho => "shell:Desktop",
            Local::Lixeira => "shell:RecycleBinFolder",
            Local::Configuracoes => "ms-settings:",
            Local::Wifi => "ms-settings:network-wifi",
            Local::Bluetooth => "ms-settings:bluetooth",
            Local::Som => "ms-settings:sound",
            Local::Tela => "ms-settings:display",
            Local::Atualizacoes => "ms-settings:windowsupdate",
            Local::Energia => "ms-settings:powersleep",
            Local::Aplicativos => "ms-settings:appsfeatures",
        }
    }

    /// Pastas da pessoa (`pasta:`, dentro da casa dela) ou de todos (com `/`),
    /// e as telas dos Ajustes do Sistema pelo endereço de cada uma (os nomes
    /// são do macOS 13 em diante, o mínimo da IA).
    pub fn destino_no_mac(self) -> &'static str {
        match self {
            Local::Downloads => "pasta:Downloads",
            Local::Documentos => "pasta:Documents",
            Local::Imagens => "pasta:Pictures",
            Local::Musicas => "pasta:Music",
            Local::Videos => "pasta:Movies",
            Local::AreaDeTrabalho => "pasta:Desktop",
            Local::Lixeira => "pasta:.Trash",
            Local::Aplicativos => "pasta:/Applications",
            Local::Configuracoes => "x-apple.systempreferences:",
            Local::Wifi => "x-apple.systempreferences:com.apple.wifi-settings-extension",
            Local::Bluetooth => "x-apple.systempreferences:com.apple.BluetoothSettings",
            Local::Som => "x-apple.systempreferences:com.apple.Sound-Settings.extension",
            Local::Tela => "x-apple.systempreferences:com.apple.Displays-Settings.extension",
            Local::Atualizacoes => {
                "x-apple.systempreferences:com.apple.Software-Update-Settings.extension"
            }
            Local::Energia => "x-apple.systempreferences:com.apple.Battery-Settings.extension",
        }
    }

    /// Pastas pelo nome no `xdg-user-dir`, que sabe onde cada uma está em
    /// qualquer idioma; telas pelo nome do painel do GNOME (o KDE tem os dele,
    /// ver `Real::abrir_local`).
    pub fn destino_no_linux(self) -> &'static str {
        match self {
            Local::Downloads => "xdg:DOWNLOAD",
            Local::Documentos => "xdg:DOCUMENTS",
            Local::Imagens => "xdg:PICTURES",
            Local::Musicas => "xdg:MUSIC",
            Local::Videos => "xdg:VIDEOS",
            Local::AreaDeTrabalho => "xdg:DESKTOP",
            Local::Lixeira => "trash:///",
            Local::Configuracoes => "painel:",
            Local::Wifi => "painel:wifi",
            Local::Bluetooth => "painel:bluetooth",
            Local::Som => "painel:sound",
            Local::Tela => "painel:display",
            Local::Atualizacoes => "painel:updates",
            Local::Energia => "painel:power",
            Local::Aplicativos => "painel:applications",
        }
    }

    /// Como aparece na frase do celular ("Abrindo a pasta Downloads").
    pub fn nome(self) -> &'static str {
        match self {
            Local::Atualizacoes if cfg!(target_os = "windows") => {
                t("o Windows Update", "Windows Update", "Windows Update")
            }
            Local::Aplicativos if cfg!(target_os = "macos") => t(
                "a pasta Aplicativos",
                "the Applications folder",
                "la carpeta Aplicaciones",
            ),
            Local::Downloads => t(
                "a pasta Downloads",
                "the Downloads folder",
                "la carpeta Descargas",
            ),
            Local::Documentos => t(
                "a pasta Documentos",
                "the Documents folder",
                "la carpeta Documentos",
            ),
            Local::Imagens => t(
                "a pasta Imagens",
                "the Pictures folder",
                "la carpeta Imágenes",
            ),
            Local::Musicas => t("a pasta Músicas", "the Music folder", "la carpeta Música"),
            Local::Videos => t("a pasta Vídeos", "the Videos folder", "la carpeta Vídeos"),
            Local::AreaDeTrabalho => t(
                "a pasta da área de trabalho",
                "the Desktop folder",
                "la carpeta Escritorio",
            ),
            Local::Lixeira => t("a lixeira", "the trash", "la papelera"),
            Local::Configuracoes => t("as configurações", "settings", "la configuración"),
            Local::Wifi => t(
                "as configurações de Wi-Fi",
                "Wi-Fi settings",
                "la configuración de Wi-Fi",
            ),
            Local::Bluetooth => t(
                "as configurações de Bluetooth",
                "Bluetooth settings",
                "la configuración de Bluetooth",
            ),
            Local::Som => t(
                "as configurações de som",
                "sound settings",
                "la configuración de sonido",
            ),
            Local::Tela => t(
                "as configurações de tela",
                "display settings",
                "la configuración de pantalla",
            ),
            Local::Atualizacoes => t(
                "as atualizações do sistema",
                "system updates",
                "las actualizaciones del sistema",
            ),
            Local::Energia => t(
                "as configurações de energia",
                "power settings",
                "la configuración de energía",
            ),
            Local::Aplicativos => t(
                "a lista de aplicativos instalados",
                "the list of installed apps",
                "la lista de aplicaciones instaladas",
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModoDoTema {
    Claro,
    Escuro,
}

/// A resposta inteira do modelo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resposta {
    pub acoes: Vec<Acao>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lugar {
    Google,
    Youtube,
    Imagens,
    Mapas,
    Wikipedia,
    Netflix,
    Spotify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComandoMidia {
    TocarPausar,
    Proxima,
    Anterior,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComandoVolume {
    Aumentar,
    Diminuir,
    Mudo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComandoBrilho {
    Aumentar,
    Diminuir,
    Definir,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComandoEnergia {
    Desligar,
    Reiniciar,
    Suspender,
}

/// Os atalhos que a IA pode apertar. Enter não está aqui de propósito: a IA
/// nunca envia nem confirma nada sozinha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Atalho {
    FecharAba,
    NovaAba,
    ReabrirAba,
    ProximaAba,
    AbaAnterior,
    TelaCheia,
    Atualizar,
    Voltar,
    Avancar,
    Copiar,
    Colar,
    Recortar,
    Desfazer,
    Refazer,
    SelecionarTudo,
    Salvar,
    BuscarNaPagina,
    ZoomMais,
    ZoomMenos,
    ZoomNormal,
    MinimizarJanela,
    MaximizarJanela,
    MostrarAreaDeTrabalho,
    AlternarJanela,
    FecharJanela,
    CapturaDeTela,
    RolarParaBaixo,
    RolarParaCima,
    InicioDaPagina,
    FimDaPagina,
}

impl Atalho {
    /// As teclas do atalho neste sistema.
    pub fn teclas(self) -> InputAction {
        if cfg!(target_os = "macos") {
            self.teclas_no_mac()
        } else if cfg!(target_os = "linux") {
            self.teclas_no_linux()
        } else {
            self.teclas_no_windows()
        }
    }

    /// As do Mac, no vocabulário do app: `Ctrl` é o ⌘ e `Meta` é o Control
    /// (ver `Modifier::no_mac`). Só o que é diferente do Windows. Fechar,
    /// minimizar e maximizar a janela e mostrar a mesa têm caminho próprio
    /// (`Real::atalho`); as teclas daqui são a reserva.
    pub fn teclas_no_mac(self) -> InputAction {
        use Modifier::{Ctrl, Meta, Shift};
        let combo = |modifiers: &[Modifier], key: &str| InputAction::KeyCombo {
            modifiers: modifiers.to_vec(),
            key: key.to_string(),
        };
        match self {
            // ⌃⇥ e ⌃⇧⇥.
            Atalho::ProximaAba => combo(&[Meta], "tab"),
            Atalho::AbaAnterior => combo(&[Meta, Shift], "tab"),
            // ⌃⌘F.
            Atalho::TelaCheia | Atalho::MaximizarJanela => combo(&[Meta, Ctrl], "f"),
            Atalho::Atualizar => combo(&[Ctrl], "r"),
            // ⌘← e ⌘→ no navegador (o ⌘[ depende de o teclado ter a tecla).
            Atalho::Voltar => combo(&[Ctrl], "left"),
            Atalho::Avancar => combo(&[Ctrl], "right"),
            Atalho::Refazer => combo(&[Ctrl, Shift], "z"),
            Atalho::MinimizarJanela => combo(&[Ctrl], "m"),
            Atalho::MostrarAreaDeTrabalho => InputAction::KeyPress {
                key: SpecialKey::F11,
            },
            Atalho::AlternarJanela => combo(&[Ctrl], "tab"),
            Atalho::FecharJanela => combo(&[Ctrl], "w"),
            Atalho::CapturaDeTela => combo(&[Ctrl, Shift], "5"),
            // Home e End rolam a página mesmo com o cursor num campo; ⌘↑ e ⌘↓
            // só andariam dentro dele (visto no Safari).
            Atalho::InicioDaPagina => InputAction::KeyPress {
                key: SpecialKey::Home,
            },
            Atalho::FimDaPagina => InputAction::KeyPress {
                key: SpecialKey::End,
            },
            igual => igual.teclas_no_windows(),
        }
    }

    /// Só o que é diferente do Windows: o GNOME minimiza com Super+H, e os
    /// programas de GTK refazem com Ctrl+Shift+Z.
    pub fn teclas_no_linux(self) -> InputAction {
        let combo = |modifiers: &[Modifier], key: &str| InputAction::KeyCombo {
            modifiers: modifiers.to_vec(),
            key: key.to_string(),
        };
        match self {
            Atalho::MinimizarJanela => combo(&[Modifier::Meta], "h"),
            Atalho::Refazer => combo(&[Modifier::Ctrl, Modifier::Shift], "z"),
            igual => igual.teclas_no_windows(),
        }
    }

    pub fn teclas_no_windows(self) -> InputAction {
        use Modifier::{Alt, Ctrl, Meta, Shift};
        let combo = |modifiers: &[Modifier], key: &str| InputAction::KeyCombo {
            modifiers: modifiers.to_vec(),
            key: key.to_string(),
        };
        match self {
            Atalho::FecharAba => combo(&[Ctrl], "w"),
            Atalho::NovaAba => combo(&[Ctrl], "t"),
            Atalho::ReabrirAba => combo(&[Ctrl, Shift], "t"),
            Atalho::ProximaAba => combo(&[Ctrl], "tab"),
            Atalho::AbaAnterior => combo(&[Ctrl, Shift], "tab"),
            Atalho::TelaCheia => InputAction::KeyPress {
                key: SpecialKey::F11,
            },
            Atalho::Atualizar => InputAction::KeyPress {
                key: SpecialKey::F5,
            },
            Atalho::Voltar => combo(&[Alt], "left"),
            Atalho::Avancar => combo(&[Alt], "right"),
            Atalho::Copiar => combo(&[Ctrl], "c"),
            Atalho::Colar => combo(&[Ctrl], "v"),
            Atalho::Recortar => combo(&[Ctrl], "x"),
            Atalho::Desfazer => combo(&[Ctrl], "z"),
            Atalho::Refazer => combo(&[Ctrl], "y"),
            Atalho::SelecionarTudo => combo(&[Ctrl], "a"),
            Atalho::Salvar => combo(&[Ctrl], "s"),
            Atalho::BuscarNaPagina => combo(&[Ctrl], "f"),
            Atalho::ZoomMais => combo(&[Ctrl], "="),
            Atalho::ZoomMenos => combo(&[Ctrl], "-"),
            Atalho::ZoomNormal => combo(&[Ctrl], "0"),
            Atalho::MinimizarJanela => combo(&[Meta], "down"),
            Atalho::MaximizarJanela => combo(&[Meta], "up"),
            Atalho::MostrarAreaDeTrabalho => combo(&[Meta], "d"),
            Atalho::AlternarJanela => combo(&[Alt], "tab"),
            Atalho::FecharJanela => combo(&[Alt], "f4"),
            Atalho::CapturaDeTela => combo(&[Meta, Shift], "s"),
            Atalho::RolarParaBaixo => InputAction::KeyPress {
                key: SpecialKey::PageDown,
            },
            Atalho::RolarParaCima => InputAction::KeyPress {
                key: SpecialKey::PageUp,
            },
            Atalho::InicioDaPagina => combo(&[Ctrl], "home"),
            Atalho::FimDaPagina => combo(&[Ctrl], "end"),
        }
    }

    /// O nome para a pessoa ("fechar a aba").
    pub fn nome(self) -> &'static str {
        match self {
            Atalho::FecharAba => t("fechar a aba", "close tab", "cerrar la pestaña"),
            Atalho::NovaAba => t("nova aba", "new tab", "nueva pestaña"),
            Atalho::ReabrirAba => t("reabrir a aba", "reopen tab", "reabrir la pestaña"),
            Atalho::ProximaAba => t("próxima aba", "next tab", "siguiente pestaña"),
            Atalho::AbaAnterior => t("aba anterior", "previous tab", "pestaña anterior"),
            Atalho::TelaCheia => t("tela cheia", "full screen", "pantalla completa"),
            Atalho::Atualizar => t("atualizar", "refresh", "actualizar"),
            Atalho::Voltar => t("voltar", "back", "atrás"),
            Atalho::Avancar => t("avançar", "forward", "adelante"),
            Atalho::Copiar => t("copiar", "copy", "copiar"),
            Atalho::Colar => t("colar", "paste", "pegar"),
            Atalho::Recortar => t("recortar", "cut", "cortar"),
            Atalho::Desfazer => t("desfazer", "undo", "deshacer"),
            Atalho::Refazer => t("refazer", "redo", "rehacer"),
            Atalho::SelecionarTudo => t("selecionar tudo", "select all", "seleccionar todo"),
            Atalho::Salvar => t("salvar", "save", "guardar"),
            Atalho::BuscarNaPagina => t(
                "buscar na página",
                "find on the page",
                "buscar en la página",
            ),
            Atalho::ZoomMais => t("aumentar o zoom", "zoom in", "acercar"),
            Atalho::ZoomMenos => t("diminuir o zoom", "zoom out", "alejar"),
            Atalho::ZoomNormal => t("zoom normal", "normal zoom", "zoom normal"),
            Atalho::MinimizarJanela => t(
                "minimizar a janela",
                "minimize the window",
                "minimizar la ventana",
            ),
            Atalho::MaximizarJanela => t(
                "maximizar a janela",
                "maximize the window",
                "maximizar la ventana",
            ),
            Atalho::MostrarAreaDeTrabalho => t(
                "mostrar a área de trabalho",
                "show the desktop",
                "mostrar el escritorio",
            ),
            Atalho::AlternarJanela => t("alternar a janela", "switch window", "cambiar de ventana"),
            Atalho::FecharJanela => t("fechar a janela", "close the window", "cerrar la ventana"),
            Atalho::CapturaDeTela => t("captura de tela", "screenshot", "captura de pantalla"),
            Atalho::RolarParaBaixo => t("descer a página", "scroll down", "bajar la página"),
            Atalho::RolarParaCima => t("subir a página", "scroll up", "subir la página"),
            Atalho::InicioDaPagina => t(
                "começo da página",
                "top of the page",
                "principio de la página",
            ),
            Atalho::FimDaPagina => t("fim da página", "bottom of the page", "final de la página"),
        }
    }

    /// Se o atalho pode perder trabalho e por isso o app confirma antes.
    pub fn destrutivo(self) -> bool {
        matches!(self, Atalho::FecharJanela)
    }
}

impl ComandoMidia {
    pub fn tecla(self) -> MediaAction {
        match self {
            ComandoMidia::TocarPausar => MediaAction::PlayPause,
            ComandoMidia::Proxima => MediaAction::Next,
            ComandoMidia::Anterior => MediaAction::Previous,
        }
    }
}

impl ComandoVolume {
    pub fn tecla(self) -> MediaAction {
        match self {
            ComandoVolume::Aumentar => MediaAction::VolumeUp,
            ComandoVolume::Diminuir => MediaAction::VolumeDown,
            ComandoVolume::Mudo => MediaAction::Mute,
        }
    }
}

impl ComandoBrilho {
    /// `(nível, passo)` no formato de `brightness::ajustar`.
    pub fn ajuste(self, valor: u8) -> (Option<u8>, Option<i16>) {
        match self {
            ComandoBrilho::Aumentar => (None, Some(20)),
            ComandoBrilho::Diminuir => (None, Some(-20)),
            ComandoBrilho::Definir => (Some(valor.min(100)), None),
        }
    }
}

impl Acao {
    /// Se esta ação pede confirmação no celular antes de acontecer.
    pub fn destrutiva(&self) -> bool {
        match self {
            Acao::FecharPrograma { .. } | Acao::Energia { .. } => true,
            Acao::Atalho { nome } => nome.destrutivo(),
            _ => false,
        }
    }
}

/// O endereço de busca de cada lugar.
pub fn url_de_pesquisa(onde: Lugar, termos: &str) -> String {
    let q = codificar(termos.trim());
    match onde {
        Lugar::Google => format!("https://www.google.com/search?q={q}"),
        Lugar::Imagens => format!("https://www.google.com/search?tbm=isch&q={q}"),
        Lugar::Youtube => format!("https://www.youtube.com/results?search_query={q}"),
        Lugar::Mapas => format!("https://www.google.com/maps/search/{q}"),
        Lugar::Wikipedia => {
            let idioma = super::idioma::atual().codigo();
            format!("https://{idioma}.wikipedia.org/w/index.php?search={q}")
        }
        Lugar::Netflix => format!("https://www.netflix.com/search?q={q}"),
        Lugar::Spotify => format!("https://open.spotify.com/search/{q}"),
    }
}

/// Codificação de URL (RFC 3986): só o que não é reservado passa como está.
pub fn codificar(texto: &str) -> String {
    let mut saida = String::with_capacity(texto.len() * 3);
    for b in texto.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                saida.push(b as char)
            }
            _ => saida.push_str(&format!("%{b:02X}")),
        }
    }
    saida
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_a_resposta_no_formato_do_esquema() {
        let texto = r#"{"acoes":[{"acao":"pesquisar","onde":"youtube","termos":"lofi"},
            {"acao":"brilho","comando":"definir","valor":50},
            {"acao":"atalho","nome":"fechar_aba"},
            {"acao":"nao_consigo","motivo":"x"}]}"#;
        let r: Resposta = serde_json::from_str(texto).unwrap();
        assert_eq!(
            r.acoes,
            vec![
                Acao::Pesquisar {
                    onde: Lugar::Youtube,
                    termos: "lofi".into()
                },
                Acao::Brilho {
                    comando: ComandoBrilho::Definir,
                    valor: 50
                },
                Acao::Atalho {
                    nome: Atalho::FecharAba
                },
                Acao::NaoConsigo { motivo: "x".into() },
            ]
        );
    }

    #[test]
    fn acao_fora_da_lista_e_recusada() {
        let texto = r#"{"acoes":[{"acao":"apagar_arquivo","caminho":"C:\\"}]}"#;
        assert!(serde_json::from_str::<Resposta>(texto).is_err());
    }

    #[test]
    fn o_esquema_e_as_variantes_batem() {
        // Toda ação e todo atalho do esquema precisam existir aqui, e vice-versa:
        // o esquema é o que o modelo pode dizer, e o enum é o que o agente sabe
        // fazer.
        let esquema: serde_json::Value =
            serde_json::from_str(include_str!("../../assets/voz/esquema.json")).unwrap();
        let opcoes = esquema["properties"]["acoes"]["items"]["oneOf"]
            .as_array()
            .unwrap();
        let mut nomes: Vec<&str> = opcoes
            .iter()
            .map(|o| o["properties"]["acao"]["const"].as_str().unwrap())
            .collect();
        nomes.sort();
        let mut esperados = vec![
            "pesquisar",
            "abrir_site",
            "abrir_programa",
            "fechar_programa",
            "focar_programa",
            "midia",
            "volume",
            "brilho",
            "digitar",
            "atalho",
            "ler_e_clicar",
            "energia",
            "informar",
            "abrir_local",
            "tema",
            "rodar_automacao",
            "escrever_em",
            "criar_automacao",
            "nao_consigo",
            "recusar",
        ];
        esperados.sort();
        assert_eq!(nomes, esperados);

        let atalho = opcoes
            .iter()
            .find(|o| o["properties"]["acao"]["const"] == "atalho")
            .unwrap();
        for nome in atalho["properties"]["nome"]["enum"].as_array().unwrap() {
            let a: Atalho = serde_json::from_value(nome.clone())
                .unwrap_or_else(|_| panic!("atalho do esquema sem variante: {nome}"));
            assert_eq!(serde_json::to_value(a).unwrap(), *nome);
        }
    }

    #[test]
    fn enter_nao_e_atalho() {
        assert!(serde_json::from_str::<Atalho>(r#""enter""#).is_err());
        assert!(serde_json::from_str::<Atalho>(r#""enviar""#).is_err());
    }

    #[test]
    fn todo_atalho_vira_teclas_conhecidas() {
        let esquema: serde_json::Value =
            serde_json::from_str(include_str!("../../assets/voz/esquema.json")).unwrap();
        let opcoes = esquema["properties"]["acoes"]["items"]["oneOf"]
            .as_array()
            .unwrap();
        let atalho = opcoes
            .iter()
            .find(|o| o["properties"]["acao"]["const"] == "atalho")
            .unwrap();
        for nome in atalho["properties"]["nome"]["enum"].as_array().unwrap() {
            let a: Atalho = serde_json::from_value(nome.clone()).unwrap();
            for teclas in [a.teclas_no_windows(), a.teclas_no_mac()] {
                if let InputAction::KeyCombo { key, .. } = teclas {
                    assert!(
                        key.chars().count() == 1 || SpecialKey::from_name(&key).is_some(),
                        "{nome}: tecla {key:?} desconhecida"
                    );
                }
            }
        }
    }

    #[test]
    fn atalhos_do_mac() {
        // Copiar é o mesmo pedido nos dois: o injetor troca Ctrl por ⌘.
        assert_eq!(
            Atalho::Copiar.teclas_no_mac(),
            Atalho::Copiar.teclas_no_windows()
        );
        // Nada de Alt+F4 nem Alt+Tab.
        for a in [Atalho::FecharJanela, Atalho::AlternarJanela, Atalho::Voltar] {
            assert!(!format!("{:?}", a.teclas_no_mac()).contains("Alt"), "{a:?}");
        }
    }

    #[test]
    fn lugares_so_de_formatos_conhecidos() {
        let esquema: serde_json::Value =
            serde_json::from_str(include_str!("../../assets/voz/esquema.json")).unwrap();
        let abrir = esquema["properties"]["acoes"]["items"]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["properties"]["acao"]["const"] == "abrir_local")
            .unwrap();
        for lugar in abrir["properties"]["lugar"]["enum"].as_array().unwrap() {
            let l: Local = serde_json::from_value(lugar.clone()).unwrap();
            let w = l.destino_no_windows();
            assert!(
                w.starts_with("shell:") || w.starts_with("ms-settings:"),
                "{w}"
            );
            let m = l.destino_no_mac();
            assert!(
                m.starts_with("pasta:") || m.starts_with("x-apple.systempreferences:"),
                "{m}"
            );
        }
    }

    #[test]
    fn urls_de_pesquisa() {
        assert_eq!(
            url_de_pesquisa(Lugar::Youtube, "receita de pão"),
            "https://www.youtube.com/results?search_query=receita%20de%20p%C3%A3o"
        );
        assert_eq!(
            url_de_pesquisa(Lugar::Google, "15% de 340 & mais"),
            "https://www.google.com/search?q=15%25%20de%20340%20%26%20mais"
        );
        assert_eq!(
            url_de_pesquisa(Lugar::Mapas, "av paulista"),
            "https://www.google.com/maps/search/av%20paulista"
        );
    }

    #[test]
    fn so_fechar_e_energia_pedem_confirmacao() {
        assert!(Acao::FecharPrograma { nome: "x".into() }.destrutiva());
        assert!(Acao::Energia {
            comando: ComandoEnergia::Desligar
        }
        .destrutiva());
        assert!(Acao::Atalho {
            nome: Atalho::FecharJanela
        }
        .destrutiva());
        assert!(!Acao::Atalho {
            nome: Atalho::FecharAba
        }
        .destrutiva());
        assert!(!Acao::AbrirPrograma { nome: "x".into() }.destrutiva());
    }
}
