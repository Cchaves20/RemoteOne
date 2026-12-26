// Sem janela preta.
//
// O `.exe` era do subsistema "console": dar dois cliques nele abria um
// terminal. Uma pessoa baixou o programa do site, clicou, e apareceu isto:
//
//     Instalar neste computador? Ele passa a subir junto com o Windows,
//     oculto, e aparece em "Aplicativos instalados".
//     [S/n]
//
// Ela perguntou o que fazer. E a pergunta é justa: fundo preto, fonte de
// terminal e `[S/n]` são vocabulário de quem programa. Para quem quer usar o
// produto, aquilo não parece um instalador — parece que algo deu errado.
//
// Com o subsistema "windows" não há console. A interface do agente já existe
// (janela e ícone ao lado do relógio, ver `gui.rs`), e é ela que fala com a
// pessoa. O terminal era o último resquício de ferramenta de desenvolvedor no
// caminho de quem instala.
//
// O preço: quem chama pela linha de comando (`status`, `--help`) não veria
// mais a saída, porque um processo "windows" nasce sem console. Por isso o
// `anexar_ao_terminal` logo abaixo: quando há argumentos, o processo se
// pendura no console de quem o chamou e volta a imprimir normalmente.
#![windows_subsystem = "windows"]

use std::time::Duration;

use deskside_agent::client::{self, AgentIdentity, StreamConfig};
use deskside_agent::config::{resolve, Config};
use deskside_agent::identity::load_or_create_device_id;
use deskside_agent::platform::{self, Platform};
use deskside_agent::{device_id_path, load_config, setup, DEFAULT_BACKEND_URL};

/// Volta a escrever no terminal de quem chamou, quando houver um.
///
/// Um processo do subsistema "windows" nasce sem console: `println!` escreve
/// num descritor que não vai a lugar nenhum. `AttachConsole` com
/// `ATTACH_PARENT_PROCESS` pendura este processo no console do `cmd` ou do
/// PowerShell que o iniciou — e aí `deskside-agent status` volta a responder.
///
/// Falhar aqui é normal e não é erro: significa que ninguém chamou de um
/// terminal (foi duplo clique, ou a tarefa agendada). Por isso o resultado é
/// descartado.
#[cfg(windows)]
fn anexar_ao_terminal() {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(dwProcessId: u32) -> i32;
    }
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(windows))]
fn anexar_ao_terminal() {}

const AGENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const HEARTBEAT_SECS: u64 = 10;
// A regra da espera entre tentativas mora em `client::proxima_espera` e
// `client::com_sorteio`, com a explicação e os testes. Aqui só se aplica.

/// O que a linha de comando pediu.
///
/// Um `match` sobre `&str` em vez de uma biblioteca de argumentos: são quatro
/// comandos e uma opção. `clap` traria meio megabyte de binário e uma
/// dependência para resolver um problema que ainda não existe.
enum Cmd {
    /// `atualizado`: quem chamou foi o ajudante da atualização, que espera a
    /// prova de que esta versão conecta (ver `atualizacao.rs`).
    ///
    /// `abrir`: veio de um atalho (Menu Iniciar, área de trabalho), e quem
    /// clicou quer ver a janela. Sem isto o agente subia escondido, como no
    /// login, e clicar no atalho com ele parado parecia não fazer nada.
    Run {
        atualizado: bool,
        abrir: bool,
    },
    /// Este processo **é** o ajudante: troca o executável do agente que
    /// acabou de sair (`pid`) e confere se o novo funciona.
    AplicarAtualizacao {
        pid: u32,
    },
    Install {
        backend: Option<String>,
    },
    Uninstall,
    Status,
    /// Mostra as licenças das bibliotecas de terceiros embutidas no agente.
    Licencas,
    /// Testa a IA por voz pelo terminal (baixa se faltar; com pedido, executa).
    Voz {
        pedidos: Vec<String>,
    },
    Help,
}

