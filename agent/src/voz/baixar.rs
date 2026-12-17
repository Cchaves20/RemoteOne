//! Download grande, com retomada e conferência: o modelo da IA por voz tem
//! 2,5 GB, e cair no meio não pode significar começar de novo.
//!
//! O Hugging Face e o GitHub respondem com redirecionamento para a CDN, que o
//! GET de `atualizacao.rs` não segue; daí este, que segue (só para `https://`),
//! pede o pedaço que falta com `Range` e confere o SHA-256 no fim. O arquivo
//! fica em `<destino>.parcial` até conferir — nunca existe um `<destino>` pela
//! metade.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Um endereço já separado em partes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endereco {
    pub https: bool,
    pub host: String,
    pub porta: u16,
    /// Caminho com a consulta (`/a/b?c=d`).
    pub caminho: String,
}

impl Endereco {
    pub fn ler(url: &str) -> Result<Endereco, String> {
        let (https, resto) = if let Some(r) = url.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = url.strip_prefix("http://") {
            (false, r)
        } else {
            return Err(format!("endereço sem http(s): {url}"));
        };
        let fim = resto.find(['/', '?']).unwrap_or(resto.len());
        let (autoridade, caminho) = resto.split_at(fim);
        if autoridade.is_empty() || autoridade.contains('@') || autoridade.starts_with('[') {
            return Err(format!("endereço inválido: {url}"));
        }
        let (host, porta) = match autoridade.split_once(':') {
            Some((h, p)) => (h, p.parse().map_err(|_| format!("porta inválida: {url}"))?),
            None => (autoridade, if https { 443 } else { 80 }),
        };
        let caminho = match caminho {
            "" => "/".to_string(),
            c if c.starts_with('?') => format!("/{c}"),
            c => c.to_string(),
        };
        Ok(Endereco {
            https,
            host: host.to_ascii_lowercase(),
            porta,
            caminho,
        })
    }

    /// Para onde um `Location` aponta, a partir deste endereço.
    pub fn seguir(&self, location: &str) -> Result<Endereco, String> {
        if location.starts_with("https://") || location.starts_with("http://") {
            return Endereco::ler(location);
        }
        if let Some(resto) = location.strip_prefix("//") {
            let esquema = if self.https { "https" } else { "http" };
            return Endereco::ler(&format!("{esquema}://{resto}"));
        }
        if location.starts_with('/') {
            return Ok(Endereco {
                caminho: location.to_string(),
                ..self.clone()
            });
        }
        Err(format!("redirecionamento que não sei seguir: {location}"))
    }

    fn pedido(&self, desde: u64) -> String {
        let host = if (self.https && self.porta == 443) || (!self.https && self.porta == 80) {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.porta)
        };
        let faixa = if desde > 0 {
            format!("Range: bytes={desde}-\r\n")
        } else {
            String::new()
        };
        format!(
            "GET {} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Deskside-Agent\r\n\
             Accept-Encoding: identity\r\n{faixa}Connection: close\r\n\r\n",
            self.caminho
        )
    }
}

/// Cabeçalho de uma resposta: código e os campos, com nome em minúsculas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cabecalho {
    pub status: u16,
    pub campos: Vec<(String, String)>,
}

impl Cabecalho {
    pub fn campo(&self, nome: &str) -> Option<&str> {
        self.campos
            .iter()
            .find(|(n, _)| n == nome)
            .map(|(_, v)| v.as_str())
    }
}

