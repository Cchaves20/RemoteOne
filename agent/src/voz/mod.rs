//! IA por voz (fase 1): o celular manda o texto falado, um modelo pequeno
//! rodando no próprio computador escolhe as ações, e o agente executa.
//!
//! Desenho em `docs/ia-por-voz.md`. As instruções do modelo, os exemplos, o
//! esquema da resposta, a tabela de sites e as listas das regras fixas ficam em
//! `assets/voz/`, compartilhados com `scripts/ia-voz/comparar.py`, que mede o
//! modelo com exatamente o que vai para o usuário.
//!
//! Nada disso vem na instalação do agente. Na primeira vez que a pessoa usa o
//! microfone, o agente confere o computador ([`compat`]), baixa o llama-server
//! e o modelo ([`arquivos`], [`baixar`]) para `<config>/voz`, e daí em diante
//! sobe o servidor quando há pedido e o derruba depois de alguns minutos
//! parado ([`servidor`]).

pub mod acessibilidade;
pub mod acoes;
pub mod arquivos;
pub mod automacao;
pub mod baixar;
pub mod clicar;
pub mod compat;
pub mod depois;
pub mod executar;
pub mod idioma;
#[cfg(all(test, target_os = "linux"))]
mod no_linux;
#[cfg(all(test, target_os = "macos"))]
mod no_mac;
pub mod regras;
pub mod servidor;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use acoes::Acao;
use compat::Motivo;
use idioma::{frase, t, Idioma};
use servidor::{Caminhos, Servidor};

/// As instruções do modelo, no idioma do pedido.
pub fn instrucoes() -> &'static str {
    t(
        include_str!("../../assets/voz/instrucoes.txt"),
        include_str!("../../assets/voz/instrucoes-en.txt"),
        include_str!("../../assets/voz/instrucoes-es.txt"),
    )
}
/// Exemplos de pedido e resposta, mandados antes do pedido de verdade.
pub fn exemplos() -> &'static str {
    t(
        include_str!("../../assets/voz/exemplos.json"),
        include_str!("../../assets/voz/exemplos-en.json"),
        include_str!("../../assets/voz/exemplos-es.json"),
    )
}
/// O esquema que o llama-server impõe à resposta.
pub const ESQUEMA: &str = include_str!("../../assets/voz/esquema.json");
/// Como o modelo deve escrever a resposta (o formato curto, ver
/// [`esquema_curto`]), acrescentado ao fim das instruções.
pub fn formato_curto() -> &'static str {
    t(
        include_str!("../../assets/voz/formato-curto.txt"),
        include_str!("../../assets/voz/formato-curto-en.txt"),
        include_str!("../../assets/voz/formato-curto-es.txt"),
    )
}

/// Parado este tempo, o servidor é encerrado e a memória volta ao computador.
pub const OCIOSO: Duration = Duration::from_secs(5 * 60);

/// Como a IA está neste computador — o que o app mostra no botão.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "estado", rename_all = "snake_case")]
pub enum Estado {
    /// Não roda aqui. `tentar_de_novo` quando a pessoa pode resolver (espaço).
    Incompativel {
        motivo: Motivo,
        aviso: String,
        tentar_de_novo: bool,
    },
    /// Compatível, ainda não baixada: o primeiro toque no microfone baixa.
    NaoInstalada,
    Baixando {
        feito: u64,
        total: u64,
    },
    Pronta,
    /// O download falhou; o próximo toque tenta de novo, de onde parou.
    Falhou {
        aviso: String,
    },
}

fn aviso_download() -> &'static str {
    t(
        "Não foi possível baixar a IA por voz. Tente de novo mais tarde.",
        "The voice AI could not be downloaded. Try again later.",
        "No se pudo descargar la IA por voz. Inténtalo más tarde.",
    )
}
fn continua() -> &'static str {
    t(
        "O controle remoto continua funcionando normalmente.",
        "Remote control keeps working normally.",
        "El control remoto sigue funcionando con normalidad.",
    )
}

impl Estado {
    /// A linha que o app mostra quando um pedido chega e a IA não está pronta.
    pub fn mensagem(&self) -> String {
        match self {
            Estado::Incompativel { aviso, .. } | Estado::Falhou { aviso } => {
                format!("{aviso} {}", continua())
            }
            Estado::NaoInstalada => t(
                "A IA por voz ainda não foi baixada neste computador.",
                "The voice AI has not been downloaded to this computer yet.",
                "La IA por voz aún no se ha descargado en este equipo.",
            )
            .into(),
            Estado::Baixando { feito, total } => {
                let pct = (feito * 100).checked_div(*total).unwrap_or(0);
                frase!(
                    "Baixando a IA por voz ({pct}%).",
                    "Downloading the voice AI ({pct}%).",
                    "Descargando la IA por voz ({pct}%)."
                )
            }
            Estado::Pronta => String::new(),
        }
    }
}

/// O [`Estado`] como vai ao app, com os idiomas que esta versão entende: o app
/// em inglês só mostra o microfone para um agente que saiba inglês.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EstadoParaOApp {
    #[serde(flatten)]
    pub estado: Estado,
    #[serde(default)]
    pub idiomas: Vec<String>,
}

impl EstadoParaOApp {
    pub fn de(estado: Estado) -> Self {
        EstadoParaOApp {
            estado,
            idiomas: idioma::TODOS.iter().map(|(_, c)| c.to_string()).collect(),
        }
    }
}

/// O download: perguntado a cada vez que o app abre a tela, e por isso numa
/// trava só sua, que ninguém segura por mais que um instante.
struct Global {
    baixando: Option<(u64, u64)>,
    falha: Option<FalhaAoInstalar>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FalhaAoInstalar {
    Download,
    /// Baixou, mas o servidor não roda: no Linux, falta uma biblioteca que as
    /// outras distribuições trazem.
    Bibliotecas,
}

/// O modelo carregado. Fica com uma trava separada da do [`Global`] porque é
/// segurada por muito tempo: subir o modelo leva de 5 a 40 s, e cada pedido
/// segura enquanto o modelo responde. Quando era uma trava só, a pergunta
/// "como está a IA?" esperava o modelo subir, o servidor desistia em 10 s, e
/// o app escondia o botão justamente enquanto a IA se preparava.
struct Carga {
    servidor: Option<Servidor>,
    vigia: bool,
    /// O idioma do começo fixo que está na vaga do servidor.
    idioma: Idioma,
    /// Onde o modelo está rodando (`None` = processador).
    dispositivo: Option<String>,
}

static GLOBAL: Mutex<Global> = Mutex::new(Global {
    baixando: None,
    falha: None,
});

fn global() -> std::sync::MutexGuard<'static, Global> {
    GLOBAL.lock().unwrap_or_else(|e| e.into_inner())
}

static CARGA: Mutex<Carga> = Mutex::new(Carga {
    servidor: None,
    vigia: false,
    idioma: Idioma::Pt,
    dispositivo: None,
});

fn carga() -> std::sync::MutexGuard<'static, Carga> {
    CARGA.lock().unwrap_or_else(|e| e.into_inner())
}

/// A pasta da IA.
pub fn pasta() -> PathBuf {
    crate::config_dir().join("voz")
}

fn instalada_em(pasta: &Path) -> bool {
    let c = Caminhos::em(pasta);
    c.exe.exists()
        && c.modelo.exists()
        && std::fs::read_to_string(pasta.join("versao"))
            .is_ok_and(|v| v.trim() == arquivos::versao())
}