fn parse_args(args: &[String]) -> Cmd {
    match args.first().map(String::as_str) {
        None => Cmd::Run {
            atualizado: false,
            abrir: false,
        },
        Some("install") => {
            // `install --backend URL` ou `install URL`: as duas formas, porque
            // quem digita isto uma vez na vida não vai lembrar da flag.
            let backend = args
                .iter()
                .skip(1)
                .find(|a| !a.starts_with("--"))
                .or_else(|| {
                    args.iter()
                        .position(|a| a == "--backend")
                        .and_then(|i| args.get(i + 1))
                })
                .cloned();
            Cmd::Install { backend }
        }
        Some("uninstall") | Some("remove") => Cmd::Uninstall,
        Some("status") => Cmd::Status,
        Some("licencas") | Some("licenses") => Cmd::Licencas,
        // Cada argumento é um pedido: `voz "pausa" "abre o spotify"`.
        Some("voz") => Cmd::Voz {
            pedidos: args[1..].to_vec(),
        },
        Some("run") => Cmd::Run {
            atualizado: false,
            abrir: false,
        },
        // Entra no lugar de um agente que parou (ver `batida.rs`).
        Some(a) if a == deskside_agent::batida::ARG_RECOMECAR => Cmd::Run {
            atualizado: false,
            abrir: false,
        },
        Some("abrir") => Cmd::Run {
            atualizado: false,
            abrir: true,
        },
        Some(a) if a == deskside_agent::atualizacao::ARG_ATUALIZADO => Cmd::Run {
            atualizado: true,
            abrir: false,
        },
        Some(a) if a == deskside_agent::atualizacao::ARG_APLICAR => {
            match args.get(1).and_then(|p| p.parse().ok()) {
                Some(pid) => Cmd::AplicarAtualizacao { pid },
                None => Cmd::Help,
            }
        }
        _ => Cmd::Help,
    }
}

