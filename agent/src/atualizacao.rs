//! O agente se atualiza sozinho, sem a pessoa voltar ao site.
//!
//! ## Como ele sabe que há versão nova
//!
//! Pelo **conteúdo**, não pelo número. A versão do agente é `0.1.0` desde
//! sempre, e um mecanismo que dependesse de alguém lembrar de trocar o número
//! a cada build erraria na primeira vez que esquecessem. O `atualizar.ps1
//! -Publicar` põe ao lado de cada executável o SHA-256 dele
//! (`/baixar/Deskside.exe.sha256`); o agente calcula o do próprio arquivo e
//! compara. Diferente é atualização, **se foi publicado depois de este agente
//! ser compilado**: a data de publicação é a do arquivo no site
//! (`Last-Modified`), e a de compilação vai dentro do executável (`build.rs`).
//! Sem isso, uma versão de teste instalada antes de ser publicada era trocada
//! pela velha do site dois minutos depois, sem avisar.
//!
//! ## Como ele troca o próprio arquivo
//!
//! Um executável em uso não pode ser sobrescrito no Windows — mas pode ser
//! **renomeado**, e quem sai do caminho não precisa sair da memória. Mesmo
//! assim a troca não é feita pelo agente que está rodando: quem a faz é um
//! **ajudante**, uma cópia do executável atual com outro nome, porque alguém
//! precisa sobreviver ao agente velho para conferir se o novo funciona.
//!
//! 1. O agente baixa o novo para `deskside-agent.new.exe`, confere o resumo,
//!    copia a si mesmo para `deskside-atualizador.exe`, chama essa cópia e sai.
//! 2. O ajudante espera o agente velho terminar, renomeia `deskside-agent.exe`
//!    para `.old.exe` e o `.new.exe` para `deskside-agent.exe`, e sobe o novo.
//! 3. O novo agente, depois de ficar conectado ao servidor por 10 segundos
//!    seguidos, grava `atualizacao.ok`. É a prova de que a versão nova serve:
//!    abrir a janela não bastaria, o produto é o computador ficar alcançável.
//!    E "conectado" sozinho também não: ele é marcado quando o socket abre,
//!    antes do `Hello`, e uma versão que caísse logo depois passaria.
//! 4. Com a prova, o ajudante apaga o `.old.exe`. Sem ela em 90 segundos, ou
//!    se o novo cair antes, ele **desfaz**: encerra o novo, devolve o velho ao
//!    lugar e o sobe de novo. Uma atualização ruim custa um minuto e meio fora
//!    do ar, não um computador perdido até alguém ir até ele — que, num
//!    produto de acesso remoto, é justamente o que a pessoa não pode fazer.
//!
//! O caminho do executável nunca muda, então a tarefa do logon, o atalho do
//! Menu Iniciar e a entrada em "Aplicativos instalados" continuam valendo sem
//! ninguém tocar neles.
//!
//! ## No Mac
//!
//! A mesma ideia, com três diferenças (ver o `imp` do Mac, no fim):
//!
//! - O que se publica é o `Deskside.app` inteiro, num `.zip`
//!   (`/baixar/Deskside-mac.zip`). Para saber se há versão nova, compara-se o
//!   executável de dentro do pacote com `/baixar/Deskside-mac-agente.sha256` —
//!   o resumo do `.zip` não diria nada sobre o que está instalado.
//! - O download vai para a pasta de configuração, e não para dentro do `.app`:
//!   mexer num pacote assinado quebra a assinatura.
//! - O ajudante põe o `.app` velho de lado (`Deskside.old.app`, na mesma
//!   pasta), copia o novo para o lugar e o abre pelo `open`, como se a pessoa
//!   tivesse clicado — é isso que faz o Mac atribuir as permissões de Gravação
//!   de Tela e Acessibilidade ao programa certo. Sem a prova em 90 segundos,
//!   devolve o velho.
//!
//! ## No Linux
//!
//! Igual ao Windows, em `~/.local/share/deskside`. O que se publica é o
//! executável solto (`/baixar/Deskside-linux-x86_64-agente`), e não o
//! `.tar.gz` da instalação: assim não há pacote para abrir. O baixado ganha
//! a permissão de executar antes da troca.
//!
//! ## Sozinha, mas não com alguém usando
//!
//! A versão nova entra sem ninguém clicar, quando ninguém está controlando o
//! computador (ver `vigiar` e `entrar_sozinha`): quem cuida de um computador
//! de longe não está lá para clicar. Uma versão desfeita pelo ajudante não é
//! tentada de novo sozinha.
//!
//! ## Por que não uma biblioteca de HTTP
//!
//! O agente já fala TLS — é o `native-tls` do WebSocket, que no Windows usa o
//! SChannel do próprio sistema. Um GET de um arquivo estático é pouco código
//! por cima dele, e uma biblioteca de HTTP traria dezenas de crates a mais e
//! mais uma chance de o build do ARM64 quebrar. O que se interpreta é um
//! cabeçalho e um tamanho: o Caddy serve arquivo estático sempre com
//! `Content-Length`, e uma resposta em pedaços (`chunked`) é recusada em vez
//! de mal lida.
//!
//! O pedido é HTTP/1.1, e não 1.0, que dispensaria até essa recusa: foi
//! testado, e um proxy no caminho (Envoy, o mais comum deles) responde 426 a
//! qualquer HTTP/1.0. Numa rede de empresa isso seria "não há atualização",
//! para sempre, sem erro que explicasse.
//!
//! ## Só HTTPS, e só o servidor que o agente já usa
//!
//! O endereço vem do backend configurado (`wss://deskside.com.br/ws/agent` →
//! `https://deskside.com.br`). Um backend em `ws://`, sem TLS, é ambiente de
//! desenvolvimento, e ali não há atualização: baixar um executável por texto
//! puro seria entregar o computador a quem estiver no meio da rede.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Nome da cópia instalada. Precisa bater com o de `setup.rs`.
pub const EXE: &str = "deskside-agent.exe";
/// O mesmo, no Linux (`setup::lugares_linux`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const EXE_LINUX: &str = "deskside-agent";
/// O executável novo, já baixado e conferido, esperando a troca.
#[cfg(not(target_os = "linux"))]
pub const NOVO: &str = "deskside-agent.new.exe";
#[cfg(target_os = "linux")]
pub const NOVO: &str = "deskside-agent.new";
/// O executável velho, guardado até o novo provar que funciona.
#[cfg(not(target_os = "linux"))]
pub const VELHO: &str = "deskside-agent.old.exe";
#[cfg(target_os = "linux")]
pub const VELHO: &str = "deskside-agent.old";
/// O novo que não passou na prova, afastado para o velho voltar ao lugar.
#[cfg(not(target_os = "linux"))]
pub const FALHOU: &str = "deskside-agent.falhou.exe";
#[cfg(target_os = "linux")]
pub const FALHOU: &str = "deskside-agent.falhou";
/// A cópia do agente velho que faz a troca.
#[cfg(not(target_os = "linux"))]
pub const AJUDANTE: &str = "deskside-atualizador.exe";
#[cfg(target_os = "linux")]
pub const AJUDANTE: &str = "deskside-atualizador";
/// A prova de que o novo conectou.
pub const PROVA: &str = "atualizacao.ok";

/// No Mac: onde o `.zip` baixado é aberto antes de ir para o lugar.
pub const DESEMPACOTADO: &str = "novo";
/// No Mac: qual `.app` o ajudante deve trocar. O ajudante roda de uma cópia
/// fora do pacote e não teria como descobrir sozinho.
pub const DESTINO: &str = "destino";

/// Tudo o que uma atualização pode deixar na pasta. A desinstalação apaga
/// estes também: o `rmdir` do fim dela só remove pasta vazia.
pub const SOBRAS: [&str; 5] = [NOVO, VELHO, FALHOU, AJUDANTE, PROVA];

/// Na pasta de configuração: o resumo da última versão tentada. Fica de fora
/// das `SOBRAS`, porque precisa sobreviver à troca desfeita.
pub const TENTATIVA: &str = "atualizacao-tentada";
/// Argumento com que o agente chama o ajudante.
pub const ARG_APLICAR: &str = "--aplicar-atualizacao";
/// Argumento com que o ajudante sobe o agente novo.
pub const ARG_ATUALIZADO: &str = "--atualizado";

/// Quanto o ajudante espera o agente novo conectar.
pub const PRAZO_DA_PROVA_SECS: u64 = 90;