/// O estado atual, medindo o computador (barato: memória, disco e CPU).
pub fn estado() -> Estado {
    let pasta = pasta();
    let instalada = instalada_em(&pasta);
    if let Some(motivo) = compat::avaliar(compat::medir(&pasta, instalada)) {
        return Estado::Incompativel {
            motivo,
            aviso: motivo.aviso().to_string(),
            tentar_de_novo: motivo.resolvivel(),
        };
    }
    let g = global();
    if let Some((feito, total)) = g.baixando {
        return Estado::Baixando { feito, total };
    }
    if instalada {
        return Estado::Pronta;
    }
    if let Some(falha) = g.falha {
        return Estado::Falhou {
            aviso: match falha {
                FalhaAoInstalar::Download => aviso_download(),
                FalhaAoInstalar::Bibliotecas => t(
                    "Faltam bibliotecas neste Linux para a IA por voz. \
                     Instale os pacotes libgomp1 e libssl3 e tente de novo.",
                    "This Linux is missing libraries for the voice AI. \
                     Install the packages libgomp1 and libssl3 and try again.",
                    "Faltan bibliotecas en este Linux para la IA por voz. \
                     Instala los paquetes libgomp1 y libssl3 e inténtalo de nuevo.",
                ),
            }
            .to_string(),
        };
    }
    Estado::NaoInstalada
}

/// Começa o download em segundo plano, se compatível e ainda não baixada.
/// Devolve o estado logo depois de pedir.
pub fn ativar() -> Estado {
    match estado() {
        Estado::NaoInstalada | Estado::Falhou { .. } => {}
        outro => return outro,
    }
    {
        let mut g = global();
        if g.baixando.is_some() {
            drop(g);
            return estado();
        }
        g.baixando = Some((0, arquivos::SERVIDOR.tamanho + arquivos::MODELO.tamanho));
        g.falha = None;
    }
    std::thread::spawn(|| {
        let resultado = instalar(&pasta());
        let mut g = global();
        g.baixando = None;
        match resultado {
            Ok(()) => crate::diario("IA por voz: instalada"),
            Err(e) => {
                crate::diario(&format!("IA por voz: não instalei: {e}"));
                g.falha = Some(if e == SEM_BIBLIOTECAS {
                    FalhaAoInstalar::Bibliotecas
                } else {
                    FalhaAoInstalar::Download
                });
            }
        }
    });
    estado()
}

const SEM_BIBLIOTECAS: &str = "o llama-server não abre neste Linux";

/// Baixa o servidor e o modelo para `pasta` e marca a versão.
fn instalar(pasta: &Path) -> Result<(), String> {
    std::fs::create_dir_all(pasta).map_err(|e| format!("não criei {}: {e}", pasta.display()))?;
    let _ = std::fs::remove_file(pasta.join("versao"));
    let servidor_total = arquivos::SERVIDOR.tamanho;
    let total = servidor_total + arquivos::MODELO.tamanho;
    let marcar = |feito: u64| global().baixando = Some((feito, total));

    let c = Caminhos::em(pasta);
    let zip = pasta.join("servidor.zip");
    baixar::baixar(arquivos::SERVIDOR, &zip, &baixar::conectar, &mut |f, _| {
        marcar(f)
    })?;
    let com_pasta = arquivos::SERVIDOR.url.ends_with(".tar.gz");
    abrir_pacote(&zip, &pasta.join("servidor"), com_pasta)?;
    let _ = std::fs::remove_file(&zip);
    if !c.exe.exists() {
        return Err("o pacote do llama-server veio sem o executável".into());
    }
    // Antes de baixar o modelo (2,5 GB): se o servidor não abre aqui, não
    // adianta.
    if cfg!(target_os = "linux")
        && !std::process::Command::new(&c.exe)
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    {
        return Err(SEM_BIBLIOTECAS.into());
    }

    baixar::baixar(
        arquivos::MODELO,
        &c.modelo,
        &baixar::conectar,
        &mut |f, _| marcar(servidor_total + f),
    )?;
    std::fs::write(pasta.join("versao"), arquivos::versao())
        .map_err(|e| format!("não marquei a versão: {e}"))
}