const HELP: &str = "\
Deskside Agent — controla este computador pelo celular.

  deskside-agent                    roda o agente (o que acontece ao dar
                                     dois cliques no executável)
  deskside-agent abrir              roda o agente mostrando a janela (o
                                     que os atalhos fazem); se ele já está
                                     rodando, só mostra a janela
  deskside-agent install [URL]      instala: passa a subir junto com o
                                     sistema (no Windows, oculto e em
                                     \"Aplicativos instalados\"; no Linux,
                                     no login e no menu de aplicativos)
  deskside-agent uninstall          desfaz a instalação
  deskside-agent status             onde está instalado e para onde aponta
  deskside-agent licencas           licenças das bibliotecas de terceiros
  deskside-agent voz [\"pedido\"...]  testa a IA por voz (Windows): baixa se
                                     faltar e executa os pedidos, um por
                                     argumento; sem pedido, pergunta
  deskside-agent voz --ler [\"alvo\"] mostra o que o clique por voz enxerga
                                     na janela da frente e, com um alvo, o
                                     que a regra decidiria

A URL é a do backend (ex.: wss://seu-servidor/ws/agent). Sem ela, vale a que
já estiver configurada e, na primeira instalação, o servidor do Deskside -
então instalar sem argumento nenhum já funciona. Veja para onde aponta com
`deskside-agent status`.

Não precisa de administrador: a instalação é da sua conta de usuário.";

/// Lê um número da configuração (ambiente ou arquivo), com padrão.
fn cfg_u32(file: &Config, name: &str, default: u32) -> u32 {
    resolve(file, name)
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Lê um liga/desliga da configuração.
///
/// Aceita as escritas que alguém usaria à mão num arquivo de texto. Valor
/// irreconhecível cai no padrão em vez de virar `false`: um erro de digitação
/// não pode desligar em silêncio o que mantém o computador alcançável.
fn cfg_bool(file: &Config, name: &str, default: bool) -> bool {
    match resolve(file, name) {
        None => default,
        Some(v) => match v.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "sim" | "yes" | "on" => true,
            "0" | "false" | "nao" | "não" | "no" | "off" => false,
            outro => {
                eprintln!("{name}: não entendi \"{outro}\"; mantendo o padrão ({default})");
                default
            }
        },
    }
}

/// O laço de reconexão do agente, já dentro do runtime do `tokio`.
///
/// Separado da `main` porque a `main` agora pertence à interface: a biblioteca
/// de janelas exige a thread principal, e o `tokio` não exige nada. Ver o
/// cabeçalho de `gui.rs`.
async fn laco_de_conexao(
    url: String,
    identity: AgentIdentity,
    stream: StreamConfig,
    keep_awake: bool,
    auto_apresentacao: bool,
    estado: deskside_agent::gui::Compartilhado,
) {
    // A agenda nasce aqui, e não dentro de `client::run`: ela precisa
    // sobreviver às reconexões. Um Wi-Fi que troca de rede às 17:59 não pode
    // levar junto as dezoito horas.
    let agenda = deskside_agent::agenda::Compartilhada::new(std::sync::Mutex::new(
        deskside_agent::agenda::Agenda::com_arquivo(
            deskside_agent::config_dir().join("agenda-feitas.json"),
        ),
    ));
    tokio::spawn(client::vigiar_agenda(agenda.clone(), estado.clone()));

    // O modo apresentação também vive fora da conexão: uma apresentação não
    // pode parar de ser detectada porque o Wi-Fi trocou de rede.
    let apresentacao = deskside_agent::apresentacao::Compartilhado::new(std::sync::Mutex::new(
        deskside_agent::apresentacao::Modo::novo(auto_apresentacao),
    ));
    tokio::spawn(client::vigiar_apresentacao(apresentacao.clone()));

    let compartilhados = client::Compartilhados {
        estado: estado.clone(),
        agenda,
        apresentacao,
    };

    let mut espera = client::RECONEXAO_MINIMA;

    loop {
        // `stream` é clonado a cada tentativa: a config carrega a lista de
        // servidores STUN, então não é mais `Copy`.
        deskside_agent::batida::bater();
        let erro = client::run(
            &url,
            &identity,
            Duration::from_secs(HEARTBEAT_SECS),
            stream.clone(),
            keep_awake,
            &compartilhados,
        )
        .await
        .err();

        // Lido **antes** de marcar como desconectado: é a única forma de saber
        // se esta volta chegou a conectar. `run` devolve `Err` nos dois casos —
        // "não consegui conectar" e "conectei e caiu depois" —, e tratar os dois
        // igual faria a espera crescer numa conexão que estava funcionando.
        let conectou = estado.lock().map(|s| s.conectado).unwrap_or(false);

        if let Some(e) = erro {
            eprintln!("Conexão perdida: {e}");
            // A janela mostra o motivo. "Sem conexão" sozinho manda a pessoa
            // reiniciar o computador à toa.
            if let Ok(mut s) = estado.lock() {
                s.conectado = false;
                s.ultimo_erro = Some(e.to_string());
                // Sem servidor não há tela aberta: a barra some.
                s.controladores.clear();
            }
        }

        espera = client::proxima_espera(espera, conectou);
        let dorme = client::com_sorteio(espera);
        // No diário e não em `println!`: com o agente oculto, é esta linha que
        // conta quantas tentativas houve antes de a conexão pegar.
        deskside_agent::diario(&format!("reconectando em {:.1}s", dorme.as_secs_f64()));
        tokio::time::sleep(dorme).await;
    }
}

/// Instala no primeiro duplo clique. `true` = instalou e este processo pode sair.
///
/// ## Por que não pergunta mais
///
/// Perguntava, num terminal, com `[S/n]`. A pessoa que baixou o programa não
/// soube responder — e tinha razão: ela já havia decidido. Foi ao site, leu
/// "baixe o arquivo e dê dois cliques", baixou e clicou. Perguntar de novo,
/// ali, é pedir que confirme o que acabou de fazer, numa tela que ela não
/// reconhece.
///
/// A pergunta existia por um bom motivo — instalar sem consentimento é
/// comportamento de programa indesejado, e este produto tenta não parecer um.
/// Mas o consentimento está no ato de baixar e abrir, e a página de download
/// diz o que vai acontecer. O que faltava era **contar depois**, e disso a
/// janela do agente já dá conta: ela aparece sozinha quando o código de
/// pareamento chega, poucos segundos depois.
///
/// Desfazer continua a um clique de distância, em "Aplicativos instalados".
///
/// ## Quem impede a reinstalação em laço
///
/// Não é esta função: é `setup::deve_oferecer_instalacao()`, que compara o
/// caminho do executável em execução com o da cópia instalada. A tarefa
/// agendada roda a cópia instalada, então ali dá `false` e nada acontece.
///
/// Antes havia uma segunda guarda aqui: `read_line` devolvendo `Ok(0)` — fim
/// de entrada, ninguém para responder — era tratado como "não". Ela protegia
/// o mesmo caso por outro caminho. Sem console não há mais o que ler, e a
/// comparação de caminhos continua sendo a que decide.
fn instalar_no_primeiro_uso() -> bool {
    deskside_agent::diario(&format!(
        "primeiro uso: instalando o Deskside {AGENT_VERSION}"
    ));
    match setup::install(None) {
        Ok(()) => {
            deskside_agent::diario("instalado; a cópia instalada assumiu");
            true
        }
        Err(e) => {
            // No diário e não em `eprintln!`: sem console, `eprintln!` escreve
            // num descritor que não vai a lugar nenhum, e esta é justamente a
            // linha que explica por que o agente não subiu sozinho depois.
            deskside_agent::diario(&format!("não consegui instalar: {e}"));
            false
        }
    }
}

fn main() {
    // `-psn_...` é o número de processo que versões antigas do macOS passam a
    // um app aberto pelo Finder. Não é pedido de ninguém, e contá-lo como
    // argumento faria o duplo clique parecer chamada pelo terminal.
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with("-psn_"))
        .collect();
    // Só quando há argumentos: duplo clique não tem terminal para se pendurar,
    // e tentar não custa nada além de uma chamada que falha em silêncio.
    if !args.is_empty() {
        anexar_ao_terminal();
    }
    let atualizado = match parse_args(&args) {
        Cmd::Help => {
            println!("{HELP}");
            return;
        }
        Cmd::Install { backend } => {
            if let Err(e) = setup::install(backend.as_deref()) {
                eprintln!("Não consegui instalar: {e}");
                std::process::exit(1);
            }
            return;
        }
        Cmd::Uninstall => {
            if let Err(e) = setup::uninstall() {
                eprintln!("Não consegui desinstalar: {e}");
                std::process::exit(1);
            }
            return;
        }
        Cmd::Status => {
            for linha in setup::status_lines(&setup::status()) {
                println!("{linha}");
            }
            return;
        }
        Cmd::Licencas => {
            // As licenças das bibliotecas de código aberto vão **dentro** do
            // executável: MIT, BSD e Apache pedem que o aviso acompanhe cada
            // cópia distribuída, e o agente é distribuído como um arquivo só.
            // Gerado por `scripts/licencas-do-agente.sh`.
            // `write_all` e não `print!`: quem lê com `| more` e fecha no meio
            // não pode ver um pânico por causa do cano fechado.
            use std::io::Write;
            let mut saida = std::io::stdout();
            let _ = saida.write_all(include_bytes!("../LICENCAS-DE-TERCEIROS.txt"));
            // O codec H.264 é baixado da Cisco, não vem no executável, mas a
            // licença dele pede o texto inteiro onde ficam as licenças
            // (condição 4). Ver `codec_cisco.rs`.
            let _ = saida.write_all(CABECALHO_CISCO.as_bytes());
            let _ = saida.write_all(include_bytes!("../LICENCA-OPENH264-CISCO.txt"));
            return;
        }
        Cmd::Voz { pedidos } => {
            std::process::exit(deskside_agent::voz::pela_linha_de_comando(&pedidos));
        }
        Cmd::AplicarAtualizacao { pid } => {
            // Antes da guarda de instância e de tudo o mais: o ajudante não é
            // um agente, e subir como um disputaria o nome com o novo.
            deskside_agent::atualizacao::executar_ajudante(pid);
            return;
        }
        Cmd::Run { atualizado, abrir } => {
            if abrir {
                deskside_agent::gui::abrir_ao_iniciar();
            }
            atualizado
        }
    };

    // A **primeira** linha do diário, antes de qualquer outra coisa. Ela é a
    // metade que faltava para responder "por que o agente demora a ficar
    // disponível depois de ligar o computador?": comparada com a linha de
    // "conectado", separa as duas causas possíveis.
    //
    // Se esta linha sai em `boot+40s`, o tempo foi gasto **antes** de o agente
    // existir — é o mecanismo que o inicia no logon, e nada de rede ajuda. Se
    // sai cedo e a de "conectado" sai tarde, é rede ou servidor. Sem esta
    // medida, escolher entre as duas seria adivinhação.
    deskside_agent::diario(&format!("agente {AGENT_VERSION} iniciando"));

    // Dois cliques no arquivo baixado: oferece instalar antes de sair rodando.
    //
    // `args.is_empty()` é o que separa "cliquei no ícone" de "chamei pelo
    // terminal": quem digita `deskside-agent run` pediu para rodar, não para
    // instalar, e perguntar ali seria atrapalhar quem sabe o que está fazendo.
    if args.is_empty()
        && setup::deve_oferecer_instalacao()
        && instalar_no_primeiro_uso()
        && setup::A_COPIA_INSTALADA_ASSUME
    {
        return;
    }

    // Uma instância só por usuário. Sem isto, clicar no atalho do Menu
    // Iniciar com o agente já rodando subiria um segundo agente com o mesmo
    // `device_id`: os dois conectam, e o backend entrega os comandos a um
    // deles por sorteio. O sintoma seria controle remoto pela metade, sem
    // erro nenhum explicando.
    //
    // `_guarda` e não `_`: o sublinhado sozinho descartaria o guarda na hora,
    // liberando o nome de volta - o oposto do que se quer.
    let recomecando =
        std::env::args().nth(1).as_deref() == Some(deskside_agent::batida::ARG_RECOMECAR);
    let mut inicio = deskside_agent::instance::reivindicar();
    // O parado leva até uns 5 s para sair.
    for _ in 0..20 {
        if !recomecando || !matches!(inicio, deskside_agent::instance::Start::JaRodando) {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
        inicio = deskside_agent::instance::reivindicar();
    }
    let _guarda = match inicio {
        deskside_agent::instance::Start::JaRodando => {
            println!("O Deskside já está rodando neste computador.");
            return;
        }
        deskside_agent::instance::Start::Primeira(g) => g,
    };

    // A atualização automática troca só o executável: os atalhos antigos,
    // sem o pedido de abrir a janela, ficariam para sempre. Numa thread
    // porque perguntar ao Windows onde fica a área de trabalho não pode
    // atrasar a conexão.
    std::thread::spawn(setup::renovar_atalhos);

    // Antes de ler qualquer configuração: quem vem da versão RemoteOne tem
    // tudo na pasta antiga, incluindo o `device_id`. Sem isto o computador
    // apareceria no aplicativo como uma máquina nova, pedindo pareamento, e a
    // antiga ficaria na lista como um fantasma que nunca mais fica online.
    deskside_agent::migrar_configuracao_antiga();

    // No Mac, as duas permissões sem as quais o controle remoto não funciona
    // (ver `permissoes_mac.rs`). Aqui, na partida, porque a caixa do sistema
    // aparece no Mac — e quem está diante dele agora é quem instalou.
    #[cfg(target_os = "macos")]
    deskside_agent::permissoes_mac::conferir_na_partida();

    let plat = platform::current();
    let cfg = load_config();
    let url = deskside_agent::servidor_permitido(deskside_agent::migrar_servidor_antigo(
        resolve(&cfg, "DESKSIDE_BACKEND_URL").unwrap_or_else(|| DEFAULT_BACKEND_URL.to_string()),
    ));

    let device_id = load_or_create_device_id(&device_id_path())
        .expect("não foi possível ler/criar o device_id");
    let hostname = gethostname::gethostname().to_string_lossy().to_string();

    let identity = AgentIdentity {
        device_id: device_id.clone(),
        hostname,
        os: plat.os_name().to_string(),
        agent_version: AGENT_VERSION.to_string(),
        secret_path: Some(deskside_agent::agent_secret_path()),
        maquina: deskside_agent::identity::maquina(),
    };

    // Parâmetros de transmissão (ajustáveis sem recompilar).
    let default = StreamConfig::default();
    let stream = StreamConfig {
        fps: cfg_u32(&cfg, "DESKSIDE_STREAM_FPS", default.fps),
        max_width: cfg_u32(&cfg, "DESKSIDE_STREAM_MAX_WIDTH", default.max_width),
        quality: cfg_u32(&cfg, "DESKSIDE_STREAM_QUALITY", default.quality as u32) as u8,
        video_bitrate: cfg_u32(&cfg, "DESKSIDE_VIDEO_BITRATE", default.video_bitrate),
        video_fps: cfg_u32(&cfg, "DESKSIDE_VIDEO_FPS", default.video_fps),
        video_max_width: cfg_u32(&cfg, "DESKSIDE_VIDEO_MAX_WIDTH", default.video_max_width),
        // Lista separada por vírgulas; vazio desliga o STUN (só rede local).
        ice_servers: match resolve(&cfg, "DESKSIDE_ICE_SERVERS") {
            None => default.ice_servers.clone(),
            Some(list) => list
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
        },
    };

    // Ligado por padrão, e é uma decisão de produto: o motivo de existir é
    // funcionar em qualquer máquina sem ninguém configurar nada. Desligado por
    // padrão, o recurso só serviria a quem já sabia que ele existe.
    let keep_awake = cfg_bool(&cfg, "DESKSIDE_KEEP_AWAKE", true);

    // Ao contrário do "manter pronto", **desligado** por padrão. Silenciar
    // notificações sozinho, sem ninguém ter pedido, faria a pessoa perder uma
    // mensagem sem entender por quê - e um recurso que some com avisos precisa
    // ter sido escolhido.
    let auto_apresentacao = cfg_bool(&cfg, "DESKSIDE_PRESENTATION_AUTO", false);

    println!(
        "Deskside Agent {AGENT_VERSION} — sistema: {}",
        plat.os_name()
    );
    println!("device_id: {device_id}");
    println!(
        "Tela: {} fps, largura máx. {}px, qualidade {} (JPEG)",
        stream.fps, stream.max_width, stream.quality
    );
    println!(
        "Vídeo: H.264 a {} fps, largura máx. {}px, {} kbps, STUN: {}",
        stream.video_fps,
        stream.video_max_width,
        stream.video_bitrate / 1000,
        if stream.ice_servers.is_empty() {
            "nenhum (só rede local)".to_string()
        } else {
            stream.ice_servers.join(", ")
        }
    );
    println!(
        "Manter o computador pronto: {}",
        if keep_awake {
            "sim (solta sozinho ao cair para a bateria)"
        } else {
            "não"
        }
    );
    deskside_agent::diario(&format!("agente de pé; conectando a {url}"));

    let estado = deskside_agent::gui::compartilhar(deskside_agent::gui::Estado {
        hostname: identity.hostname.clone(),
        device_id: device_id.clone(),
        versao: AGENT_VERSION.to_string(),
        backend: url.clone(),
        conectado: false,
        ultimo_erro: None,
        keep_awake,
        segurando: false,
        aviso: None,
        cancelar: None,
        desinstalar: false,
        desparear_ok: false,
        atualizacao: Default::default(),
        controladores: Vec::new(),
        encerrar_controle: false,
    });

    #[cfg(unix)]
    deskside_agent::sair_limpo_nos_sinais();
    deskside_agent::mudo::recuperar();

    if atualizado {
        deskside_agent::atualizacao::provar_quando_conectar(estado.clone());
    } else {
        deskside_agent::atualizacao::limpar_sobras();
    }
    deskside_agent::atualizacao::vigiar(estado.clone());
    deskside_agent::batida::vigiar();
    // O codec H.264 da Cisco, se ainda não estiver na pasta: baixa em segundo
    // plano, para a primeira sessão de vídeo já o encontrar pronto.
    deskside_agent::codec_cisco::preparar();

    // O agente sobe **antes** da interface e independe dela. Se a janela não
    // abrir - sessão sem desktop, driver gráfico recusando -, o computador
    // continua alcançável. O contrário seria uma troca péssima: perder o
    // produto inteiro por causa da tela que mostra o produto.
    let do_agente = estado.clone();
    std::thread::Builder::new()
        .name("deskside-agente".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("Não consegui criar o runtime do agente: {e}");
                    return;
                }
            };
            rt.block_on(laco_de_conexao(
                url,
                identity,
                stream,
                keep_awake,
                auto_apresentacao,
                do_agente,
            ));
        })
        .expect("não consegui criar a thread do agente");

    // Linux com Wayland: na primeira vez, a permissão de tela e controle é
    // pedida já, enquanto há alguém diante do computador (quem abriu o agente).
    #[cfg(target_os = "linux")]
    deskside_agent::wayland::preparar();

    // Daqui não se volta: a interface fica com a thread principal até alguém
    // escolher Sair no ícone ao lado do relógio.
    deskside_agent::gui::rodar(estado);
}