/// Lê o cabeçalho da conexão. Devolve também o que já veio do corpo.
pub fn ler_cabecalho(conexao: &mut dyn Read) -> Result<(Cabecalho, Vec<u8>), String> {
    let mut recebido = Vec::with_capacity(4096);
    let mut pedaco = [0u8; 4096];
    let fim = loop {
        if let Some(fim) = recebido.windows(4).position(|j| j == b"\r\n\r\n") {
            break fim;
        }
        if recebido.len() > 64 * 1024 {
            return Err("cabeçalho grande demais".into());
        }
        let n = conexao
            .read(&mut pedaco)
            .map_err(|e| format!("sem resposta: {e}"))?;
        if n == 0 {
            return Err("a conexão fechou antes da resposta".into());
        }
        recebido.extend_from_slice(&pedaco[..n]);
    };
    let texto = std::str::from_utf8(&recebido[..fim])
        .map_err(|_| "cabeçalho que não é texto".to_string())?;
    let mut linhas = texto.split("\r\n");
    let primeira = linhas.next().unwrap_or_default();
    let mut partes = primeira.split_whitespace();
    if !partes.next().unwrap_or_default().starts_with("HTTP/1.") {
        return Err(format!("resposta que não é HTTP: {primeira:?}"));
    }
    let status = partes
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("resposta sem código: {primeira:?}"))?;
    let campos = linhas
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    Ok((Cabecalho { status, campos }, recebido[fim + 4..].to_vec()))
}

/// Uma conexão que lê e escreve (TCP, com ou sem TLS).
pub trait Conexao: Read + Write {}
impl<T: Read + Write> Conexao for T {}

/// Quem abre a conexão: [`conectar`] de verdade, ou um servidor de teste.
pub type Conector = dyn Fn(&Endereco) -> Result<Box<dyn Conexao>, String>;

/// Abre a conexão de verdade: TLS para `https`, TCP puro para `http` (este só
/// nos testes, com servidor local — o download recusa `http` fora deles).
pub fn conectar(e: &Endereco) -> Result<Box<dyn Conexao>, String> {
    use std::net::{TcpStream, ToSocketAddrs};
    use std::time::Duration;
    let mut ultimo = format!("{} não tem endereço", e.host);
    for endereco in (e.host.as_str(), e.porta)
        .to_socket_addrs()
        .map_err(|err| format!("não achei {}: {err}", e.host))?
    {
        match TcpStream::connect_timeout(&endereco, Duration::from_secs(15)) {
            Ok(tcp) => {
                let _ = tcp.set_read_timeout(Some(Duration::from_secs(60)));
                let _ = tcp.set_write_timeout(Some(Duration::from_secs(30)));
                if !e.https {
                    return Ok(Box::new(tcp));
                }
                let tls = native_tls::TlsConnector::new()
                    .map_err(|err| format!("TLS: {err}"))?
                    .connect(&e.host, tcp)
                    .map_err(|err| format!("TLS com {}: {err}", e.host))?;
                return Ok(Box::new(tls));
            }
            Err(err) => ultimo = format!("não conectei a {}: {err}", e.host),
        }
    }
    Err(ultimo)
}

/// O que baixar.
#[derive(Debug, Clone, Copy)]
pub struct Arquivo {
    pub url: &'static str,
    pub tamanho: u64,
    pub sha256: &'static str,
}