/// Nenhum executável do Deskside chega perto disto. O limite existe para um
/// servidor com defeito não encher o disco de ninguém.
const LIMITE_DO_EXE: u64 = 300 * 1024 * 1024;
const LIMITE_DO_RESUMO: u64 = 1024;
const LIMITE_DO_CABECALHO: usize = 16 * 1024;

/// O nome com que o site publica o executável **desta** arquitetura.
///
/// Os mesmos nomes de `scripts/lib-arquitetura.ps1`. Pela arquitetura em que
/// este binário foi compilado, e não pela do Windows: um agente x64 rodando
/// emulado num ARM64 tem que continuar recebendo x64, que é o que ele é.
pub fn nome_publicado() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        // Um pacote só, universal: Apple Silicon e Intel no mesmo `.app`.
        Some("Deskside-mac.zip")
    } else if cfg!(target_os = "linux") {
        // O executável solto, e não o `.tar.gz` da instalação: é só ele que
        // a atualização troca, e assim o agente não precisa abrir pacote.
        if cfg!(target_arch = "x86_64") {
            Some("Deskside-linux-x86_64-agente")
        } else if cfg!(target_arch = "aarch64") {
            Some("Deskside-linux-aarch64-agente")
        } else {
            None
        }
    } else if cfg!(target_arch = "x86_64") {
        Some("Deskside.exe")
    } else if cfg!(target_arch = "aarch64") {
        Some("Deskside-ARM64.exe")
    } else {
        None
    }
}

/// O nome do resumo que descreve o **executável** publicado.
///
/// No Windows é o mesmo arquivo que se baixa. No Mac se baixa um `.zip`, mas o
/// que está instalado é o executável de dentro dele, e é esse que se compara.
pub fn nome_do_resumo_do_executavel() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("Deskside-mac-agente")
    } else {
        nome_publicado()
    }
}

/// O site de onde vêm as atualizações.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origem {
    pub host: String,
    pub porta: u16,
}

impl Origem {
    /// O site do mesmo servidor do backend. `None` se não for `wss://`.
    pub fn do_backend(url: &str) -> Option<Origem> {
        let resto = url.trim().strip_prefix("wss://")?;
        let autoridade = resto.split(['/', '?', '#']).next()?;
        // Usuário e senha na URL não têm lugar aqui; recusar é mais simples
        // que interpretar.
        if autoridade.is_empty() || autoridade.contains('@') || autoridade.starts_with('[') {
            return None;
        }
        let (host, porta) = match autoridade.split_once(':') {
            Some((h, p)) => (h, p.parse().ok()?),
            None => (autoridade, 443),
        };
        if host.is_empty() {
            return None;
        }
        Some(Origem {
            host: host.to_ascii_lowercase(),
            porta,
        })
    }

    /// O pedido, pronto para ir pelo fio.
    pub fn pedido(&self, caminho: &str) -> String {
        let host = if self.porta == 443 || self.porta == 80 {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.porta)
        };
        format!(
            "GET {caminho} HTTP/1.1\r\n\
             Host: {host}\r\n\
             User-Agent: Deskside-Agent\r\n\
             Accept-Encoding: identity\r\n\
             Connection: close\r\n\r\n"
        )
    }
}

/// O que importa do cabeçalho de uma resposta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resposta {
    pub status: u16,
    pub tamanho: Option<u64>,
    /// Veio em pedaços (`Transfer-Encoding`), que este leitor não monta.
    pub em_pedacos: bool,
    /// Quando o arquivo foi posto no site (`Last-Modified`), em segundos
    /// desde 1970.
    pub modificado: Option<u64>,
}

/// Uma data de cabeçalho HTTP ("Thu, 24 Dec 2026 01:57:18 GMT"), em segundos
/// desde 1970. Só este formato, o único que se pode mandar desde o HTTP/1.1.
fn data_http(texto: &str) -> Option<u64> {
    const MESES: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let partes: Vec<&str> = texto.split_whitespace().collect();
    let [_, dia, mes, ano, hora, "GMT"] = partes[..] else {
        return None;
    };
    let dia = dia.parse::<u64>().ok().filter(|d| (1..=31).contains(d))?;
    let mes = (mes.len() == 3).then(|| MESES.find(mes)).flatten()? as u64 / 3 + 1;
    let ano = ano
        .parse::<u64>()
        .ok()
        .filter(|a| (1970..10_000).contains(a))?;
    let mut relogio = hora.splitn(3, ':').map(|n| n.parse::<u64>().ok());
    let (h, m, s) = (relogio.next()??, relogio.next()??, relogio.next()??);
    // Dias desde 1970, contando o ano a partir de março: assim o 29 de
    // fevereiro cai no fim e não atrapalha os outros meses.
    let (a, m2) = if mes > 2 {
        (ano, mes - 3)
    } else {
        (ano - 1, mes + 9)
    };
    let dias = a * 365 + a / 4 - a / 100 + a / 400 + (m2 * 153 + 2) / 5 + dia - 1 - 719_468;
    Some(dias * 86_400 + h * 3_600 + m * 60 + s)
}

/// Quando este agente foi compilado, em segundos desde 1970 (ver `build.rs`).
fn compilado_em() -> u64 {
    env!("DESKSIDE_COMPILADO").parse().unwrap_or(0)
}

/// Lê o cabeçalho, se ele já chegou inteiro.
///
/// `Ok(None)` é "ainda não": falta chegar mais. `Ok(Some((resposta, n)))` diz
/// onde o corpo começa. Pura, para ser testada sem rede.
pub fn ler_cabecalho(bytes: &[u8]) -> Result<Option<(Resposta, usize)>, String> {
    let Some(fim) = bytes.windows(4).position(|j| j == b"\r\n\r\n") else {
        return Ok(None);
    };
    let texto = std::str::from_utf8(&bytes[..fim])
        .map_err(|_| "o cabeçalho da resposta não é texto".to_string())?;
    let mut linhas = texto.split("\r\n");
    let primeira = linhas.next().unwrap_or_default();
    let mut partes = primeira.split_whitespace();
    let versao = partes.next().unwrap_or_default();
    if !versao.starts_with("HTTP/1.") {
        return Err(format!("resposta que não é HTTP: {primeira:?}"));
    }
    let status = partes
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("resposta sem código: {primeira:?}"))?;

    let mut tamanho = None;
    let mut em_pedacos = false;
    let mut modificado = None;
    for linha in linhas {
        let Some((nome, valor)) = linha.split_once(':') else {
            continue;
        };
        let nome = nome.trim().to_ascii_lowercase();
        let valor = valor.trim();
        if nome == "content-length" {
            tamanho = Some(
                valor
                    .parse::<u64>()
                    .map_err(|_| format!("tamanho ilegível: {valor:?}"))?,
            );
        } else if nome == "transfer-encoding" && !valor.eq_ignore_ascii_case("identity") {
            em_pedacos = true;
        } else if nome == "last-modified" {
            modificado = data_http(valor);
        }
    }
    Ok(Some((
        Resposta {
            status,
            tamanho,
            em_pedacos,
            modificado,
        },
        fim + 4,
    )))
}

/// O texto do `.sha256` publicado, se for mesmo um resumo.
///
/// Tolera o que um arquivo de texto costuma trazer de brinde — quebra de
/// linha, BOM, maiúsculas — e recusa o resto. Um 404 que viesse como página
/// HTML não pode ser comparado com resumo nenhum e anunciar uma "atualização".
pub fn resumo_valido(texto: &str) -> Option<String> {
    let limpo = texto
        .trim_start_matches('\u{feff}')
        .trim()
        .to_ascii_lowercase();
    (limpo.len() == 64 && limpo.bytes().all(|b| b.is_ascii_hexdigit())).then_some(limpo)
}

/// SHA-256 em hexadecimal de tudo o que o leitor entregar.
pub fn resumo_de(mut leitor: impl Read) -> std::io::Result<String> {
    let mut sha = Sha256::new();
    let mut pedaco = vec![0u8; 64 * 1024];
    loop {
        let n = leitor.read(&mut pedaco)?;
        if n == 0 {
            break;
        }
        sha.update(&pedaco[..n]);
    }
    Ok(hex(&sha.finalize()))
}