/// O título da seção do codec da Cisco, no `licencas` e no site.
const CABECALHO_CISCO: &str =
    "\n------------------------------------------------------------------------------\n\
OpenH264 (binário da Cisco, baixado à parte pelo agente)\n\
------------------------------------------------------------------------------\n\n";

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn sem_argumento_o_agente_roda() {
        // É o que acontece ao dar dois cliques no executável, e é o caso mais
        // comum: quem instalou não digita nada nunca mais.
        assert!(matches!(
            parse_args(&args(&[])),
            Cmd::Run {
                atualizado: false,
                abrir: false
            }
        ));
        assert!(matches!(
            parse_args(&args(&["run"])),
            Cmd::Run {
                atualizado: false,
                abrir: false
            }
        ));
    }

    #[test]
    fn o_atalho_pede_a_janela() {
        assert!(matches!(
            parse_args(&args(&["abrir"])),
            Cmd::Run {
                atualizado: false,
                abrir: true
            }
        ));
    }

    #[test]
    fn o_ajudante_e_o_agente_novo_sao_reconhecidos() {
        assert!(matches!(
            parse_args(&args(&["--aplicar-atualizacao", "4242"])),
            Cmd::AplicarAtualizacao { pid: 4242 }
        ));
        assert!(matches!(
            parse_args(&args(&["--atualizado"])),
            Cmd::Run {
                atualizado: true,
                abrir: false
            }
        ));
        // Sem PID de verdade não há o que esperar, e trocar o executável
        // debaixo de um agente em uso seria pior que não atualizar.
        assert!(matches!(
            parse_args(&args(&["--aplicar-atualizacao"])),
            Cmd::Help
        ));
        assert!(matches!(
            parse_args(&args(&["--aplicar-atualizacao", "x"])),
            Cmd::Help
        ));
    }

    #[test]
    fn install_aceita_a_url_com_e_sem_flag() {
        // Quem digita isto uma vez na vida não vai lembrar da flag.
        let com = parse_args(&args(&["install", "--backend", "wss://x/ws/agent"]));
        let sem = parse_args(&args(&["install", "wss://x/ws/agent"]));
        for c in [com, sem] {
            match c {
                Cmd::Install { backend } => {
                    assert_eq!(backend.as_deref(), Some("wss://x/ws/agent"))
                }
                _ => panic!("deveria ser install"),
            }
        }
    }

    #[test]
    fn install_sem_url_mantem_a_configuracao_atual() {
        // Reinstalar por cima de uma versão nova não pode apagar o servidor
        // que já estava configurado.
        match parse_args(&args(&["install"])) {
            Cmd::Install { backend } => assert!(backend.is_none()),
            _ => panic!("deveria ser install"),
        }
    }

    #[test]
    fn desinstalar_atende_pelos_dois_nomes() {
        assert!(matches!(parse_args(&args(&["uninstall"])), Cmd::Uninstall));
        assert!(matches!(parse_args(&args(&["licencas"])), Cmd::Licencas));
        assert!(matches!(parse_args(&args(&["remove"])), Cmd::Uninstall));
    }

    #[test]
    fn comando_desconhecido_mostra_a_ajuda() {
        // E não roda o agente: quem digitou errado quer saber o que existe, não
        // ficar com um processo em segundo plano que não pediu.
        assert!(matches!(parse_args(&args(&["instal"])), Cmd::Help));
        assert!(matches!(parse_args(&args(&["--help"])), Cmd::Help));
    }

    #[test]
    fn a_configuracao_do_arquivo_vale_para_os_numeros() {
        let cfg = Config::parse("DESKSIDE_VIDEO_FPS=24\n");
        assert_eq!(cfg_u32(&cfg, "DESKSIDE_VIDEO_FPS", 30), 24);
        // Chave ausente ou ilegível cai no padrão em vez de zerar o valor.
        assert_eq!(cfg_u32(&cfg, "NAO_EXISTE", 30), 30);
        let ruim = Config::parse("DESKSIDE_VIDEO_FPS=trinta\n");
        assert_eq!(cfg_u32(&ruim, "DESKSIDE_VIDEO_FPS", 30), 30);
    }
}