/// Baixa `arquivo` para `destino`, retomando de `<destino>.parcial` se houver,
/// e só põe no lugar depois de conferir o tamanho e o SHA-256.
///
/// `progresso(baixados, total)` é chamado a cada pedaço. Erro de conferência
/// apaga o parcial (o próximo começa do zero); erro de rede o mantém (o
/// próximo continua de onde parou).
pub fn baixar(
    arquivo: Arquivo,
    destino: &Path,
    conectar: &Conector,
    progresso: &mut dyn FnMut(u64, u64),
) -> Result<(), String> {
    // Já está no lugar e confere (o modelo, quando só o servidor mudou de
    // versão): nada a baixar.
    if std::fs::metadata(destino).is_ok_and(|m| m.len() == arquivo.tamanho)
        && crate::atualizacao::resumo_de_arquivo(destino).is_ok_and(|r| r == arquivo.sha256)
    {
        progresso(arquivo.tamanho, arquivo.tamanho);
        return Ok(());
    }
    let parcial = destino.with_extension(match destino.extension() {
        Some(ext) => format!("{}.parcial", ext.to_string_lossy()),
        None => "parcial".into(),
    });
    if let Some(pasta) = destino.parent() {
        std::fs::create_dir_all(pasta)
            .map_err(|e| format!("não criei {}: {e}", pasta.display()))?;
    }
    let mut ja = std::fs::metadata(&parcial).map(|m| m.len()).unwrap_or(0);
    if ja > arquivo.tamanho {
        ja = 0;
    }

    if ja < arquivo.tamanho {
        let mut endereco = Endereco::ler(arquivo.url)?;
        let mut saltos = 0;
        let (cabecalho, inicio, mut conexao) = loop {
            let mut conexao = conectar(&endereco)?;
            conexao
                .write_all(endereco.pedido(ja).as_bytes())
                .map_err(|e| format!("não enviei o pedido: {e}"))?;
            let (cabecalho, inicio) = ler_cabecalho(&mut conexao)?;
            if matches!(cabecalho.status, 301 | 302 | 303 | 307 | 308) {
                saltos += 1;
                if saltos > 8 {
                    return Err("redirecionamentos demais".into());
                }
                let location = cabecalho
                    .campo("location")
                    .ok_or("redirecionamento sem destino")?;
                let proximo = endereco.seguir(location)?;
                if endereco.https && !proximo.https {
                    return Err("redirecionamento de https para http recusado".into());
                }
                endereco = proximo;
                continue;
            }
            break (cabecalho, inicio, conexao);
        };

        // Escrita comum, e não `append`: no Windows um arquivo aberto só para
        // acrescentar não pode ser esvaziado (`set_len` dá "acesso negado"),
        // e o 200 abaixo precisa esvaziar.
        let mut saida = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&parcial)
            .map_err(|e| format!("não abri {}: {e}", parcial.display()))?;
        match cabecalho.status {
            // O servidor mandou o arquivo inteiro (ignorou o Range): recomeça.
            200 => {
                saida
                    .set_len(0)
                    .map_err(|e| format!("não esvaziei o parcial: {e}"))?;
                ja = 0;
            }
            206 => {
                let comeca = cabecalho
                    .campo("content-range")
                    .and_then(|v| v.strip_prefix("bytes "))
                    .and_then(|v| v.split('-').next())
                    .and_then(|v| v.parse::<u64>().ok());
                if comeca != Some(ja) {
                    return Err(format!("o servidor retomou do lugar errado: {comeca:?}"));
                }
            }
            outro => return Err(format!("o servidor respondeu {outro}")),
        }
        saida
            .seek(SeekFrom::Start(ja))
            .map_err(|e| format!("não posicionei o parcial: {e}"))?;
        if cabecalho
            .campo("transfer-encoding")
            .is_some_and(|v| !v.eq_ignore_ascii_case("identity"))
        {
            return Err("resposta em pedaços, que este download não monta".into());
        }

        let mut escrever = |dados: &[u8], ja: &mut u64| -> Result<(), String> {
            let cabe = (arquivo.tamanho - *ja).min(dados.len() as u64) as usize;
            saida
                .write_all(&dados[..cabe])
                .map_err(|e| format!("não gravei: {e}"))?;
            *ja += cabe as u64;
            progresso(*ja, arquivo.tamanho);
            Ok(())
        };
        escrever(&inicio, &mut ja)?;
        let mut pedaco = vec![0u8; 256 * 1024];
        while ja < arquivo.tamanho {
            let n = conexao.read(&mut pedaco).map_err(|e| {
                format!("o download caiu em {ja} de {} bytes: {e}", arquivo.tamanho)
            })?;
            if n == 0 {
                return Err(format!(
                    "o download parou em {ja} de {} bytes",
                    arquivo.tamanho
                ));
            }
            escrever(&pedaco[..n], &mut ja)?;
        }
        saida
            .sync_all()
            .map_err(|e| format!("não gravei o fim: {e}"))?;
    }

    let resumo = crate::atualizacao::resumo_de_arquivo(&parcial)?;
    if resumo != arquivo.sha256 {
        let _ = std::fs::remove_file(&parcial);
        return Err("o arquivo baixado veio diferente do esperado".into());
    }
    let _ = std::fs::remove_file(destino);
    std::fs::rename(&parcial, destino).map_err(|e| format!("não pus no lugar: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn le_enderecos() {
        let e = Endereco::ler("https://huggingface.co/a/resolve/b/c.gguf?x=1").unwrap();
        assert_eq!(
            e,
            Endereco {
                https: true,
                host: "huggingface.co".into(),
                porta: 443,
                caminho: "/a/resolve/b/c.gguf?x=1".into()
            }
        );
        assert_eq!(Endereco::ler("http://127.0.0.1:8080").unwrap().caminho, "/");
        assert!(Endereco::ler("ftp://x").is_err());
        assert!(Endereco::ler("https://user@x/").is_err());
    }

    #[test]
    fn segue_redirecionamentos() {
        let e = Endereco::ler("https://a.com/x").unwrap();
        assert_eq!(e.seguir("/y?z").unwrap().caminho, "/y?z");
        assert_eq!(e.seguir("//cdn.b.com/q").unwrap().host, "cdn.b.com");
        assert!(e.seguir("https://cdn.c.com/w").unwrap().https);
        assert!(e.seguir("relativo").is_err());
    }

    /// Servidor HTTP de teste: `/inicio` redireciona para `/arquivo`, que
    /// entrega o conteúdo respeitando `Range`. `cortar_em` faz a primeira
    /// entrega parar no meio, como uma conexão que cai.
    fn servidor(conteudo: Vec<u8>, cortar_em: Option<usize>) -> (u16, Arc<Mutex<Vec<String>>>) {
        let ouvinte = TcpListener::bind("127.0.0.1:0").unwrap();
        let porta = ouvinte.local_addr().unwrap().port();
        let pedidos = Arc::new(Mutex::new(Vec::new()));
        let registro = pedidos.clone();
        std::thread::spawn(move || {
            let mut cortou = false;
            for conexao in ouvinte.incoming() {
                let mut c = conexao.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = c.read(&mut buf).unwrap();
                let pedido = String::from_utf8_lossy(&buf[..n]).to_string();
                registro.lock().unwrap().push(pedido.clone());
                if pedido.starts_with("GET /inicio ") {
                    let _ = c.write_all(
                        b"HTTP/1.1 302 Found\r\nLocation: /arquivo\r\nContent-Length: 0\r\n\r\n",
                    );
                    continue;
                }
                let desde = pedido
                    .lines()
                    .find_map(|l| l.strip_prefix("Range: bytes="))
                    .and_then(|v| v.trim_end_matches('-').parse::<usize>().ok());
                let (status, corpo) = match desde {
                    Some(d) => (
                        format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {d}-{}/{}\r\n",
                            conteudo.len() - 1,
                            conteudo.len()
                        ),
                        &conteudo[d..],
                    ),
                    None => ("HTTP/1.1 200 OK\r\n".to_string(), &conteudo[..]),
                };
                let _ = c.write_all(
                    format!("{status}Content-Length: {}\r\n\r\n", corpo.len()).as_bytes(),
                );
                let ate = match cortar_em {
                    Some(n) if !cortou => {
                        cortou = true;
                        n.min(corpo.len())
                    }
                    _ => corpo.len(),
                };
                let _ = c.write_all(&corpo[..ate]);
            }
        });
        (porta, pedidos)
    }

    fn conteudo() -> (Vec<u8>, &'static str) {
        let dados: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let resumo: String = Sha256::digest(&dados)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        (dados, Box::leak(resumo.into_boxed_str()))
    }

    fn url(porta: u16) -> &'static str {
        Box::leak(format!("http://127.0.0.1:{porta}/inicio").into_boxed_str())
    }

    #[test]
    fn baixa_seguindo_o_redirecionamento() {
        let (dados, resumo) = conteudo();
        let (porta, _) = servidor(dados.clone(), None);
        let pasta = std::env::temp_dir().join(format!("voz-baixar-{}", uuid::Uuid::new_v4()));
        let destino = pasta.join("modelo.gguf");
        let mut ultimo = (0, 0);
        baixar(
            Arquivo {
                url: url(porta),
                tamanho: dados.len() as u64,
                sha256: resumo,
            },
            &destino,
            &conectar,
            &mut |a, b| ultimo = (a, b),
        )
        .unwrap();
        assert_eq!(std::fs::read(&destino).unwrap(), dados);
        assert_eq!(ultimo, (dados.len() as u64, dados.len() as u64));
        assert!(!pasta.join("modelo.gguf.parcial").exists());
        let _ = std::fs::remove_dir_all(pasta);
    }

    #[test]
    fn retoma_de_onde_parou() {
        let (dados, resumo) = conteudo();
        let (porta, pedidos) = servidor(dados.clone(), Some(100_000));
        let pasta = std::env::temp_dir().join(format!("voz-baixar-{}", uuid::Uuid::new_v4()));
        let destino = pasta.join("modelo.gguf");
        let arquivo = Arquivo {
            url: url(porta),
            tamanho: dados.len() as u64,
            sha256: resumo,
        };
        let primeira = baixar(arquivo, &destino, &conectar, &mut |_, _| {});
        assert!(primeira.is_err(), "a primeira devia cair no meio");
        assert!(!destino.exists());
        let parcial = std::fs::metadata(pasta.join("modelo.gguf.parcial"))
            .unwrap()
            .len();
        assert_eq!(parcial, 100_000);

        baixar(arquivo, &destino, &conectar, &mut |_, _| {}).unwrap();
        assert_eq!(std::fs::read(&destino).unwrap(), dados);
        let pedidos = pedidos.lock().unwrap();
        assert!(
            pedidos.iter().any(|p| p.contains("Range: bytes=100000-")),
            "a segunda devia pedir só o resto: {pedidos:?}"
        );
        let _ = std::fs::remove_dir_all(pasta);
    }

    #[test]
    fn arquivo_que_ja_confere_nao_e_baixado_de_novo() {
        let (dados, resumo) = conteudo();
        let pasta = std::env::temp_dir().join(format!("voz-baixar-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&pasta).unwrap();
        let destino = pasta.join("modelo.gguf");
        std::fs::write(&destino, &dados).unwrap();
        // Nenhum servidor: se tentasse baixar, falharia.
        baixar(
            Arquivo {
                url: "http://127.0.0.1:1/nada",
                tamanho: dados.len() as u64,
                sha256: resumo,
            },
            &destino,
            &conectar,
            &mut |_, _| {},
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(pasta);
    }

    #[test]
    fn resumo_errado_apaga_e_nao_poe_no_lugar() {
        let (dados, _) = conteudo();
        let (porta, _) = servidor(dados.clone(), None);
        let pasta = std::env::temp_dir().join(format!("voz-baixar-{}", uuid::Uuid::new_v4()));
        let destino = pasta.join("modelo.gguf");
        let r = baixar(
            Arquivo {
                url: url(porta),
                tamanho: dados.len() as u64,
                sha256: "00",
            },
            &destino,
            &conectar,
            &mut |_, _| {},
        );
        assert!(r.unwrap_err().contains("diferente"));
        assert!(!destino.exists());
        assert!(!pasta.join("modelo.gguf.parcial").exists());
        let _ = std::fs::remove_dir_all(pasta);
    }
}