/// Abre o pacote com o `tar` do próprio sistema (Windows 10 em diante, Mac),
/// numa pasta temporária que só vira a definitiva quando deu certo.
///
/// `com_pasta`: tudo no pacote está dentro de uma pasta com o nome da versão
/// (é assim o `.tar.gz` do Mac), que sai do caminho.
fn abrir_pacote(zip: &Path, destino: &Path, com_pasta: bool) -> Result<(), String> {
    let temporaria = destino.with_extension("novo");
    let _ = std::fs::remove_dir_all(&temporaria);
    std::fs::create_dir_all(&temporaria).map_err(|e| format!("não criei a pasta: {e}"))?;
    let tar = if cfg!(windows) {
        std::env::var_os("SystemRoot")
            .map(|r| PathBuf::from(r).join("System32").join("tar.exe"))
            .unwrap_or_else(|| PathBuf::from("tar.exe"))
    } else {
        PathBuf::from("tar")
    };
    let mut comando = std::process::Command::new(tar);
    comando.arg("-xf").arg(zip).arg("-C").arg(&temporaria);
    if com_pasta {
        comando.args(["--strip-components", "1"]);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        comando.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let saida = comando
        .output()
        .map_err(|e| format!("não abri o zip: {e}"))?;
    if !saida.status.success() {
        let _ = std::fs::remove_dir_all(&temporaria);
        return Err(format!(
            "não abri o zip: {}",
            String::from_utf8_lossy(&saida.stderr).trim()
        ));
    }
    let _ = std::fs::remove_dir_all(destino);
    std::fs::rename(&temporaria, destino).map_err(|e| format!("não pus o servidor no lugar: {e}"))
}

/// Por que um pedido não chegou a ser respondido pelo modelo.
#[derive(Debug, Clone, PartialEq)]
pub enum Falha {
    /// A IA não está pronta (estado para o app mostrar).
    NaoPronta(Estado),
    /// O servidor ou o modelo falharam.
    Modelo(String),
}

/// O corpo do pedido ao llama-server, igual ao do `comparar.py`.
pub fn corpo_do_pedido(frase: &str) -> String {
    let exemplos: Vec<serde_json::Value> = serde_json::from_str(exemplos()).expect("exemplos.json");
    let instrucoes = format!(
        "{}\n\n{}",
        instrucoes().trim_end(),
        formato_curto().trim_end()
    );
    let mut mensagens = vec![serde_json::json!({"role": "system", "content": instrucoes})];
    for e in exemplos {
        mensagens.push(serde_json::json!({"role": "user", "content": e["pedido"]}));
        mensagens.push(serde_json::json!({
            "role": "assistant",
            "content": para_curto(&e["acoes"]).to_string(),
        }));
    }
    mensagens.push(serde_json::json!({"role": "user", "content": frase}));
    serde_json::json!({
        "messages": mensagens,
        "temperature": 0,
        "max_tokens": 200,
        "response_format": {"type": "json_schema", "json_schema": {"name": "acoes", "schema": esquema_curto()}},
        "chat_template_kwargs": {"enable_thinking": false},
        "cache_prompt": true,
    })
    .to_string()
}

// ------------------------------------------------------------ formato curto
//
// O modelo responde `[["pesquisar","youtube","lofi"],["volume","aumentar"]]`
// em vez de `{"acoes":[{"acao":"pesquisar","onde":"youtube",...}]}`: a ação e os
// argumentos na ordem das instruções, sem o "motivo" do aviso e da recusa (a
// mensagem é o agente quem escreve). Metade dos tokens a gerar — o que mais
// pesa no processador. No Dell o acerto nas frases de validação ficou igual
// (94%). O esquema longo (`esquema.json`) continua sendo a fonte: o curto é
// derivado dele, igual ao `comparar.py`.

fn opcoes() -> Vec<serde_json::Value> {
    let esquema: serde_json::Value = serde_json::from_str(ESQUEMA).expect("esquema.json");
    esquema["properties"]["acoes"]["items"]["oneOf"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Os argumentos de uma ação, na ordem: a de `required`, que é uma lista (o
/// mapa de propriedades do serde_json vem em ordem alfabética).
fn campos(opcao: &serde_json::Value) -> Vec<String> {
    opcao["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c.as_str())
        .filter(|c| !matches!(*c, "acao" | "motivo"))
        .map(str::to_string)
        .collect()
}

fn nome(opcao: &serde_json::Value) -> &str {
    opcao["properties"]["acao"]["const"]
        .as_str()
        .unwrap_or_default()
}

/// O esquema curto, derivado de `esquema.json`.
pub fn esquema_curto() -> serde_json::Value {
    let curta = |o: &serde_json::Value| {
        let campos = campos(o);
        let mut prefixo = vec![serde_json::json!({"const": nome(o)})];
        prefixo.extend(campos.iter().map(|c| o["properties"][c].clone()));
        // Tamanho fixo por mínimo e máximo: o llama-server não aceita
        // "items": false.
        serde_json::json!({
            "type": "array",
            "prefixItems": prefixo,
            "minItems": 1 + campos.len(),
            "maxItems": 1 + campos.len(),
        })
    };
    let (criar, comuns): (Vec<_>, Vec<_>) = opcoes()
        .into_iter()
        .partition(|o| nome(o) == "criar_automacao");
    let comum = serde_json::json!({"$ref": "#/$defs/acao"});
    // Criar uma automação só existe no começo e com pelo menos uma ação
    // depois: solto, o modelo dava o nome ("fechar o Teams na sexta") e
    // esquecia o que ela faz. Um tamanho fixo por alternativa, que é o que o
    // llama-server entende.
    let mut formas = vec![serde_json::json!({
        "type": "array", "minItems": 1, "maxItems": 5, "items": comum.clone(),
    })];
    for c in &criar {
        for quantas in 1..=4 {
            let mut itens = vec![curta(c)];
            itens.extend(std::iter::repeat_n(comum.clone(), quantas));
            formas.push(serde_json::json!({
                "type": "array", "prefixItems": itens,
                "minItems": 1 + quantas, "maxItems": 1 + quantas,
            }));
        }
    }
    serde_json::json!({
        "$defs": {"acao": {"oneOf": comuns.iter().map(curta).collect::<Vec<_>>()}},
        "oneOf": formas,
    })
}

/// Ações no formato longo (dos exemplos) → curto.
fn para_curto(acoes: &serde_json::Value) -> serde_json::Value {
    let opcoes = opcoes();
    let lista = acoes.as_array().cloned().unwrap_or_default();
    serde_json::Value::Array(
        lista
            .iter()
            .map(|a| {
                let n = a["acao"].as_str().unwrap_or_default();
                let mut item = vec![serde_json::json!(n)];
                if let Some(o) = opcoes.iter().find(|o| nome(o) == n) {
                    item.extend(campos(o).iter().map(|c| a[c].clone()));
                }
                serde_json::Value::Array(item)
            })
            .collect(),
    )
}

/// A resposta curta → ações.
pub fn de_curto(texto: &str) -> Result<Vec<Acao>, String> {
    let lista: Vec<Vec<serde_json::Value>> =
        serde_json::from_str(texto).map_err(|e| format!("ações ilegíveis ({e}): {texto}"))?;
    let opcoes = opcoes();
    let mut acoes = Vec::with_capacity(lista.len());
    for item in lista {
        let n = item
            .first()
            .and_then(|v| v.as_str())
            .ok_or("ação sem nome")?;
        let o = opcoes
            .iter()
            .find(|o| nome(o) == n)
            .ok_or_else(|| format!("ação desconhecida: {n}"))?;
        let mut objeto = serde_json::Map::new();
        objeto.insert("acao".into(), serde_json::json!(n));
        for (c, v) in campos(o).into_iter().zip(item.into_iter().skip(1)) {
            objeto.insert(c, v);
        }
        if o["properties"].get("motivo").is_some() {
            objeto.insert("motivo".into(), serde_json::json!(""));
        }
        acoes.push(
            serde_json::from_value(serde_json::Value::Object(objeto))
                .map_err(|e| format!("ação ilegível ({e}): {texto}"))?,
        );
    }
    Ok(acoes)
}

/// As ações da resposta do llama-server (o JSON do chat, com as ações no
/// formato curto dentro de `content`).
pub fn ler_resposta(texto: &str) -> Result<Vec<Acao>, String> {
    let chat: serde_json::Value =
        serde_json::from_str(texto).map_err(|e| format!("resposta ilegível: {e}"))?;
    let conteudo = chat["choices"][0]["message"]["content"]
        .as_str()
        .ok_or("resposta sem conteúdo")?;
    let acoes = de_curto(conteudo)?;
    if acoes.is_empty() {
        return Err("o modelo não pediu nada".into());
    }
    Ok(acoes)
}

/// O pedido de desempate do clique: o que a pessoa pediu e os candidatos
/// numerados; a resposta é o número de um deles, ou 0.
///
/// Curto de propósito (sem exemplos): é processado inteiro a cada vez, e no
/// processador cada token de entrada custa ~20 ms.
pub fn corpo_do_desempate(alvo: &str, nomes: &[String]) -> String {
    let lista: Vec<String> = nomes
        .iter()
        .enumerate()
        .map(|(i, n)| format!("{}. {}", i + 1, n.chars().take(120).collect::<String>()))
        .collect();
    serde_json::json!({
        "messages": [
            {"role": "system", "content": t(
                "A pessoa pediu para clicar num item da tela. Escolha na lista o item que ela quis \
                 dizer e responda o número dele. Responda 0 se nenhum corresponder com clareza.",
                "The person asked to click an item on the screen. Choose from the list the item \
                 they meant and answer its number. Answer 0 if none clearly matches.",
                "La persona pidió hacer clic en un elemento de la pantalla. Elige en la lista el \
                 elemento que quiso decir y responde su número. Responde 0 si ninguno corresponde \
                 con claridad.",
            )},
            {"role": "user", "content": format!("Pedido: {alvo}\nItens:\n{}", lista.join("\n"))},
        ],
        "temperature": 0,
        "max_tokens": 20,
        "response_format": {"type": "json_schema", "json_schema": {"name": "item", "schema": {
            "type": "object",
            "properties": {"item": {"type": "integer", "minimum": 0, "maximum": nomes.len()}},
            "required": ["item"],
        }}},
        "chat_template_kwargs": {"enable_thinking": false},
    })
    .to_string()
}

/// O número que o modelo escolheu no desempate (0 = nenhum).
pub fn ler_numero(texto: &str) -> Option<usize> {
    let chat: serde_json::Value = serde_json::from_str(texto).ok()?;
    let conteudo = chat["choices"][0]["message"]["content"].as_str()?;
    let v: serde_json::Value = serde_json::from_str(conteudo).ok()?;
    v["item"].as_u64().map(|n| n as usize)
}

/// Pergunta ao modelo qual dos `nomes` é o item que a pessoa pediu. `None`
/// quando nenhum serve (ou o modelo não respondeu): aí, o aviso.
pub fn desempatar(alvo: &str, nomes: &[String]) -> Option<usize> {
    if nomes.is_empty() {
        return None;
    }
    let corpo = corpo_do_desempate(alvo, nomes);
    let resposta = {
        let mut g = carga();
        garantir_servidor(&mut g).ok()?;
        let s = g.servidor.as_mut()?;
        let r = s.conversar(&corpo);
        // O desempate ocupou a vaga onde ficava o começo fixo do pedido: sem
        // devolvê-lo, o próximo pedido o processaria de novo (30 s no
        // processador). Restaurar do disco leva ~0,2 s.
        if let Some(p) = s.prefixo.clone() {
            if let Err(e) = s.vaga("restore", &p) {
                crate::diario(&format!("IA por voz: não devolvi o começo do pedido: {e}"));
                s.prefixo = None;
            }
        }
        r.ok()?
    };
    crate::diario(&format!(
        "IA por voz: desempate entre {} itens ({})",
        nomes.len(),
        tempos(&resposta)
    ));
    let n = ler_numero(&resposta)?;
    (1..=nomes.len()).contains(&n).then(|| n - 1)
}

/// O que o llama-server mediu num pedido (`timings`), numa linha para o
/// diário: quanto do começo veio pronto, quanto foi processado e em quanto
/// tempo.
pub fn tempos(resposta: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(resposta).unwrap_or_default();
    let t = &v["timings"];
    let n = |k: &str| t[k].as_f64().unwrap_or(0.0);
    format!(
        "{:.0} tokens prontos, {:.0} processados em {:.1} s, {:.0} gerados em {:.1} s",
        n("cache_n"),
        n("prompt_n"),
        n("prompt_ms") / 1000.0,
        n("predicted_n"),
        n("predicted_ms") / 1000.0
    )
}

/// O arquivo do começo fixo já processado: muda quando as instruções, os
/// exemplos, o esquema ou o modelo mudam.
fn arquivo_do_prefixo(dispositivo: Option<&str>) -> String {
    format!(
        "{}{}.bin",
        comeco_do_arquivo_do_prefixo(),
        // Processado na placa ou no processador: um arquivo para cada, porque
        // a placa (e a escolha) pode mudar entre um início e outro.
        dispositivo.unwrap_or("processador").to_lowercase()
    )
}

/// `prefixo-<resumo das instruções e do modelo>-`: o que é comum aos arquivos
/// da versão atual, com placa ou sem.
///
/// Um por idioma: o começo do pedido em inglês é outro texto.
fn comeco_do_arquivo_do_prefixo() -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(corpo_do_pedido("").as_bytes());
    h.update(arquivos::versao().as_bytes());
    let resumo: String = h
        .finalize()
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("prefixo-{resumo}-")
}

/// Deixa o começo fixo do pedido (instruções e exemplos, ~1.500 tokens) já
/// processado na vaga do servidor. Processar isso leva dezenas de segundos num
/// processador comum; restaurar do disco leva um. Por isso: na primeira vez
/// processa e salva; nas outras, restaura.
fn aquecer(s: &mut Servidor, c: &Caminhos, dispositivo: Option<&str>) {
    let arquivo = arquivo_do_prefixo(dispositivo);
    if c.cache.join(&arquivo).exists() {
        match s.vaga("restore", &arquivo) {
            Ok(t) => {
                crate::diario(&format!(
                    "IA por voz: começo do pedido restaurado em {:.1} s",
                    t.as_secs_f32()
                ));
                s.prefixo = Some(arquivo);
                return;
            }
            Err(e) => {
                crate::diario(&format!(
                    "IA por voz: não restaurei o começo do pedido: {e}"
                ));
                let _ = std::fs::remove_file(c.cache.join(&arquivo));
            }
        }
    }
    let inicio = Instant::now();
    match s.conversar_ate(&corpo_do_pedido("pausa"), servidor::PRIMEIRA_VEZ) {
        Ok(r) => crate::diario(&format!(
            "IA por voz: começo do pedido processado em {:.1} s ({})",
            inicio.elapsed().as_secs_f32(),
            tempos(&r)
        )),
        Err(e) => {
            crate::diario(&format!("IA por voz: não aqueci o modelo: {e}"));
            return;
        }
    }
    match s.vaga("save", &arquivo) {
        Ok(t) => {
            crate::diario(&format!(
                "IA por voz: começo do pedido salvo em {:.1} s",
                t.as_secs_f32()
            ));
            s.prefixo = Some(arquivo.clone());
        }
        Err(e) => crate::diario(&format!("IA por voz: não salvei o começo do pedido: {e}")),
    }
    // Os de versões anteriores das instruções não servem mais (o da placa e o
    // do processador da versão atual ficam, em cada idioma).
    let deste = idioma::atual();
    let atuais = idioma::TODOS.map(|(i, _)| {
        idioma::usar(i);
        comeco_do_arquivo_do_prefixo()
    });
    idioma::usar(deste);
    if let Ok(lista) = std::fs::read_dir(&c.cache) {
        for e in lista.flatten() {
            let nome = e.file_name().to_string_lossy().into_owned();
            if nome.starts_with("prefixo-") && !atuais.iter().any(|a| nome.starts_with(a)) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// Sobe o servidor (e aquece) se ele não estiver de pé.
fn garantir_servidor(g: &mut Carga) -> Result<(), String> {
    if g.servidor.as_mut().is_some_and(Servidor::vivo) {
        // O idioma mudou desde o último pedido: a vaga tem o começo do outro,
        // e sem trocá-lo este pedido o processaria inteiro (dezenas de
        // segundos no processador).
        if g.idioma != idioma::atual() {
            let s = g.servidor.as_mut().expect("acabou de responder");
            let placa = g.dispositivo.clone();
            aquecer(s, &Caminhos::em(&pasta()), placa.as_deref());
            g.idioma = idioma::atual();
        }
        return Ok(());
    }
    g.servidor = None;
    let c = Caminhos::em(&pasta());
    let inicio = Instant::now();
    // `DESKSIDE_VOZ_PROCESSADOR=1` força o processador: é como se mede, numa
    // máquina com placa, o que sente quem não tem. No Windows ARM64 o servidor
    // fixado é só de processador (ver `arquivos::SERVIDOR`): nem pergunta.
    let dispositivo = if cfg!(all(windows, target_arch = "aarch64"))
        || std::env::var_os("DESKSIDE_VOZ_PROCESSADOR").is_some()
    {
        None
    } else {
        servidor::dispositivo(&c.exe)
    };
    let mut s = match Servidor::iniciar(&c, dispositivo.as_deref()) {
        Ok(s) => s,
        // A placa não deu (driver, memória): o processador sempre dá.
        Err(e) if dispositivo.is_some() => {
            crate::diario(&format!(
                "IA por voz: a placa de vídeo falhou ({e}); usando o processador"
            ));
            return iniciar_no_processador(g, &c);
        }
        Err(e) => return Err(e),
    };
    crate::diario(&format!(
        "IA por voz: modelo carregado em {:.1} s, {}",
        inicio.elapsed().as_secs_f32(),
        match &dispositivo {
            Some(d) => format!("na placa de vídeo ({d})"),
            None => "no processador".into(),
        }
    ));
    aquecer(&mut s, &c, dispositivo.as_deref());
    g.servidor = Some(s);
    g.idioma = idioma::atual();
    g.dispositivo = dispositivo;
    if !g.vigia {
        g.vigia = true;
        std::thread::spawn(vigiar);
    }
    Ok(())
}

fn iniciar_no_processador(g: &mut Carga, c: &Caminhos) -> Result<(), String> {
    let inicio = Instant::now();
    let mut s = Servidor::iniciar(c, None)?;
    crate::diario(&format!(
        "IA por voz: modelo carregado em {:.1} s, no processador",
        inicio.elapsed().as_secs_f32()
    ));
    aquecer(&mut s, c, None);
    g.servidor = Some(s);
    g.idioma = idioma::atual();
    g.dispositivo = None;
    if !g.vigia {
        g.vigia = true;
        std::thread::spawn(vigiar);
    }
    Ok(())
}

/// Carrega o modelo em segundo plano, se a IA estiver pronta: o app pede
/// isto ao abrir a tela de controle, para o primeiro pedido não esperar.
pub fn preparar(idioma: Idioma) {
    if estado() != Estado::Pronta {
        return;
    }
    std::thread::spawn(move || {
        idioma::usar(idioma);
        #[cfg(target_os = "macos")]
        acessibilidade::acordar_a_frente();
        #[cfg(target_os = "linux")]
        acessibilidade::ligar();
        // A lista de programas instalados leva uns 3 s (menu Iniciar e
        // PowerShell): carregada já, o "abre o Spotify" não espera por ela.
        let programas = std::thread::spawn(executar::instalados_em_cache);
        let mut g = carga();
        if let Err(e) = garantir_servidor(&mut g) {
            crate::diario(&format!("IA por voz: não preparei o modelo: {e}"));
        }
        let _ = programas.join();
    });
}

/// Pergunta ao modelo e aplica as regras fixas. Bloqueia: chamar fora do laço.
///
/// `programa` diz se um nome é de um programa instalado (ver
/// [`regras::aplicar`]).
pub fn interpretar(
    frase: &str,
    programa: impl Fn(&str) -> Option<String>,
) -> Result<Vec<Acao>, Falha> {
    let estado = estado();
    if estado != Estado::Pronta {
        return Err(Falha::NaoPronta(estado));
    }
    // "Amanhã às oito abre o Chrome": o dia e a hora saem da frase, e o modelo
    // só entende o resto. O que envolve dinheiro segue inteiro, para a trava.
    if !regras::financeiro(frase) {
        match crate::agenda::agora_local().and_then(|agora| depois::separar(frase, agora)) {
            Some(depois::Leitura::JaPassou) => {
                return Ok(vec![Acao::NaoConsigo {
                    motivo: regras::JA_PASSOU.into(),
                }])
            }
            Some(depois::Leitura::Quando(d)) => {
                let acoes = regras::aplicar(&d.resto, perguntar(&d.resto)?, &programa);
                if let Some(acoes) = d.marcar(acoes) {
                    return Ok(acoes);
                }
            }
            None => {}
        }
    }
    Ok(regras::aplicar(frase, perguntar(frase)?, programa))
}

/// O que o modelo responde, sem as regras.
fn perguntar(frase: &str) -> Result<Vec<Acao>, Falha> {
    let resposta = {
        let mut g = carga();
        garantir_servidor(&mut g).map_err(Falha::Modelo)?;
        let servidor = g.servidor.as_mut().expect("acabou de subir");
        servidor
            .conversar(&corpo_do_pedido(frase))
            .map_err(Falha::Modelo)?
    };
    crate::diario(&format!("IA por voz: pedido ({})", tempos(&resposta)));
    ler_resposta(&resposta).map_err(Falha::Modelo)
}

/// A resposta a um pedido de voz.
#[derive(Debug, Clone, PartialEq)]
pub struct Resultado {
    pub desfecho: executar::Desfecho,
    pub mensagem: String,
    /// Quando o desfecho é `Confirmar`: o código que o app manda de volta para
    /// executar exatamente o que foi mostrado.
    pub confirmacao: Option<String>,
    /// Quando a IA não estava pronta.
    pub voz: Option<Estado>,
    /// Quando o desfecho é `Automacao`: a automação montada, para o app
    /// mostrar e, com o sim da pessoa, salvar na conta.
    pub automacao: Option<automacao::Proposta>,
}

/// Planos à espera de confirmação: (código, quando, ações).
static A_CONFIRMAR: Mutex<Vec<(String, Instant, Vec<Acao>)>> = Mutex::new(Vec::new());
/// Quanto tempo uma confirmação vale.
const CONFIRMAR_EM: Duration = Duration::from_secs(120);

fn guardar_para_confirmar(acoes: Vec<Acao>) -> String {
    let codigo = uuid::Uuid::new_v4().simple().to_string();
    let mut lista = A_CONFIRMAR.lock().unwrap_or_else(|e| e.into_inner());
    lista.retain(|(_, quando, _)| quando.elapsed() < CONFIRMAR_EM);
    lista.push((codigo.clone(), Instant::now(), acoes));
    if lista.len() > 5 {
        lista.remove(0);
    }
    codigo
}

fn tirar_para_executar(codigo: &str) -> Option<Vec<Acao>> {
    let mut lista = A_CONFIRMAR.lock().unwrap_or_else(|e| e.into_inner());
    let i = lista
        .iter()
        .position(|(c, quando, _)| c == codigo && quando.elapsed() < CONFIRMAR_EM)?;
    Some(lista.remove(i).2)
}

/// O que o app mandou num pedido de voz.
#[derive(Debug, Clone, Default)]
pub struct Pedido {
    /// O que a pessoa falou.
    pub texto: String,
    /// O código de um plano mostrado antes, para executá-lo.
    pub confirmar: Option<String>,
    /// Escrever `texto` como está, sem o modelo.
    pub ditado: bool,
    pub idioma: Idioma,
    /// O app sabe mostrar e salvar uma automação proposta (os antigos não).
    pub cria_automacao: bool,
    /// E uma que roda uma vez só, num dia marcado.
    pub agenda_uma_vez: bool,
}

/// Atende um pedido do celular. Bloqueia (modelo e ações): chamar fora do
/// laço.
pub fn atender(pedido: &Pedido, pc: &mut dyn executar::Computador) -> Resultado {
    idioma::usar(pedido.idioma);
    let texto = pedido.texto.as_str();
    let simples = |desfecho, mensagem: &str| Resultado {
        desfecho,
        mensagem: mensagem.to_string(),
        confirmacao: None,
        voz: None,
        automacao: None,
    };
    let nao_ouvi = || {
        simples(
            executar::Desfecho::Erro,
            t(
                "Não ouvi nada. Fale de novo.",
                "I didn't hear anything. Speak again.",
                "No oí nada. Habla de nuevo.",
            ),
        )
    };
    if let Some(codigo) = pedido.confirmar.as_deref() {
        return match tirar_para_executar(codigo) {
            Some(acoes) => {
                let r = executar::executar(&acoes, true, pc);
                simples(r.desfecho, &r.mensagem)
            }
            None => simples(
                executar::Desfecho::Erro,
                t(
                    "O pedido expirou. Fale de novo.",
                    "The request expired. Speak again.",
                    "El pedido caducó. Habla de nuevo.",
                ),
            ),
        };
    }
    // Modo ditado: o texto vai como está, sem o modelo (mais rápido, e o
    // que a pessoa dita não vira comando). Só o espaço do começo fica, para
    // a frase não grudar na anterior.
    if pedido.ditado {
        if texto.trim().is_empty() {
            return nao_ouvi();
        }
        if regras::parece_cartao(texto) {
            return simples(executar::Desfecho::Recusado, executar::aviso_financeiro());
        }
        let r = executar::executar(
            &[Acao::Digitar {
                texto: regras::email_falado(texto.trim_end()),
            }],
            false,
            pc,
        );
        crate::diario(&format!("IA por voz: ditado → {:?}", r.desfecho));
        return simples(r.desfecho, &r.mensagem);
    }
    let texto = texto.trim();
    if texto.is_empty() {
        return nao_ouvi();
    }
    let instalados = std::cell::RefCell::new(None::<Vec<crate::apps::AppInfo>>);
    let programa = |nome: &str| {
        let mut cache = instalados.borrow_mut();
        let lista = cache.get_or_insert_with(executar::instalados_em_cache);
        executar::procurar(nome, lista).map(|a| a.name.clone())
    };
    match interpretar(texto, programa) {
        Err(Falha::NaoPronta(estado)) => Resultado {
            desfecho: executar::Desfecho::NaoPronta,
            mensagem: estado.mensagem(),
            confirmacao: None,
            voz: Some(estado),
            automacao: None,
        },
        Err(Falha::Modelo(e)) => {
            crate::diario(&format!("IA por voz: o modelo falhou: {e}"));
            simples(
                executar::Desfecho::Erro,
                t(
                    "A IA por voz não conseguiu responder agora. Tente de novo.",
                    "The voice AI could not answer now. Try again.",
                    "La IA por voz no pudo responder ahora. Inténtalo de nuevo.",
                ),
            )
        }
        Ok(acoes) if matches!(acoes[..], [Acao::CriarAutomacao { .. }, ..]) => {
            let uma_vez = matches!(&acoes[0], Acao::CriarAutomacao { dias, .. }
                if automacao::e_data(dias));
            let proposta = if uma_vez && !pedido.agenda_uma_vez {
                Err(t(
                    "Atualize o app do celular para marcar algo para uma vez só.",
                    "Update the phone app to schedule something for just one time.",
                    "Actualiza la app del móvil para programar algo para una sola vez.",
                )
                .to_string())
            } else if pedido.cria_automacao {
                automacao::montar(&acoes, pc)
            } else {
                Err(t(
                    "Atualize o app do celular para criar automações por voz.",
                    "Update the phone app to create automations by voice.",
                    "Actualiza la app del móvil para crear automatizaciones por voz.",
                )
                .to_string())
            };
            crate::diario(&format!(
                "IA por voz: criar automação com {} ações → {}",
                acoes.len() - 1,
                if proposta.is_ok() {
                    "proposta"
                } else {
                    "não deu"
                }
            ));
            match proposta {
                Ok(p) => Resultado {
                    desfecho: executar::Desfecho::Automacao,
                    mensagem: p.mensagem.clone(),
                    confirmacao: None,
                    voz: None,
                    automacao: Some(p),
                },
                Err(aviso) => simples(executar::Desfecho::Aviso, &aviso),
            }
        }
        Ok(acoes) => {
            let r = executar::executar(&acoes, false, pc);
            // Só os nomes das ações e como terminou: o que a pessoa falou e
            // o que estava na tela não vão para o diário.
            let nomes: Vec<String> = acoes
                .iter()
                .map(|a| {
                    serde_json::to_value(a)
                        .ok()
                        .and_then(|v| v["acao"].as_str().map(str::to_string))
                        .unwrap_or_default()
                })
                .collect();
            crate::diario(&format!(
                "IA por voz: ações [{}] → {:?}",
                nomes.join(", "),
                r.desfecho
            ));
            let confirmacao = (r.desfecho == executar::Desfecho::Confirmar)
                .then(|| guardar_para_confirmar(acoes));
            Resultado {
                desfecho: r.desfecho,
                mensagem: r.mensagem,
                confirmacao,
                voz: None,
                automacao: None,
            }
        }
    }
}

/// `deskside-agent voz --ler`: mostra o que o clique por voz enxerga na
/// janela da frente — para conferir, num site, se o item que se quer está na
/// lista e com que nome. Só no terminal de quem roda; nada sai do computador.
fn ler_pela_linha_de_comando(alvo: Option<&str>) -> i32 {
    println!(
        "Em 10 segundos, leio a janela que estiver na frente. Troque para ela \
         (no navegador, com a aba certa aberta)."
    );
    std::thread::sleep(Duration::from_secs(10));
    let inicio = Instant::now();
    let janela = match acessibilidade::ler() {
        Ok(j) => j,
        Err(e) => {
            eprintln!("Não li a janela: {e}");
            return 1;
        }
    };
    let l = &janela.leitura;
    println!(
        "Lida em {:.1} s: \"{}\"{}",
        inicio.elapsed().as_secs_f32(),
        l.titulo,
        l.endereco
            .as_deref()
            .map(|e| format!(" ({e})"))
            .unwrap_or_default()
    );
    if clicar::janela_de_pagamento(l) {
        println!("Página de pagamento: a IA não clica em nada aqui.");
    }
    let decisao = alvo.map(|a| (a, clicar::escolher(a, l)));
    for (i, item) in l.itens.iter().enumerate() {
        let trava = if clicar::item_de_transacao(item) {
            "  [transação: nunca]"
        } else {
            ""
        };
        println!(
            "{i:>4}  {:<12} {}{}{trava}",
            format!("{:?}", item.tipo),
            item.nome,
            item.endereco
                .as_deref()
                .map(|e| format!("  -> {e}"))
                .unwrap_or_default()
        );
    }
    if let Some((alvo, escolha)) = decisao {
        let nome = |i: usize| format!("{i} \"{}\"", l.itens[i].nome);
        println!("\nPara \"{alvo}\", a regra decide:");
        match escolha {
            clicar::Escolha::Item(i) => println!("  clicar em {}", nome(i)),
            clicar::Escolha::Duvida(c) => println!(
                "  perguntar ao modelo entre: {}",
                c.into_iter().map(nome).collect::<Vec<_>>().join(", ")
            ),
            clicar::Escolha::Nenhum => {
                println!("  aviso (nenhum item, ou mais de um com o mesmo nome)")
            }
        }
    }
    0
}

/// `deskside-agent voz ["pedido"]`: testar a IA por voz sem o app.
///
/// Baixa se faltar, carrega o modelo e atende cada pedido (um por argumento)
/// com o modelo de verdade, perguntando no terminal quando a ação pede
/// confirmação. Sem pedido, pergunta um atrás do outro (Enter vazio sai).
/// Devolve o código de saída.
pub fn pela_linha_de_comando(pedidos: &[String]) -> i32 {
    use std::io::Write;
    // `voz --idioma en "open notepad"`.
    if let [opcao, codigo, resto @ ..] = pedidos {
        if opcao == "--idioma" {
            idioma::usar(Idioma::do_codigo(codigo));
            return pela_linha_de_comando(resto);
        }
    }
    if pedidos.first().map(String::as_str) == Some("--ler") {
        return ler_pela_linha_de_comando(pedidos.get(1).map(String::as_str));
    }
    println!("Pasta da IA por voz: {}", pasta().display());
    let mut ultimo = None;
    loop {
        let e = ativar();
        match &e {
            Estado::Pronta => break,
            Estado::Baixando { feito, total } => {
                let pct = if *total == 0 { 0 } else { feito * 100 / total };
                if ultimo != Some(pct) {
                    print!(
                        "\rBaixando: {pct}% ({} de {} MB)   ",
                        feito / 1_000_000,
                        total / 1_000_000
                    );
                    let _ = std::io::stdout().flush();
                    ultimo = Some(pct);
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            Estado::Falhou { .. } if ultimo.is_some() => {
                println!();
                eprintln!("{} (detalhes no diário do agente)", e.mensagem());
                return 1;
            }
            Estado::NaoInstalada | Estado::Falhou { .. } => {
                std::thread::sleep(Duration::from_millis(200))
            }
            Estado::Incompativel { .. } => {
                eprintln!("{}", e.mensagem());
                return 1;
            }
        }
    }
    if ultimo.is_some() {
        println!();
    }
    println!("IA por voz pronta.");
    let mut pc = executar::Real::novo();
    // O modelo sobe uma vez e fica carregado entre os pedidos: o tempo de
    // cada um é o que a pessoa sentiria no app.
    println!("Carregando o modelo...");
    let inicio = Instant::now();
    // Como no `preparar` do app: a lista de programas vem junto.
    let programas = std::thread::spawn(executar::instalados_em_cache);
    {
        let mut g = carga();
        if let Err(e) = garantir_servidor(&mut g) {
            eprintln!("Não carreguei o modelo: {e}");
            return 1;
        }
    }
    let _ = programas.join();
    println!("Modelo pronto em {:.1} s.", inicio.elapsed().as_secs_f32());
    if !pedidos.is_empty() {
        let mut saida = 0;
        for pedido in pedidos {
            println!("\n> {pedido}");
            saida = saida.max(um_pedido_no_terminal(pedido, &mut pc));
        }
        return saida;
    }
    loop {
        print!("\nPedido (Enter vazio para sair): ");
        let _ = std::io::stdout().flush();
        let mut linha = String::new();
        if std::io::stdin().read_line(&mut linha).unwrap_or(0) == 0 || linha.trim().is_empty() {
            return 0;
        }
        um_pedido_no_terminal(linha.trim(), &mut pc);
    }
}

fn um_pedido_no_terminal(texto: &str, pc: &mut dyn executar::Computador) -> i32 {
    use std::io::Write;
    let inicio = Instant::now();
    let pedido = Pedido {
        texto: texto.to_string(),
        idioma: idioma::atual(),
        cria_automacao: true,
        agenda_uma_vez: true,
        ..Pedido::default()
    };
    let mut r = atender(&pedido, pc);
    println!(
        "[{:.1} s] ({:?}) {}",
        inicio.elapsed().as_secs_f32(),
        r.desfecho,
        r.mensagem
    );
    if let Some(p) = &r.automacao {
        println!("{}", serde_json::to_string_pretty(p).unwrap_or_default());
    }
    if let Some(codigo) = r.confirmacao.take() {
        print!("Confirmar? [s/N] ");
        let _ = std::io::stdout().flush();
        let mut linha = String::new();
        let _ = std::io::stdin().read_line(&mut linha);
        if linha.trim().eq_ignore_ascii_case("s") {
            r = atender(
                &Pedido {
                    confirmar: Some(codigo),
                    idioma: idioma::atual(),
                    ..Pedido::default()
                },
                pc,
            );
            println!("({:?}) {}", r.desfecho, r.mensagem);
        } else {
            println!("Cancelado.");
        }
    }
    match r.desfecho {
        executar::Desfecho::Erro | executar::Desfecho::NaoPronta => 1,
        _ => 0,
    }
}

/// Derruba o servidor depois de [`OCIOSO`] sem pedidos.
fn vigiar() {
    loop {
        std::thread::sleep(Duration::from_secs(30));
        let mut g = carga();
        if g.servidor
            .as_ref()
            .is_some_and(|s| s.ultimo_uso.elapsed() >= OCIOSO)
        {
            g.servidor = None;
            crate::diario("IA por voz: modelo liberado da memória (parado)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corpo_tem_instrucoes_exemplos_e_esquema() {
        let corpo: serde_json::Value = serde_json::from_str(&corpo_do_pedido("pausa")).unwrap();
        let msgs = corpo["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["role"], "system");
        assert!(msgs[0]["content"]
            .as_str()
            .unwrap()
            .starts_with("Você transforma"));
        assert_eq!(msgs.last().unwrap()["content"], "pausa");
        // Exemplos em pares (pedido, resposta), entre o sistema e o pedido.
        assert_eq!((msgs.len() - 2) % 2, 0);
        assert!(msgs.len() > 2);
        assert_eq!(corpo["response_format"]["type"], "json_schema");
        assert!(msgs[0]["content"]
            .as_str()
            .unwrap()
            .ends_with(formato_curto().trim_end()));
        assert!(msgs[2]["content"].as_str().unwrap().starts_with("[["));
        assert_eq!(corpo["temperature"], 0);
    }

    #[test]
    fn le_a_resposta_do_chat() {
        let texto = r#"{"choices":[{"message":{"content":"[[\"midia\",\"tocar_pausar\"]]"}}]}"#;
        assert_eq!(
            ler_resposta(texto).unwrap(),
            vec![Acao::Midia {
                comando: acoes::ComandoMidia::TocarPausar
            }]
        );
        assert!(ler_resposta(r#"{"choices":[{"message":{"content":"[]"}}]}"#).is_err());
        assert!(ler_resposta("lixo").is_err());
    }

    #[test]
    fn formato_curto_ida_e_volta() {
        let curto = r#"[["pesquisar","youtube","lofi"],["brilho","definir",50],["nao_consigo"]]"#;
        assert_eq!(
            de_curto(curto).unwrap(),
            vec![
                Acao::Pesquisar {
                    onde: acoes::Lugar::Youtube,
                    termos: "lofi".into()
                },
                Acao::Brilho {
                    comando: acoes::ComandoBrilho::Definir,
                    valor: 50
                },
                Acao::NaoConsigo { motivo: "".into() },
            ]
        );
        assert!(de_curto(r#"[["apagar_tudo"]]"#).is_err());
        assert!(de_curto(r#"[["volume"]]"#).is_err(), "falta o argumento");
        // Todo exemplo passa pelo curto e volta igual (menos o motivo).
        let exemplos: Vec<serde_json::Value> = serde_json::from_str(exemplos()).unwrap();
        for e in exemplos {
            let ida = para_curto(&e["acoes"]).to_string();
            let volta = de_curto(&ida).unwrap();
            let longas: Vec<Acao> = serde_json::from_value(e["acoes"].clone()).unwrap();
            let sem_motivo: Vec<Acao> = longas
                .into_iter()
                .map(|a| match a {
                    Acao::NaoConsigo { .. } => Acao::NaoConsigo { motivo: "".into() },
                    Acao::Recusar { .. } => Acao::Recusar { motivo: "".into() },
                    outra => outra,
                })
                .collect();
            assert_eq!(volta, sem_motivo, "{}", e["pedido"]);
        }
    }

    #[test]
    fn esquema_curto_sem_false_e_com_todas_as_acoes() {
        let e = esquema_curto();
        let texto = e.to_string();
        assert!(
            !texto.contains("false"),
            "o llama-server recusa schema false"
        );
        let comuns = e["$defs"]["acao"]["oneOf"].as_array().unwrap();
        assert_eq!(comuns.len(), opcoes().len() - 1);
        assert!(!comuns
            .iter()
            .any(|o| o["prefixItems"][0]["const"] == "criar_automacao"));
        // A automação vem primeiro e nunca sozinha.
        let com_automacao = &e["oneOf"][1];
        assert_eq!(
            com_automacao["prefixItems"][0]["prefixItems"][0]["const"],
            "criar_automacao"
        );
        assert_eq!(com_automacao["minItems"], 2);
        let pesquisar = &comuns[0];
        assert_eq!(pesquisar["prefixItems"][0]["const"], "pesquisar");
        assert_eq!(pesquisar["minItems"], 3);
    }

    #[test]
    fn instalada_so_com_a_versao_certa() {
        let pasta = std::env::temp_dir().join(format!("voz-inst-{}", uuid::Uuid::new_v4()));
        let c = Caminhos::em(&pasta);
        std::fs::create_dir_all(c.exe.parent().unwrap()).unwrap();
        std::fs::write(&c.exe, b"x").unwrap();
        std::fs::write(&c.modelo, b"x").unwrap();
        assert!(!instalada_em(&pasta));
        std::fs::write(pasta.join("versao"), "outra").unwrap();
        assert!(!instalada_em(&pasta));
        std::fs::write(pasta.join("versao"), arquivos::versao()).unwrap();
        assert!(instalada_em(&pasta));
        let _ = std::fs::remove_dir_all(pasta);
    }

    #[test]
    fn estado_nao_espera_o_modelo_subir() {
        // O modelo subindo (ou respondendo) segura a trava da carga por até
        // 40 s; a pergunta do app tem de responder mesmo assim.
        let _subindo = carga();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(estado());
        });
        assert!(
            rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "estado() esperou a trava do modelo"
        );
    }

    #[test]
    fn confirmacao_vale_uma_vez_e_so_para_o_codigo_certo() {
        let acoes = vec![Acao::Midia {
            comando: acoes::ComandoMidia::Proxima,
        }];
        let codigo = guardar_para_confirmar(acoes.clone());
        assert_eq!(tirar_para_executar("outro"), None);
        assert_eq!(tirar_para_executar(&codigo), Some(acoes));
        assert_eq!(tirar_para_executar(&codigo), None);
    }

    #[test]
    fn resposta_no_formato_que_o_servidor_le() {
        // O servidor (backend/app/protocol.py, ResultadoDeVoz) aceita só estes
        // desfechos e lê `voz` como objeto.
        let texto = serde_json::to_string(&crate::protocol::ClientMessage::ResultadoDeVoz {
            request_id: "r1".into(),
            desfecho: executar::Desfecho::NaoPronta,
            mensagem: "Baixando a IA por voz (25%).".into(),
            confirmacao: None,
            voz: Some(EstadoParaOApp::de(Estado::Baixando { feito: 1, total: 4 })),
            automacao: None,
        })
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&texto).unwrap();
        assert_eq!(v["type"], "resultado_de_voz");
        assert_eq!(v["desfecho"], "nao_pronta");
        assert_eq!(v["voz"]["estado"], "baixando");
        assert!(v.get("confirmacao").is_none());
        for d in [
            executar::Desfecho::Feito,
            executar::Desfecho::Confirmar,
            executar::Desfecho::Aviso,
            executar::Desfecho::Recusado,
            executar::Desfecho::Erro,
        ] {
            let nome = serde_json::to_value(d).unwrap();
            assert!(
                ["feito", "confirmar", "aviso", "recusado", "erro"]
                    .contains(&nome.as_str().unwrap()),
                "{nome}"
            );
        }
    }

    #[test]
    fn tempos_do_llama_server() {
        let r = r#"{"timings":{"cache_n":1480,"prompt_n":12,"prompt_ms":310.5,"predicted_n":22,"predicted_ms":640.0}}"#;
        assert_eq!(
            tempos(r),
            "1480 tokens prontos, 12 processados em 0.3 s, 22 gerados em 0.6 s"
        );
        assert!(tempos("lixo").starts_with("0 tokens"));
    }

    #[test]
    fn arquivo_do_prefixo_e_estavel() {
        let a = arquivo_do_prefixo(None);
        assert_eq!(a, arquivo_do_prefixo(None));
        assert!(a.starts_with("prefixo-") && a.ends_with(".bin"));
        assert_ne!(a, arquivo_do_prefixo(Some("Vulkan1")));
    }

    #[test]
    fn mensagens_de_nao_pronta() {
        assert_eq!(
            Estado::Baixando { feito: 1, total: 4 }.mensagem(),
            "Baixando a IA por voz (25%)."
        );
        let m = Estado::Incompativel {
            motivo: Motivo::Processador,
            aviso: Motivo::Processador.aviso().into(),
            tentar_de_novo: false,
        }
        .mensagem();
        assert!(m.ends_with("O controle remoto continua funcionando normalmente."));
    }

    #[test]
    fn estado_vira_json_para_o_app() {
        let e = Estado::Incompativel {
            motivo: Motivo::Memoria,
            aviso: Motivo::Memoria.aviso().into(),
            tentar_de_novo: false,
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["estado"], "incompativel");
        assert_eq!(v["motivo"], "memoria");
        let v = serde_json::to_value(Estado::Baixando { feito: 1, total: 2 }).unwrap();
        assert_eq!(v["estado"], "baixando");
    }

    /// O pacote do Mac: `.tar.gz` com uma pasta em volta, executável e atalho
    /// de biblioteca (`libx.1.dylib` → `libx.1.2.dylib`), que têm de
    /// sobreviver.
    #[cfg(unix)]
    #[test]
    fn abre_o_pacote_do_mac() {
        use std::os::unix::fs::PermissionsExt;
        let pasta = std::env::temp_dir().join(format!("voz-tar-{}", uuid::Uuid::new_v4()));
        let dentro = pasta.join("llama-b1");
        std::fs::create_dir_all(&dentro).unwrap();
        std::fs::write(dentro.join("llama-server"), "oi").unwrap();
        std::fs::set_permissions(
            dentro.join("llama-server"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        std::os::unix::fs::symlink("llama-server", dentro.join("atalho")).unwrap();
        // O agente baixa sempre com o nome "servidor.zip", qualquer que seja o
        // formato: quem reconhece é o tar.
        let pacote = pasta.join("servidor.zip");
        let ok = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&pacote)
            .arg("-C")
            .arg(&pasta)
            .arg("llama-b1")
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let destino = pasta.join("servidor");
        abrir_pacote(&pacote, &destino, true).unwrap();
        let modo = std::fs::metadata(destino.join("llama-server"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(modo & 0o111, 0o111, "perdeu a permissão de executar");
        assert_eq!(std::fs::read(destino.join("atalho")).unwrap(), b"oi");
        let _ = std::fs::remove_dir_all(pasta);
    }

    #[test]
    fn abre_um_zip() {
        // Onde o `tar` abre zip (Windows 10+, e o bsdtar do Mac) tem de dar
        // certo; o GNU tar do Linux não abre, e aí só não pode sobrar lixo.
        let pasta = std::env::temp_dir().join(format!("voz-zip-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&pasta).unwrap();
        let zip = pasta.join("s.zip");
        // Zip com um arquivo "a.txt" contendo "oi" (sem compressão), gerado
        // pelo zipfile do Python.
        let bytes: &[u8] = &[
            0x50, 0x4b, 0x03, 0x04, 0x14, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x21, 0x50,
            0x6b, 0xbc, 0xd2, 0x97, 0x02, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x05, 0x00,
            0x00, 0x00, 0x61, 0x2e, 0x74, 0x78, 0x74, 0x6f, 0x69, 0x50, 0x4b, 0x01, 0x02, 0x14,
            0x03, 0x14, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x21, 0x50, 0x6b, 0xbc, 0xd2,
            0x97, 0x02, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80, 0x01, 0x00, 0x00, 0x00, 0x00, 0x61,
            0x2e, 0x74, 0x78, 0x74, 0x50, 0x4b, 0x05, 0x06, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00,
            0x01, 0x00, 0x33, 0x00, 0x00, 0x00, 0x25, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        std::fs::write(&zip, bytes).unwrap();
        let destino = pasta.join("servidor");
        let r = abrir_pacote(&zip, &destino, false);
        // No Windows a IA vem em zip, e o tar do sistema tem de abrir.
        if cfg!(windows) {
            assert!(r.is_ok(), "{r:?}");
        }
        match r {
            Ok(()) => assert_eq!(std::fs::read(destino.join("a.txt")).unwrap(), b"oi"),
            Err(e) => {
                assert!(!destino.exists(), "falhou mas deixou a pasta: {e}");
                assert!(!destino.with_extension("novo").exists());
            }
        }
        let _ = std::fs::remove_dir_all(pasta);
    }
}