pub fn resumo_de_arquivo(caminho: &Path) -> Result<String, String> {
    let arquivo =
        std::fs::File::open(caminho).map_err(|e| format!("não abri {}: {e}", caminho.display()))?;
    resumo_de(std::io::BufReader::new(arquivo))
        .map_err(|e| format!("não li {}: {e}", caminho.display()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Um `Write` que resume o que passa por ele. Conferir durante o download
/// poupa ler de novo, do disco, um arquivo que acabou de ser escrito.
struct ComResumo<W> {
    dentro: W,
    sha: Sha256,
}

impl<W: Write> Write for ComResumo<W> {
    fn write(&mut self, dados: &[u8]) -> std::io::Result<usize> {
        let n = self.dentro.write(dados)?;
        self.sha.update(&dados[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.dentro.flush()
    }
}

/// Copia o corpo da resposta para `saida`, respeitando o tamanho anunciado.
///
/// Separado da rede para ser testado: `inicio` é o que já veio junto com o
/// cabeçalho, e `resto` é a conexão. Devolve quantos bytes escreveu.
pub fn copiar_corpo(
    inicio: &[u8],
    mut resto: impl Read,
    tamanho: Option<u64>,
    limite: u64,
    saida: &mut dyn Write,
) -> Result<u64, String> {
    if tamanho.is_some_and(|t| t > limite) {
        return Err("o arquivo anunciado é grande demais".into());
    }
    let alvo = tamanho.unwrap_or(limite);
    let mut total = 0u64;
    let mut escrever = |dados: &[u8], total: &mut u64| -> Result<bool, String> {
        let cabe = (alvo - *total).min(dados.len() as u64) as usize;
        saida
            .write_all(&dados[..cabe])
            .map_err(|e| format!("não gravei o download: {e}"))?;
        *total += cabe as u64;
        if tamanho.is_none() && cabe < dados.len() {
            return Err("o arquivo é grande demais".into());
        }
        Ok(*total >= alvo)
    };

    let mut acabou = escrever(inicio, &mut total)?;
    let mut pedaco = vec![0u8; 64 * 1024];
    while !acabou {
        let n = match resto.read(&mut pedaco) {
            Ok(n) => n,
            // Sem tamanho anunciado, o fim é a conexão fechar — e há
            // servidor que fecha sem a despedida do TLS. O resumo confere o
            // que chegou de qualquer jeito.
            Err(e) if tamanho.is_none() && e.kind() == std::io::ErrorKind::UnexpectedEof => 0,
            Err(e) => return Err(format!("o download caiu: {e}")),
        };
        if n == 0 {
            break;
        }
        acabou = escrever(&pedaco[..n], &mut total)?;
    }
    if let Some(t) = tamanho {
        if total != t {
            return Err(format!("o download parou em {total} de {t} bytes"));
        }
    }
    Ok(total)
}

/// Um GET por HTTPS, com o corpo indo para `saida`.
fn baixar(
    origem: &Origem,
    caminho: &str,
    limite: u64,
    saida: &mut dyn Write,
) -> Result<u64, String> {
    baixar_de(origem, caminho, limite, saida)
}

/// O mesmo, dizendo também quando o arquivo foi posto no site.
fn baixar_com_data(
    origem: &Origem,
    caminho: &str,
    limite: u64,
    saida: &mut dyn Write,
) -> Result<(u64, Option<u64>), String> {
    let tcp = conectar(origem)?;
    let conector = native_tls::TlsConnector::new().map_err(|e| format!("TLS: {e}"))?;
    let tls = conector
        .connect(&origem.host, tcp)
        .map_err(|e| format!("TLS com {}: {e}", origem.host))?;
    pedir(tls, origem, caminho, limite, saida)
}

/// O mesmo GET por HTTPS, para quem baixa de outro site (o codec da Cisco,
/// ver `codec_cisco.rs`).
pub fn baixar_de(
    origem: &Origem,
    caminho: &str,
    limite: u64,
    saida: &mut dyn Write,
) -> Result<u64, String> {
    baixar_com_data(origem, caminho, limite, saida).map(|(total, _)| total)
}

/// GET **sem** TLS. Só para o codec da Cisco, que o servidor dela publica por
/// HTTP; quem chama confere o resumo do que chegou, e é isso que garante o
/// arquivo — não o canal. Nunca usar para o executável do agente.
pub fn baixar_sem_tls(
    origem: &Origem,
    caminho: &str,
    limite: u64,
    saida: &mut dyn Write,
) -> Result<u64, String> {
    let tcp = conectar(origem)?;
    pedir(tcp, origem, caminho, limite, saida).map(|(total, _)| total)
}

fn conectar(origem: &Origem) -> Result<std::net::TcpStream, String> {
    use std::net::{TcpStream, ToSocketAddrs};
    use std::time::Duration;

    let enderecos = (origem.host.as_str(), origem.porta)
        .to_socket_addrs()
        .map_err(|e| format!("não achei {}: {e}", origem.host))?;
    let mut ultimo_erro = format!("{} não tem endereço", origem.host);
    let mut tcp = None;
    for endereco in enderecos {
        match TcpStream::connect_timeout(&endereco, Duration::from_secs(15)) {
            Ok(t) => {
                tcp = Some(t);
                break;
            }
            Err(e) => ultimo_erro = format!("não conectei a {}: {e}", origem.host),
        }
    }
    let tcp = tcp.ok_or(ultimo_erro)?;
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(30)));
    Ok(tcp)
}

/// Manda o pedido e lê a resposta, num canal já aberto (com TLS ou sem).
fn pedir(
    mut tls: impl Read + Write,
    origem: &Origem,
    caminho: &str,
    limite: u64,
    saida: &mut dyn Write,
) -> Result<(u64, Option<u64>), String> {
    tls.write_all(origem.pedido(caminho).as_bytes())
        .map_err(|e| format!("não enviei o pedido: {e}"))?;

    let mut recebido = Vec::with_capacity(8 * 1024);
    let mut pedaco = [0u8; 8 * 1024];
    let (resposta, inicio) = loop {
        let n = tls
            .read(&mut pedaco)
            .map_err(|e| format!("sem resposta de {}: {e}", origem.host))?;
        if n == 0 {
            return Err(format!("{} fechou sem responder", origem.host));
        }
        recebido.extend_from_slice(&pedaco[..n]);
        if let Some(pronto) = ler_cabecalho(&recebido)? {
            break pronto;
        }
        if recebido.len() > LIMITE_DO_CABECALHO {
            return Err("cabeçalho grande demais".into());
        }
    };
    if resposta.status != 200 {
        return Err(format!(
            "o site respondeu {} para {caminho}",
            resposta.status
        ));
    }
    // Conferido **depois** do código: página de erro costuma vir em pedaços,
    // e "404" diz muito mais que "chunked". Num 200, o Caddy não faz isto
    // com arquivo estático; se um dia fizer, o erro diz o que mudou, em vez
    // de gravar os tamanhos dos pedaços no meio do executável e culpar o
    // resumo.
    if resposta.em_pedacos {
        return Err("o site respondeu em pedaços (chunked), que o agente não lê".into());
    }
    copiar_corpo(&recebido[inicio..], tls, resposta.tamanho, limite, saida)
        .map(|total| (total, resposta.modificado))
}

/// O resumo que o site publica agora para esta arquitetura.
fn resumo_publicado(origem: &Origem, nome: &str) -> Result<String, String> {
    resumo_e_data(origem, nome).map(|(resumo, _)| resumo)
}

/// O mesmo, e quando ele foi publicado.
fn resumo_e_data(origem: &Origem, nome: &str) -> Result<(String, Option<u64>), String> {
    let mut texto = Vec::new();
    let (_, publicado_em) = baixar_com_data(
        origem,
        &format!("/baixar/{nome}.sha256"),
        LIMITE_DO_RESUMO,
        &mut texto,
    )?;
    resumo_valido(&String::from_utf8_lossy(&texto))
        .map(|resumo| (resumo, publicado_em))
        .ok_or_else(|| "o site não publicou um resumo válido".to_string())
}

/// O que a verificação encontrou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Situacao {
    /// O arquivo em uso é o publicado.
    EmDia,
    /// O site tem outro, publicado depois deste.
    Disponivel,
    /// O site tem outro, mas de antes de este ser compilado: aqui está uma
    /// versão ainda não publicada, e ela fica.
    MaisNovoQueOSite,
    /// Este agente não se atualiza sozinho, e o texto diz por quê.
    NaoSeAplica(&'static str),
}

/// Compara os dois resumos e as duas datas. Pura, para o teste dizer o óbvio
/// em voz alta. Sem a data do site, vale só o resumo: melhor atualizar à toa
/// do que deixar alguém numa versão velha.
pub fn comparar(
    local: &str,
    publicado: &str,
    publicado_em: Option<u64>,
    compilado_em: u64,
) -> Situacao {
    if local.eq_ignore_ascii_case(publicado) {
        Situacao::EmDia
    } else if publicado_em.is_some_and(|p| p < compilado_em) {
        Situacao::MaisNovoQueOSite
    } else {
        Situacao::Disponivel
    }
}

/// Pergunta ao site se há versão nova.
pub fn verificar(backend: &str) -> Result<Situacao, String> {
    consultar(backend).map(|(situacao, _)| situacao)
}

/// Como `verificar`, e também o resumo publicado do executável (vazio quando
/// não se aplica).
fn consultar(backend: &str) -> Result<(Situacao, String), String> {
    let Some(nome) = nome_publicado() else {
        return Ok((
            Situacao::NaoSeAplica("não há versão publicada para este processador"),
            String::new(),
        ));
    };
    let Some(origem) = Origem::do_backend(backend) else {
        return Ok((
            Situacao::NaoSeAplica("o servidor configurado não usa HTTPS"),
            String::new(),
        ));
    };
    let Some(exe) = imp::exe_instalado_em_uso() else {
        // Rodando de fora da pasta de instalação: é quem desenvolve, ou o
        // arquivo recém-baixado antes de se instalar. Trocar o executável de
        // outra pasta não atualizaria o que sobe com o Windows.
        return Ok((
            Situacao::NaoSeAplica("este não é o Deskside instalado"),
            String::new(),
        ));
    };
    let local = resumo_de_arquivo(&exe)?;
    let do_executavel = nome_do_resumo_do_executavel().unwrap_or(nome);
    let (publicado, publicado_em) = resumo_e_data(&origem, do_executavel)?;
    let situacao = comparar(&local, &publicado, publicado_em, compilado_em());
    Ok((situacao, publicado))
}

/// Baixa, confere e passa a vez ao ajudante.
///
/// `Ok(())` quer dizer que o ajudante já está rodando e **quem chamou precisa
/// encerrar o processo agora**: o ajudante espera este agente sair para fazer
/// a troca.
pub fn aplicar(backend: &str) -> Result<(), String> {
    let nome = nome_publicado().ok_or("não há versão publicada para este processador")?;
    let origem = Origem::do_backend(backend).ok_or("o servidor configurado não usa HTTPS")?;
    let exe = imp::exe_instalado_em_uso().ok_or("este não é o Deskside instalado")?;
    // No Windows é a pasta do executável; no Mac, uma pasta de trabalho fora
    // do `.app` (ver o começo deste arquivo).
    let pasta = imp::pasta_instalada().ok_or("pasta de instalação desconhecida")?;
    let _ = std::fs::create_dir_all(&pasta);

    let novo = pasta.join(NOVO);
    let _ = std::fs::remove_file(&novo);
    let arquivo = std::fs::File::create(&novo)
        .map_err(|e| format!("não consegui gravar em {}: {e}", pasta.display()))?;
    let mut saida = ComResumo {
        dentro: std::io::BufWriter::new(arquivo),
        sha: Sha256::new(),
    };
    let baixou = baixar(
        &origem,
        &format!("/baixar/{nome}"),
        LIMITE_DO_EXE,
        &mut saida,
    )
    .and_then(|n| {
        saida
            .flush()
            .map(|_| n)
            .map_err(|e| format!("não gravei: {e}"))
    });
    let obtido = hex(&saida.sha.finalize());
    drop(saida.dentro);
    if let Err(e) = baixou {
        let _ = std::fs::remove_file(&novo);
        return Err(e);
    }

    // O resumo é buscado **depois** do executável. O script publica nessa
    // mesma ordem, então os dois só batem quando o executável baixado é
    // mesmo o que o resumo descreve — e um download no meio de uma
    // publicação é recusado, em vez de instalar a coisa errada.
    let esperado = resumo_publicado(&origem, nome)?;
    if obtido != esperado {
        let _ = std::fs::remove_file(&novo);
        return Err(
            "o arquivo baixado não confere com o publicado; tente de novo em instantes".into(),
        );
    }
    let do_executavel = match nome_do_resumo_do_executavel() {
        Some(n) if n != nome => resumo_publicado(&origem, n)?,
        _ => esperado.clone(),
    };
    if resumo_de_arquivo(&exe)? == do_executavel {
        let _ = std::fs::remove_file(&novo);
        return Err("este computador já está com a versão publicada".into());
    }

    crate::diario(&format!(
        "atualização baixada e conferida ({esperado}); passando ao ajudante"
    ));
    // Anotada antes da troca: se ela for desfeita, o agente velho que volta
    // não tenta de novo sozinho a mesma versão (ver `entrar_sozinha`).
    let _ = std::fs::create_dir_all(crate::config_dir());
    let _ = std::fs::write(arquivo_da_tentativa(), &do_executavel);
    imp::chamar_ajudante(&exe, &pasta)
}

/// Onde fica o resumo da última versão que o agente tentou instalar.
fn arquivo_da_tentativa() -> PathBuf {
    crate::config_dir().join(TENTATIVA)
}

/// Se a versão publicada entra sozinha agora.
///
/// Não com alguém controlando: o agente reinicia, e o celular ficaria sem
/// tela no meio do uso. E não uma versão que já foi tentada: tentada e ainda
/// não instalada quer dizer que ela não conectou e o ajudante devolveu a
/// velha — tentar de novo seria derrubar o computador a cada verificação.
/// Essa fica para o botão, e a próxima versão publicada volta a entrar
/// sozinha.
pub fn entrar_sozinha(controlando: bool, publicado: &str, tentada: Option<&str>) -> bool {
    !controlando && !tentada.is_some_and(|t| t.trim().eq_ignore_ascii_case(publicado))
}

/// Baixa, confere e sai para o ajudante trocar; só volta se der errado.
///
/// Bloqueia quem chama: o download leva segundos, então quem chama é sempre
/// uma thread feita para isto, nunca a da janela nem a da bandeja.
pub fn aplicar_e_sair(estado: &crate::gui::Compartilhado) -> Result<(), String> {
    use crate::gui::Atualizacao;
    let backend = match estado.lock() {
        Ok(mut e) => {
            // O botão e a verificação automática não podem atualizar juntos.
            if e.atualizacao == Atualizacao::Aplicando {
                return Err("a atualização já está em andamento".into());
            }
            e.atualizacao = Atualizacao::Aplicando;
            e.backend.clone()
        }
        Err(_) => return Err("estado interno indisponível".into()),
    };
    match aplicar(&backend) {
        Ok(()) => {
            crate::diario("saindo para o ajudante trocar o executável");
            crate::sair(0);
        }
        Err(e) => {
            crate::diario(&format!("atualização não aplicada: {e}"));
            if let Ok(mut s) = estado.lock() {
                s.atualizacao = Atualizacao::Falhou(e.clone());
            }
            Err(e)
        }
    }
}

/// Quanto tempo a conexão precisa durar, sem cair, para valer como prova.
pub const FIRMEZA_SECS: u64 = 10;

/// Conta há quanto tempo a conexão está de pé sem cair.
#[derive(Debug, Default)]
pub struct Firmeza {
    desde: Option<std::time::Instant>,
}

impl Firmeza {
    /// `true` quando a conexão já durou `FIRMEZA_SECS` seguidos. Uma queda
    /// zera a contagem: conectar e cair em laço não é versão que funciona.
    pub fn observar(&mut self, conectado: bool, agora: std::time::Instant) -> bool {
        if !conectado {
            self.desde = None;
            return false;
        }
        let desde = *self.desde.get_or_insert(agora);
        agora.duration_since(desde) >= std::time::Duration::from_secs(FIRMEZA_SECS)
    }
}

/// Grava a prova quando o agente novo conectar. Só existe no agente que o
/// ajudante subiu com `--atualizado`.
pub fn provar_quando_conectar(estado: crate::gui::Compartilhado) {
    let Some(pasta) = imp::pasta_instalada() else {
        return;
    };
    std::thread::Builder::new()
        .name("deskside-prova".into())
        .spawn(move || {
            let limite =
                std::time::Instant::now() + std::time::Duration::from_secs(PRAZO_DA_PROVA_SECS);
            let mut firmeza = Firmeza::default();
            while std::time::Instant::now() < limite {
                let conectado = estado.lock().map(|e| e.conectado).unwrap_or(false);
                if firmeza.observar(conectado, std::time::Instant::now()) {
                    let _ = std::fs::write(pasta.join(PROVA), b"ok");
                    crate::diario("versão nova conectada e firme; avisando o ajudante");
                    // O ajudante sai logo depois de ler a prova. Aí sim ele
                    // pode ser apagado.
                    std::thread::sleep(std::time::Duration::from_secs(15));
                    limpar_sobras();
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        })
        .ok();
}

/// Quanto esperar depois de subir para a primeira verificação.
///
/// No logon a rede e o disco estão disputados, e a atualização não tem pressa
/// nenhuma: é o momento em que o agente menos deve fazer coisas a mais.
const PRIMEIRA_VERIFICACAO_SECS: u64 = 2 * 60;
/// E de quanto em quanto tempo depois. Um computador que fica ligado a
/// semana toda também precisa descobrir a versão nova.
const ENTRE_VERIFICACOES_SECS: u64 = 6 * 60 * 60;
/// Com versão nova esperando alguém parar de controlar, a próxima olhada.
const COM_ALGUEM_CONTROLANDO_SECS: u64 = 10 * 60;

/// Pergunta ao site de tempos em tempos, deixa a resposta no estado da janela
/// e **instala sozinha** a versão nova quando ninguém está controlando (ver
/// `entrar_sozinha`). Quem cuida de um computador de longe não está lá para
/// clicar num botão; o botão continua, para quem está.
pub fn vigiar(estado: crate::gui::Compartilhado) {
    use crate::gui::Atualizacao;
    std::thread::Builder::new()
        .name("deskside-atualizacao".into())
        .spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(PRIMEIRA_VERIFICACAO_SECS));
            loop {
                let backend = estado.lock().map(|e| e.backend.clone()).unwrap_or_default();
                let mut publicado = String::new();
                let nova = match consultar(&backend) {
                    Ok((Situacao::Disponivel, p)) => {
                        publicado = p;
                        Some(Atualizacao::Disponivel)
                    }
                    Ok((Situacao::EmDia, _)) => {
                        // Uma linha a cada 6 horas: é o que separa "em dia"
                        // de "nem verificou" quando alguém olha o diário.
                        crate::diario("atualização: este computador está em dia");
                        Some(Atualizacao::Nenhuma)
                    }
                    Ok((Situacao::MaisNovoQueOSite, _)) => {
                        crate::diario(
                            "atualização: esta versão é mais nova que a do site; fica esta",
                        );
                        Some(Atualizacao::Nenhuma)
                    }
                    Ok((Situacao::NaoSeAplica(motivo), _)) => {
                        crate::diario(&format!("atualização automática desligada: {motivo}"));
                        return;
                    }
                    Err(e) => {
                        // Sem internet agora não quer dizer nada; tenta na
                        // próxima volta, sem incomodar ninguém.
                        crate::diario(&format!("não verifiquei atualização: {e}"));
                        None
                    }
                };
                if let (Some(nova), Ok(mut e)) = (nova, estado.lock()) {
                    // Uma atualização em andamento, ou uma falha que a pessoa
                    // ainda não viu, não são apagadas por uma verificação.
                    if matches!(
                        e.atualizacao,
                        Atualizacao::Nenhuma | Atualizacao::Disponivel
                    ) {
                        if nova == Atualizacao::Disponivel && e.atualizacao != nova {
                            crate::diario("há versão nova do Deskside no site");
                        }
                        e.atualizacao = nova;
                    }
                }
                let mut espera = ENTRE_VERIFICACOES_SECS;
                if !publicado.is_empty() {
                    let controlando = estado
                        .lock()
                        .map(|e| !e.controladores.is_empty())
                        .unwrap_or(true);
                    let tentada = std::fs::read_to_string(arquivo_da_tentativa()).ok();
                    if entrar_sozinha(controlando, &publicado, tentada.as_deref()) {
                        crate::diario("instalando a versão nova: ninguém está controlando");
                        // Dando certo, o processo sai aqui mesmo.
                        let _ = aplicar_e_sair(&estado);
                    } else if controlando {
                        espera = COM_ALGUEM_CONTROLANDO_SECS;
                    } else {
                        crate::diario(
                            "a versão publicada já foi tentada e desfeita; fica para o botão",
                        );
                    }
                }
                std::thread::sleep(std::time::Duration::from_secs(espera));
            }
        })
        .ok();
}

/// Apaga o que uma atualização terminada deixou.
///
/// **Nunca o `.old.exe`**: enquanto o agente novo está sendo posto à prova,
/// é ele que o ajudante devolveria ao lugar. Quem o apaga é o ajudante,
/// depois da prova.
pub fn limpar_sobras() {
    let Some(pasta) = imp::pasta_instalada() else {
        return;
    };
    for nome in [NOVO, FALHOU, AJUDANTE] {
        // Falhar é normal: o ajudante pode ainda estar de pé.
        let _ = std::fs::remove_file(pasta.join(nome));
    }
    // O `.app` desempacotado no Mac; no Windows a pasta não existe.
    let _ = std::fs::remove_dir_all(pasta.join(DESEMPACOTADO));
}

/// O que o ajudante faz. Chamado por `main` com o PID do agente velho.
pub fn executar_ajudante(pid_do_velho: u32) {
    imp::executar_ajudante(pid_do_velho);
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    const SYNCHRONIZE: u32 = 0x0010_0000;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(acesso: u32, herdar: i32, pid: u32) -> isize;
        fn WaitForSingleObject(handle: isize, ms: u32) -> u32;
        fn CloseHandle(handle: isize) -> i32;
    }

    pub fn pasta_instalada() -> Option<PathBuf> {
        let local = std::env::var_os("LOCALAPPDATA")?;
        Some(crate::setup::install_dir(Path::new(&local)))
    }

    /// O executável em uso, se ele for o instalado.
    pub fn exe_instalado_em_uso() -> Option<PathBuf> {
        let atual = std::env::current_exe().ok()?;
        let instalado = pasta_instalada()?.join(EXE);
        crate::setup::already_installed(&atual, &instalado).then_some(instalado)
    }

    /// Sobe um processo que sobrevive a quem o chamou.
    ///
    /// O agente sobe pela tarefa agendada do logon, e o Agendador de Tarefas
    /// põe seus processos num *job*. Pedir para sair do job é o que garante
    /// que o ajudante não morra junto com o agente velho; se o job não
    /// permitir, a criação falha e vai sem o pedido — hoje o agente já
    /// sobrevive ao `wscript` que o chamou, então o job não mata os filhos.
    fn lancar(exe: &Path, args: &[&str]) -> std::io::Result<Child> {
        use std::os::windows::process::CommandExt;
        Command::new(exe)
            .args(args)
            .creation_flags(CREATE_BREAKAWAY_FROM_JOB)
            .spawn()
            .or_else(|_| Command::new(exe).args(args).spawn())
    }

    pub fn chamar_ajudante(exe: &Path, pasta: &Path) -> Result<(), String> {
        let ajudante = pasta.join(AJUDANTE);
        let _ = std::fs::remove_file(&ajudante);
        std::fs::copy(exe, &ajudante).map_err(|e| format!("não preparei o ajudante: {e}"))?;
        let pid = std::process::id().to_string();
        lancar(&ajudante, &[ARG_APLICAR, &pid])
            .map_err(|e| format!("não consegui chamar o ajudante: {e}"))?;
        Ok(())
    }

    fn esperar_sair(pid: u32, prazo: Duration) {
        let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
        if handle == 0 {
            // Já saiu (ou nunca existiu): nada a esperar.
            return;
        }
        unsafe {
            WaitForSingleObject(handle, prazo.as_millis() as u32);
            CloseHandle(handle);
        }
    }

    /// Renomeia com paciência. Um antivírus examinando o arquivo recém-baixado
    /// segura ele por alguns instantes, e desistir na primeira recusa
    /// abortaria uma atualização boa.
    fn renomear(de: &Path, para: &Path) -> std::io::Result<()> {
        let mut tentativas = 0;
        loop {
            match std::fs::rename(de, para) {
                Ok(()) => return Ok(()),
                Err(e) if tentativas >= 40 => return Err(e),
                Err(_) => {
                    tentativas += 1;
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        }
    }

    pub fn executar_ajudante(pid_do_velho: u32) {
        let Some(pasta) = pasta_instalada() else {
            return;
        };
        let (exe, novo, velho) = (pasta.join(EXE), pasta.join(NOVO), pasta.join(VELHO));
        let (falhou, prova) = (pasta.join(FALHOU), pasta.join(PROVA));
        let diario = |t: &str| crate::diario(&format!("atualizador: {t}"));

        esperar_sair(pid_do_velho, Duration::from_secs(30));

        let _ = std::fs::remove_file(&velho);
        let _ = std::fs::remove_file(&prova);
        if let Err(e) = renomear(&exe, &velho) {
            diario(&format!(
                "não tirei o executável velho do lugar ({e}); nada mudou"
            ));
            let _ = lancar(&exe, &[]);
            return;
        }
        if let Err(e) = renomear(&novo, &exe) {
            diario(&format!("não pus o novo no lugar ({e}); voltando o velho"));
            let _ = renomear(&velho, &exe);
            let _ = lancar(&exe, &[]);
            return;
        }

        let mut filho = match lancar(&exe, &[ARG_ATUALIZADO]) {
            Ok(f) => f,
            Err(e) => {
                diario(&format!("o novo não abriu ({e}); voltando o velho"));
                desfazer(&exe, &velho, &falhou, None);
                return;
            }
        };

        let limite = Instant::now() + Duration::from_secs(PRAZO_DA_PROVA_SECS);
        while Instant::now() < limite {
            if prova.exists() {
                let _ = std::fs::remove_file(&prova);
                let _ = std::fs::remove_file(&velho);
                diario("versão nova no ar");
                return;
            }
            if let Ok(Some(saida)) = filho.try_wait() {
                diario(&format!(
                    "o novo encerrou sozinho ({saida}); voltando o velho"
                ));
                desfazer(&exe, &velho, &falhou, None);
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        diario(&format!(
            "o novo não conectou em {PRAZO_DA_PROVA_SECS}s; voltando o velho"
        ));
        desfazer(&exe, &velho, &falhou, Some(filho));
    }

    fn desfazer(exe: &Path, velho: &Path, falhou: &Path, filho: Option<Child>) {
        if let Some(mut f) = filho {
            let _ = f.kill();
            let _ = f.wait();
        }
        let _ = std::fs::remove_file(falhou);
        let _ = renomear(exe, falhou);
        match renomear(velho, exe) {
            Ok(()) => {
                let _ = lancar(exe, &[]);
            }
            Err(e) => crate::diario(&format!(
                "atualizador: não devolvi o velho ({e}); reinstale pelo site"
            )),
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::time::{Duration, Instant};

    extern "C" {
        fn kill(pid: i32, sinal: i32) -> i32;
    }

    /// A pasta de trabalho da atualização, fora do `.app`.
    pub fn pasta_instalada() -> Option<PathBuf> {
        Some(crate::config_dir().join("atualizacao"))
    }

    /// O `.app` de onde este executável roda, se ele for uma instalação de
    /// verdade (e não o arquivo baixado, ver `setup::lugar_provisorio`).
    fn pacote_de(exe: &Path) -> Option<PathBuf> {
        let pacote = exe.ancestors().nth(3)?;
        (pacote.extension()? == "app").then(|| pacote.to_path_buf())
    }

    pub fn exe_instalado_em_uso() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
        if crate::setup::lugar_provisorio(&exe) {
            return None;
        }
        pacote_de(&exe).map(|_| exe)
    }

    /// Copia este executável para fora do pacote e o chama como ajudante.
    ///
    /// Num grupo de processos próprio: o `launchd` encerra o grupo inteiro do
    /// agente quando ele sai, e o ajudante precisa sobreviver a isso — sair é
    /// justamente o que o agente faz logo depois de chamá-lo.
    pub fn chamar_ajudante(exe: &Path, pasta: &Path) -> Result<(), String> {
        let pacote = pacote_de(exe).ok_or("o Deskside não está dentro de um .app")?;
        std::fs::write(pasta.join(DESTINO), pacote.to_string_lossy().as_bytes())
            .map_err(|e| format!("não preparei o ajudante: {e}"))?;
        let ajudante = pasta.join(AJUDANTE);
        let _ = std::fs::remove_file(&ajudante);
        std::fs::copy(exe, &ajudante).map_err(|e| format!("não preparei o ajudante: {e}"))?;
        let pid = std::process::id().to_string();
        Command::new(&ajudante)
            .args([ARG_APLICAR, &pid])
            .process_group(0)
            .spawn()
            .map_err(|e| format!("não consegui chamar o ajudante: {e}"))?;
        Ok(())
    }

    fn vivo(pid: i32) -> bool {
        unsafe { kill(pid, 0) == 0 }
    }

    fn esperar_sair(pid: u32, prazo: Duration) {
        let limite = Instant::now() + prazo;
        while vivo(pid as i32) && Instant::now() < limite {
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Um comando do sistema que precisa dar certo.
    fn rodar(programa: &str, args: &[&str]) -> Result<(), String> {
        let saida = Command::new(programa)
            .args(args)
            .output()
            .map_err(|e| format!("{programa} não rodou: {e}"))?;
        if saida.status.success() {
            Ok(())
        } else {
            Err(format!(
                "{programa}: {}",
                String::from_utf8_lossy(&saida.stderr).trim()
            ))
        }
    }

    /// Abre o `.app` como se a pessoa tivesse clicado nele.
    fn abrir(pacote: &Path, args: &[&str]) {
        let mut c = Command::new("/usr/bin/open");
        c.arg("-n").arg(pacote);
        if !args.is_empty() {
            c.arg("--args").args(args);
        }
        if let Err(e) = c.spawn() {
            crate::diario(&format!("atualizador: não abri {} ({e})", pacote.display()));
        }
    }

    /// Encerra o agente que roda de dentro deste pacote, se houver.
    fn encerrar(pacote: &Path) {
        let exe = pacote.join("Contents/MacOS/deskside-agent");
        let _ = Command::new("/usr/bin/pkill")
            .args(["-f", &exe.to_string_lossy()])
            .status();
        std::thread::sleep(Duration::from_secs(1));
    }

    pub fn executar_ajudante(pid_do_velho: u32) {
        let Some(pasta) = pasta_instalada() else {
            return;
        };
        let diario = |t: &str| crate::diario(&format!("atualizador: {t}"));
        let Ok(destino) = std::fs::read_to_string(pasta.join(DESTINO)) else {
            diario("não sei qual Deskside trocar; nada mudou");
            return;
        };
        let pacote = PathBuf::from(destino.trim());
        let velho = pacote.with_file_name("Deskside.old.app");
        let (zip, prova) = (pasta.join(NOVO), pasta.join(PROVA));
        let desempacotado = pasta.join(DESEMPACOTADO);

        esperar_sair(pid_do_velho, Duration::from_secs(30));

        // 1. Abre o `.zip` e confere a assinatura do que veio. O resumo já
        //    garantiu que é o arquivo publicado; isto garante que ele está
        //    inteiro e que o Mac vai aceitar abri-lo.
        let _ = std::fs::remove_dir_all(&desempacotado);
        let novo = desempacotado.join("Deskside.app");
        let preparado = rodar(
            "/usr/bin/ditto",
            &[
                "-x",
                "-k",
                &zip.to_string_lossy(),
                &desempacotado.to_string_lossy(),
            ],
        )
        .and_then(|_| {
            rodar(
                "/usr/bin/codesign",
                &["--verify", "--deep", "--strict", &novo.to_string_lossy()],
            )
        });
        if let Err(e) = preparado {
            diario(&format!("o pacote baixado não serve ({e}); nada mudou"));
            abrir(&pacote, &[]);
            return;
        }

        // 2. O velho de lado, o novo no lugar. O velho fica na mesma pasta
        //    para a troca ser um renomear, que não falha pela metade.
        let _ = std::fs::remove_dir_all(&velho);
        let _ = std::fs::remove_file(&prova);
        if let Err(e) = std::fs::rename(&pacote, &velho) {
            diario(&format!(
                "não tirei o Deskside velho do lugar ({e}); nada mudou"
            ));
            abrir(&pacote, &[]);
            return;
        }
        if let Err(e) = rodar(
            "/usr/bin/ditto",
            &[&novo.to_string_lossy(), &pacote.to_string_lossy()],
        ) {
            diario(&format!("não pus o novo no lugar ({e}); voltando o velho"));
            let _ = std::fs::remove_dir_all(&pacote);
            let _ = std::fs::rename(&velho, &pacote);
            abrir(&pacote, &[]);
            return;
        }

        // 3. Sobe o novo e espera a prova.
        abrir(&pacote, &[ARG_ATUALIZADO]);
        let limite = Instant::now() + Duration::from_secs(PRAZO_DA_PROVA_SECS);
        while Instant::now() < limite {
            if prova.exists() {
                let _ = std::fs::remove_file(&prova);
                let _ = std::fs::remove_dir_all(&velho);
                let _ = std::fs::remove_dir_all(&desempacotado);
                let _ = std::fs::remove_file(&zip);
                diario("versão nova no ar");
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }

        // 4. Sem prova: o velho volta.
        diario(&format!(
            "o novo não conectou em {PRAZO_DA_PROVA_SECS}s; voltando o velho"
        ));
        encerrar(&pacote);
        let _ = std::fs::remove_dir_all(&pacote);
        match std::fs::rename(&velho, &pacote) {
            Ok(()) => abrir(&pacote, &[]),
            Err(e) => diario(&format!(
                "não devolvi o velho ({e}); ele está em {}",
                velho.display()
            )),
        }
    }
}

/// No Linux: a mesma troca do Windows, na pasta da instalação
/// (`~/.local/share/deskside`). Um executável em uso pode ser renomeado, e o
/// arquivo baixado precisa só da permissão de executar.
#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    extern "C" {
        fn kill(pid: i32, sinal: i32) -> i32;
    }

    fn lugares() -> Option<crate::setup::LugaresLinux> {
        let casa = std::env::var_os("HOME")?;
        let dados = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        Some(crate::setup::lugares_linux(
            Path::new(&casa),
            dados.as_deref(),
            config.as_deref(),
        ))
    }

    pub fn pasta_instalada() -> Option<PathBuf> {
        lugares().map(|l| l.pasta)
    }

    /// O executável em uso, se ele for o instalado (e não o da pasta onde o
    /// `.tar.gz` foi aberto).
    pub fn exe_instalado_em_uso() -> Option<PathBuf> {
        let atual = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
        let instalado = lugares()?.exe;
        (std::fs::canonicalize(&instalado).ok()? == atual).then_some(instalado)
    }

    /// Sobe um processo que sobrevive a quem o chamou: num grupo próprio, sem
    /// herdar o terminal.
    fn lancar(exe: &Path, args: &[&str]) -> std::io::Result<Child> {
        Command::new(exe)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
    }

    pub fn chamar_ajudante(exe: &Path, pasta: &Path) -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        let permissao = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(pasta.join(NOVO), permissao)
            .map_err(|e| format!("não marquei o novo como executável: {e}"))?;
        let ajudante = pasta.join(AJUDANTE);
        let _ = std::fs::remove_file(&ajudante);
        std::fs::copy(exe, &ajudante).map_err(|e| format!("não preparei o ajudante: {e}"))?;
        let pid = std::process::id().to_string();
        lancar(&ajudante, &[ARG_APLICAR, &pid])
            .map_err(|e| format!("não consegui chamar o ajudante: {e}"))?;
        Ok(())
    }

    fn esperar_sair(pid: u32, prazo: Duration) {
        let limite = Instant::now() + prazo;
        while unsafe { kill(pid as i32, 0) } == 0 && Instant::now() < limite {
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    pub fn executar_ajudante(pid_do_velho: u32) {
        let Some(pasta) = pasta_instalada() else {
            return;
        };
        let (exe, novo, velho) = (pasta.join(EXE_LINUX), pasta.join(NOVO), pasta.join(VELHO));
        let (falhou, prova) = (pasta.join(FALHOU), pasta.join(PROVA));
        let diario = |t: &str| crate::diario(&format!("atualizador: {t}"));

        esperar_sair(pid_do_velho, Duration::from_secs(30));

        let _ = std::fs::remove_file(&velho);
        let _ = std::fs::remove_file(&prova);
        if let Err(e) = std::fs::rename(&exe, &velho) {
            diario(&format!(
                "não tirei o executável velho do lugar ({e}); nada mudou"
            ));
            let _ = lancar(&exe, &[]);
            return;
        }
        if let Err(e) = std::fs::rename(&novo, &exe) {
            diario(&format!("não pus o novo no lugar ({e}); voltando o velho"));
            let _ = std::fs::rename(&velho, &exe);
            let _ = lancar(&exe, &[]);
            return;
        }

        let mut filho = match lancar(&exe, &[ARG_ATUALIZADO]) {
            Ok(f) => f,
            Err(e) => {
                diario(&format!("o novo não abriu ({e}); voltando o velho"));
                desfazer(&exe, &velho, &falhou, None);
                return;
            }
        };

        let limite = Instant::now() + Duration::from_secs(PRAZO_DA_PROVA_SECS);
        while Instant::now() < limite {
            if prova.exists() {
                let _ = std::fs::remove_file(&prova);
                let _ = std::fs::remove_file(&velho);
                diario("versão nova no ar");
                return;
            }
            if let Ok(Some(saida)) = filho.try_wait() {
                diario(&format!(
                    "o novo encerrou sozinho ({saida}); voltando o velho"
                ));
                desfazer(&exe, &velho, &falhou, None);
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        diario(&format!(
            "o novo não conectou em {PRAZO_DA_PROVA_SECS}s; voltando o velho"
        ));
        desfazer(&exe, &velho, &falhou, Some(filho));
    }

    fn desfazer(exe: &Path, velho: &Path, falhou: &Path, filho: Option<Child>) {
        if let Some(mut f) = filho {
            let _ = f.kill();
            let _ = f.wait();
        }
        let _ = std::fs::remove_file(falhou);
        let _ = std::fs::rename(exe, falhou);
        match std::fs::rename(velho, exe) {
            Ok(()) => {
                let _ = lancar(exe, &[]);
            }
            Err(e) => crate::diario(&format!(
                "atualizador: não devolvi o velho ({e}); reinstale pelo site"
            )),
        }
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod imp {
    use super::*;

    pub fn pasta_instalada() -> Option<PathBuf> {
        None
    }

    pub fn exe_instalado_em_uso() -> Option<PathBuf> {
        None
    }

    pub fn chamar_ajudante(_exe: &Path, _pasta: &Path) -> Result<(), String> {
        Err("atualização automática não existe neste sistema".into())
    }

    pub fn executar_ajudante(_pid: u32) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cada_processador_recebe_o_seu_executavel() {
        // Os nomes de `scripts/lib-arquitetura.ps1`. Um ARM64 que baixasse o
        // x64 funcionaria emulado e mais lento, sem ninguém perceber por quê.
        let nome = nome_publicado();
        if cfg!(target_os = "macos") {
            // Universal: o mesmo pacote para Apple Silicon e Intel.
            assert_eq!(nome, Some("Deskside-mac.zip"));
            assert_eq!(nome_do_resumo_do_executavel(), Some("Deskside-mac-agente"));
        } else if cfg!(target_os = "linux") {
            // Os nomes de `scripts/publicar-linux.sh`.
            let esperado = if cfg!(target_arch = "x86_64") {
                "Deskside-linux-x86_64-agente"
            } else {
                "Deskside-linux-aarch64-agente"
            };
            assert_eq!(nome, Some(esperado));
            assert_eq!(nome_do_resumo_do_executavel(), nome);
        } else if cfg!(target_arch = "x86_64") {
            assert_eq!(nome, Some("Deskside.exe"));
            assert_eq!(nome_do_resumo_do_executavel(), nome);
        } else if cfg!(target_arch = "aarch64") {
            assert_eq!(nome, Some("Deskside-ARM64.exe"));
        }
    }

    #[test]
    fn versao_nova_entra_sozinha_so_sem_ninguem_controlando_e_uma_vez() {
        let nova = "ab".repeat(32);
        assert!(entrar_sozinha(false, &nova, None));
        // Alguém usando o computador pelo celular: espera.
        assert!(!entrar_sozinha(true, &nova, None));
        // Já tentada e desfeita: não derruba o computador de novo.
        assert!(!entrar_sozinha(false, &nova, Some(&nova)));
        // Como o arquivo é gravado e lido: com quebra de linha, maiúsculas.
        assert!(!entrar_sozinha(
            false,
            &nova,
            Some(&format!("{}\n", nova.to_uppercase()))
        ));
        // Uma versão publicada depois da que falhou volta a entrar sozinha.
        assert!(entrar_sozinha(false, &nova, Some(&"cd".repeat(32))));
    }

    #[test]
    fn o_site_e_o_mesmo_servidor_do_backend() {
        assert_eq!(
            Origem::do_backend("wss://deskside.com.br/ws/agent"),
            Some(Origem {
                host: "deskside.com.br".into(),
                porta: 443
            })
        );
        assert_eq!(
            Origem::do_backend("wss://Exemplo.com:8443/ws/agent?x=1"),
            Some(Origem {
                host: "exemplo.com".into(),
                porta: 8443
            })
        );
    }

    #[test]
    fn sem_tls_nao_ha_atualizacao() {
        // Um executável por texto puro é o computador de presente para quem
        // estiver no meio da rede.
        assert_eq!(Origem::do_backend("ws://127.0.0.1:8000/ws/agent"), None);
        assert_eq!(Origem::do_backend("https://deskside.com.br"), None);
        assert_eq!(Origem::do_backend("wss://usuario@deskside.com.br/ws"), None);
        assert_eq!(Origem::do_backend("wss://deskside.com.br:x/ws"), None);
        assert_eq!(Origem::do_backend("wss:///ws"), None);
    }

    #[test]
    fn o_pedido_e_http_1_1_e_nao_aceita_compressao() {
        let o = Origem {
            host: "deskside.com.br".into(),
            porta: 443,
        };
        let p = o.pedido("/baixar/Deskside.exe.sha256");
        assert!(
            p.starts_with("GET /baixar/Deskside.exe.sha256 HTTP/1.1\r\n"),
            "{p}"
        );
        assert!(p.contains("\r\nHost: deskside.com.br\r\n"), "{p}");
        assert!(p.contains("Accept-Encoding: identity"), "{p}");
        assert!(p.ends_with("\r\n\r\n"));

        let fora = Origem {
            host: "x.com".into(),
            porta: 8443,
        };
        assert!(fora.pedido("/").contains("Host: x.com:8443\r\n"));
    }

    #[test]
    fn cabecalho_incompleto_pede_mais() {
        assert_eq!(
            ler_cabecalho(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n"),
            Ok(None)
        );
    }

    #[test]
    fn cabecalho_inteiro_diz_onde_o_corpo_comeca() {
        let bytes = b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\nServer: x\r\n\r\nabcde";
        let (r, inicio) = ler_cabecalho(bytes).unwrap().unwrap();
        assert_eq!(
            r,
            Resposta {
                status: 200,
                tamanho: Some(5),
                em_pedacos: false,
                modificado: None,
            }
        );
        assert_eq!(&bytes[inicio..], b"abcde");
    }

    #[test]
    fn outros_codigos_e_respostas_sem_tamanho() {
        let (r, _) = ler_cabecalho(b"HTTP/1.0 404 Not Found\r\n\r\n")
            .unwrap()
            .unwrap();
        assert_eq!(
            r,
            Resposta {
                status: 404,
                tamanho: None,
                em_pedacos: false,
                modificado: None,
            }
        );
    }

    #[test]
    fn resposta_estranha_e_recusada() {
        assert!(ler_cabecalho(b"SSH-2.0-OpenSSH\r\n\r\n").is_err());
        assert!(ler_cabecalho(b"HTTP/1.1 200 OK\r\nContent-Length: dez\r\n\r\n").is_err());
    }

    #[test]
    fn resposta_em_pedacos_e_marcada() {
        let (r, _) = ler_cabecalho(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
            .unwrap()
            .unwrap();
        assert!(r.em_pedacos);
    }

    #[test]
    fn corpo_com_tamanho_para_no_tamanho() {
        let mut saida = Vec::new();
        let n = copiar_corpo(b"abc", &b"defXYZ"[..], Some(6), 100, &mut saida).unwrap();
        assert_eq!((n, saida.as_slice()), (6, &b"abcdef"[..]));
    }

    #[test]
    fn corpo_que_chega_pela_metade_e_erro() {
        let mut saida = Vec::new();
        let erro = copiar_corpo(b"abc", &b""[..], Some(10), 100, &mut saida).unwrap_err();
        assert!(erro.contains("3 de 10"), "{erro}");
    }

    #[test]
    fn corpo_sem_tamanho_vai_ate_a_conexao_fechar() {
        let mut saida = Vec::new();
        let n = copiar_corpo(b"ab", &b"cd"[..], None, 100, &mut saida).unwrap();
        assert_eq!((n, saida.as_slice()), (4, &b"abcd"[..]));
    }

    #[test]
    fn corpo_grande_demais_e_recusado() {
        let mut saida = Vec::new();
        assert!(copiar_corpo(b"", &b""[..], Some(101), 100, &mut saida).is_err());
        assert!(copiar_corpo(b"abcdef", &b""[..], None, 4, &mut saida).is_err());
    }

    #[test]
    fn o_resumo_publicado_tolera_o_que_arquivo_de_texto_traz() {
        let r = "a".repeat(64);
        assert_eq!(resumo_valido(&r), Some(r.clone()));
        assert_eq!(
            resumo_valido(&format!("\u{feff}{}\r\n", r.to_uppercase())),
            Some(r)
        );
    }

    #[test]
    fn o_que_nao_e_resumo_nao_anuncia_atualizacao() {
        // Uma página de erro em HTML comparada com um resumo daria "diferente",
        // e o agente ofereceria uma atualização que não existe.
        for ruim in ["", "<html>404</html>", &"a".repeat(63), &"g".repeat(64)] {
            assert_eq!(resumo_valido(ruim), None, "{ruim:?}");
        }
    }

    #[test]
    fn o_resumo_e_o_sha256_de_sempre() {
        // O mesmo que o `Get-FileHash` do PowerShell dá para "abc".
        assert_eq!(
            resumo_de(&b"abc"[..]).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn o_resumo_durante_a_gravacao_bate_com_o_do_arquivo() {
        let mut saida = ComResumo {
            dentro: Vec::new(),
            sha: Sha256::new(),
        };
        saida.write_all(b"abc").unwrap();
        assert_eq!(hex(&saida.sha.finalize()), resumo_de(&b"abc"[..]).unwrap());
    }

    #[test]
    fn so_resumo_diferente_e_atualizacao() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let maiusculo = a.to_uppercase();
        assert_eq!(comparar(&a, &maiusculo, Some(5), 10), Situacao::EmDia);
        // Publicada depois desta compilação, ou sem data: é atualização.
        assert_eq!(comparar(&a, &b, Some(20), 10), Situacao::Disponivel);
        assert_eq!(comparar(&a, &b, Some(10), 10), Situacao::Disponivel);
        assert_eq!(comparar(&a, &b, None, 10), Situacao::Disponivel);
        // Publicada antes: aqui está uma versão de teste, e ela fica.
        assert_eq!(comparar(&a, &b, Some(9), 10), Situacao::MaisNovoQueOSite);
    }

    #[test]
    fn le_a_data_do_cabecalho() {
        assert_eq!(data_http("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        // O exemplo da própria norma (RFC 9110).
        assert_eq!(
            data_http("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(784_111_777)
        );
        // Ano bissexto, dos dois lados do dia 29.
        assert_eq!(
            data_http("Thu, 29 Feb 2024 12:00:00 GMT"),
            Some(1_709_208_000)
        );
        assert_eq!(
            data_http("Fri, 01 Mar 2024 00:00:00 GMT"),
            Some(1_709_251_200)
        );
        for ruim in [
            "",
            "ontem",
            "Thu, 24 Dez 2026 01:57:18 GMT",
            "Thu, 24 Dec 2026 01:57 GMT",
        ] {
            assert_eq!(data_http(ruim), None, "{ruim:?}");
        }
        let (r, _) = ler_cabecalho(
            b"HTTP/1.1 200 OK\r\nLast-Modified: Sun, 06 Nov 1994 08:49:37 GMT\r\n\r\n",
        )
        .unwrap()
        .unwrap();
        assert_eq!(r.modificado, Some(784_111_777));
    }

    #[test]
    fn a_data_da_compilacao_vai_no_executavel() {
        let agora = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        // Depois de 24/12/2026, quando isto foi escrito, e nunca no futuro.
        assert!((1_798_070_400..=agora).contains(&compilado_em()));
    }

    #[test]
    fn so_conexao_que_dura_vale_como_prova() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let s = |n| t0 + Duration::from_secs(n);
        let mut f = Firmeza::default();
        assert!(!f.observar(false, s(0)));
        assert!(!f.observar(true, s(1)));
        assert!(!f.observar(true, s(10)));
        // Caiu: a contagem recomeça do zero.
        assert!(!f.observar(false, s(10)));
        assert!(!f.observar(true, s(12)));
        assert!(!f.observar(true, s(21)));
        assert!(f.observar(true, s(22)));
    }

    #[test]
    fn a_prova_cabe_no_prazo_do_ajudante() {
        // Com folga para conectar: a reconexão do agente começa em segundos.
        const { assert!(FIRMEZA_SECS * 3 < PRAZO_DA_PROVA_SECS) };
    }

    #[test]
    fn a_desinstalacao_conhece_todas_as_sobras() {
        for nome in [NOVO, VELHO, FALHOU, AJUDANTE, PROVA] {
            assert!(SOBRAS.contains(&nome), "{nome}");
        }
        // E nenhuma delas é o executável instalado.
        assert!(!SOBRAS.contains(&EXE));
    }
}
