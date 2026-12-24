//! O `llama-server` rodando o modelo: um processo à parte, em 127.0.0.1, com
//! uma chave sorteada a cada início (outro programa do computador não usa o
//! modelo sem ela).
//!
//! No Windows o processo vai para um "job" que o sistema encerra quando o
//! agente fecha — mesmo num travamento. Sem isso, um agente que caísse
//! deixaria 3 GB de memória presos num processo órfão. No Mac, quem faz isso é
//! um vigia: um `sh` que olha os dois processos e encerra o servidor quando o
//! agente some.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Quanto o modelo leva, no máximo, para carregar.
const CARREGAR: Duration = Duration::from_secs(120);
/// Quanto uma resposta leva, no máximo.
const RESPONDER: Duration = Duration::from_secs(60);
/// Quanto leva, no máximo, processar as instruções pela primeira vez (depois
/// ficam salvas, ver `voz::aquecer`). O MateBook levou 53 s: com o limite de
/// uma resposta comum, um computador um pouco mais lento nunca começaria.
pub const PRIMEIRA_VEZ: Duration = Duration::from_secs(300);

pub struct Servidor {
    filho: Child,
    porta: u16,
    chave: String,
    pub ultimo_uso: Instant,
    /// O arquivo com o começo fixo do pedido já processado, quando foi salvo
    /// ou restaurado (ver `voz::aquecer`). Um pedido diferente (o desempate
    /// do clique) apaga a vaga, e é deste arquivo que ela volta.
    pub prefixo: Option<String>,
    #[cfg(windows)]
    _job: Job,
    #[cfg(target_os = "macos")]
    vigia: Option<Child>,
}

impl Servidor {
    /// Sobe o servidor e espera o modelo carregar.
    /// `dispositivo`: a placa de vídeo que roda o modelo (`Vulkan1`), ou
    /// `None` para o processador (ver [`escolher_dispositivo`]).
    pub fn iniciar(c: &Caminhos, dispositivo: Option<&str>) -> Result<Servidor, String> {
        let (exe, modelo, registro) = (&c.exe, &c.modelo, &c.registro);
        let _ = std::fs::create_dir_all(&c.cache);
        let porta = porta_livre()?;
        let chave = uuid::Uuid::new_v4().simple().to_string();
        let log = std::fs::File::create(registro)
            .map_err(|e| format!("não criei {}: {e}", registro.display()))?;
        let log2 = log.try_clone().map_err(|e| e.to_string())?;
        let mut comando = Command::new(exe);
        comando
            .arg("-m")
            .arg(modelo)
            .args(["--host", "127.0.0.1", "--port", &porta.to_string()])
            .args(["-c", "4096", "--api-key", &chave])
            // Uma vaga só: é ela que guarda o começo fixo do pedido entre um
            // pedido e outro (e é a que se salva e restaura do disco).
            .args(["-np", "1"])
            .arg("--slot-save-path")
            .arg(&c.cache)
            // Na placa escolhida, o modelo inteiro; sem placa, nada nela —
            // "none" impede o llama-server de espalhar o modelo pelo vídeo
            // integrado, que costuma ser mais lento que o processador.
            .args(match dispositivo {
                Some(d) => ["--device", d, "-ngl", "99"],
                None => ["--device", "none", "-ngl", "0"],
            })
            .current_dir(exe.parent().unwrap_or(Path::new(".")))
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(log2);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            comando.creation_flags(CREATE_NO_WINDOW);
        }
        let filho = comando
            .spawn()
            .map_err(|e| format!("não iniciei o llama-server: {e}"))?;
        #[cfg(windows)]
        let job = Job::amarrar(&filho)?;
        #[cfg(target_os = "macos")]
        let vigia = vigiar_o_agente(std::process::id(), filho.id());
        let mut servidor = Servidor {
            filho,
            porta,
            chave,
            ultimo_uso: Instant::now(),
            prefixo: None,
            #[cfg(windows)]
            _job: job,
            #[cfg(target_os = "macos")]
            vigia,
        };
        servidor.esperar_carregar(registro)?;
        Ok(servidor)
    }

    fn esperar_carregar(&mut self, registro: &Path) -> Result<(), String> {
        let inicio = Instant::now();
        while inicio.elapsed() < CARREGAR {
            if let Ok(Some(status)) = self.filho.try_wait() {
                return Err(format!(
                    "o llama-server parou ao carregar ({status}): {}",
                    fim_do_registro(registro)
                ));
            }
            // 200 quando o modelo está pronto; 503 enquanto carrega.
            if let Ok((200, _)) = http(
                self.porta,
                "GET",
                "/health",
                &self.chave,
                None,
                Duration::from_secs(2),
            ) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err("o modelo demorou demais para carregar".into())
    }

    /// O número do processo.
    pub fn processo(&self) -> u32 {
        self.filho.id()
    }

    /// Se o processo ainda está de pé.
    pub fn vivo(&mut self) -> bool {
        matches!(self.filho.try_wait(), Ok(None))
    }

    /// Salva (`save`) ou restaura (`restore`) a vaga 0 num arquivo da pasta de
    /// cache. Devolve quanto levou.
    pub fn vaga(&mut self, acao: &str, arquivo: &str) -> Result<Duration, String> {
        let inicio = Instant::now();
        let corpo = serde_json::json!({ "filename": arquivo }).to_string();
        let (status, texto) = http(
            self.porta,
            "POST",
            &format!("/slots/0?action={acao}"),
            &self.chave,
            Some(&corpo),
            RESPONDER,
        )?;
        if status != 200 {
            return Err(format!(
                "{acao} da vaga respondeu {status}: {}",
                resumo(&texto)
            ));
        }
        Ok(inicio.elapsed())
    }

    /// Manda um pedido de chat e devolve o corpo da resposta.
    pub fn conversar(&mut self, corpo: &str) -> Result<String, String> {
        self.conversar_ate(corpo, RESPONDER)
    }

    /// Como [`Servidor::conversar`], esperando até `limite`.
    pub fn conversar_ate(&mut self, corpo: &str, limite: Duration) -> Result<String, String> {
        self.ultimo_uso = Instant::now();
        let (status, texto) = http(
            self.porta,
            "POST",
            "/v1/chat/completions",
            &self.chave,
            Some(corpo),
            limite,
        )?;
        self.ultimo_uso = Instant::now();
        if status != 200 {
            return Err(format!(
                "o llama-server respondeu {status}: {}",
                resumo(&texto)
            ));
        }
        Ok(texto)
    }
}

impl Drop for Servidor {
    fn drop(&mut self) {
        let _ = self.filho.kill();
        let _ = self.filho.wait();
        #[cfg(target_os = "macos")]
        if let Some(mut vigia) = self.vigia.take() {
            let _ = vigia.kill();
            let _ = vigia.wait();
        }
    }
}

/// O vigia do Mac: olha a cada 5 s se o agente e o servidor existem. Sumiu o
/// agente, encerra o servidor; sumiu o servidor, sai. Antes de encerrar,
/// confere que o número ainda é de um `llama-server`, e não de outro programa
/// que o herdou.
#[cfg(target_os = "macos")]
pub fn vigiar_o_agente(agente: u32, servidor: u32) -> Option<Child> {
    const ROTEIRO: &str = "while kill -0 \"$1\" 2>/dev/null; do \
         kill -0 \"$2\" 2>/dev/null || exit 0; sleep 5; done; \
         case \"$(ps -p \"$2\" -o comm=)\" in *llama-server) kill \"$2\";; esac";
    Command::new("/bin/sh")
        .args(["-c", ROTEIRO, "deskside-vigia"])
        .arg(agente.to_string())
        .arg(servidor.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

/// Memória livre mínima na placa: modelo (2,5 GB) + o resto (~1 GB).
pub const MEMORIA_DE_VIDEO_MINIMA_MIB: u64 = 3_500;

/// A placa de vídeo para o modelo, pela saída de `llama-server
/// --list-devices`: a dedicada com mais memória livre, se couber o modelo.
///
/// Vídeo integrado da Intel fica de fora: divide a memória com o processador
/// e, no teste do Dell, não havia número que o justificasse. Também ficam de
/// fora os adaptadores de software (sem placa de verdade). No Mac é a placa do
/// próprio chip (`MTL0`), que usa a memória do computador; a de máquina virtual
/// não vale.
pub fn escolher_dispositivo(lista: &str) -> Option<String> {
    lista
        .lines()
        .filter_map(|linha| {
            let (id, resto) = linha.trim().split_once(": ")?;
            if !(id.starts_with("Vulkan") || id.starts_with("MTL")) || id.contains(' ') {
                return None;
            }
            let (nome, numeros) = resto.rsplit_once(" (")?;
            let livre = numeros
                .split(", ")
                .nth(1)?
                .strip_suffix(" MiB free)")?
                .trim()
                .parse::<u64>()
                .ok()?;
            let n = nome.to_lowercase();
            let fora = [
                "intel",
                "microsoft basic",
                "llvmpipe",
                "swiftshader",
                "paravirtual",
            ];
            (!fora.iter().any(|f| n.contains(f)) && livre >= MEMORIA_DE_VIDEO_MINIMA_MIB)
                .then(|| (id.to_string(), livre))
        })
        .max_by_key(|(_, livre)| *livre)
        .map(|(id, _)| id)
}

/// Roda `llama-server --list-devices` (inicia o Vulkan, ~1 s) e escolhe.
pub fn dispositivo(exe: &Path) -> Option<String> {
    let mut comando = Command::new(exe);
    comando
        .arg("--list-devices")
        .current_dir(exe.parent().unwrap_or(Path::new(".")))
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        comando.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let saida = comando.output().ok()?;
    escolher_dispositivo(&String::from_utf8_lossy(&saida.stdout))
}

fn porta_livre() -> Result<u16, String> {
    let ouvinte =
        std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| format!("sem porta livre: {e}"))?;
    ouvinte
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| e.to_string())
}

fn resumo(texto: &str) -> String {
    texto.chars().take(300).collect()
}

fn fim_do_registro(registro: &Path) -> String {
    let texto = std::fs::read_to_string(registro).unwrap_or_default();
    let linhas: Vec<&str> = texto.lines().rev().take(5).collect();
    linhas.into_iter().rev().collect::<Vec<_>>().join(" | ")
}

/// Um pedido HTTP/1.1 em 127.0.0.1. Devolve código e corpo.
pub fn http(
    porta: u16,
    metodo: &str,
    caminho: &str,
    chave: &str,
    corpo: Option<&str>,
    limite: Duration,
) -> Result<(u16, String), String> {
    let mut conexao =
        TcpStream::connect_timeout(&([127, 0, 0, 1], porta).into(), Duration::from_secs(2))
            .map_err(|e| format!("sem conexão com o llama-server: {e}"))?;
    let _ = conexao.set_read_timeout(Some(limite));
    let _ = conexao.set_write_timeout(Some(Duration::from_secs(5)));
    let corpo = corpo.unwrap_or("");
    let pedido = format!(
        "{metodo} {caminho} HTTP/1.1\r\nHost: 127.0.0.1:{porta}\r\n\
         Authorization: Bearer {chave}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{corpo}",
        corpo.len()
    );
    conexao
        .write_all(pedido.as_bytes())
        .map_err(|e| format!("não enviei ao llama-server: {e}"))?;
    let (cabecalho, mut recebido) = super::baixar::ler_cabecalho(&mut conexao)?;
    let tamanho = cabecalho
        .campo("content-length")
        .and_then(|v| v.parse::<usize>().ok());
    let mut pedaco = [0u8; 16 * 1024];
    while tamanho.is_none_or(|t| recebido.len() < t) {
        match conexao.read(&mut pedaco) {
            Ok(0) => break,
            Ok(n) => recebido.extend_from_slice(&pedaco[..n]),
            Err(e) => return Err(format!("o llama-server não terminou de responder: {e}")),
        }
    }
    if let Some(t) = tamanho {
        recebido.truncate(t);
    }
    Ok((
        cabecalho.status,
        String::from_utf8_lossy(&recebido).into_owned(),
    ))
}

/// Onde ficam os arquivos, dentro da pasta da IA.
pub struct Caminhos {
    pub exe: PathBuf,
    pub modelo: PathBuf,
    pub registro: PathBuf,
    /// Onde fica o começo fixo do pedido já processado (ver `voz::aquecer`).
    pub cache: PathBuf,
}

impl Caminhos {
    pub fn em(pasta: &Path) -> Caminhos {
        Caminhos {
            exe: pasta
                .join("servidor")
                .join(format!("llama-server{}", std::env::consts::EXE_SUFFIX)),
            modelo: pasta.join("modelo.gguf"),
            registro: pasta.join("servidor.log"),
            cache: pasta.join("cache"),
        }
    }
}

#[cfg(windows)]
struct Job(windows::Win32::Foundation::HANDLE);

// SAFETY: um handle de job do Windows é só um número do kernel; usá-lo (aqui,
// só para fechar) de outra thread é permitido. O `HANDLE` do crate `windows`
// não é `Send` por ser um ponteiro, não por uma restrição do sistema.
#[cfg(windows)]
unsafe impl Send for Job {}

#[cfg(windows)]
impl Job {
    /// Põe o processo num job que morre junto com o agente.
    fn amarrar(filho: &Child) -> Result<Job, String> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        // SAFETY: chamadas da API do Windows com estruturas inicializadas e o
        // handle do processo filho, que vive enquanto `filho` vive.
        unsafe {
            let job = CreateJobObjectW(None, windows::core::PCWSTR::null())
                .map_err(|e| format!("não criei o job: {e}"))?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .map_err(|e| format!("não configurei o job: {e}"))?;
            AssignProcessToJobObject(job, HANDLE(filho.as_raw_handle()))
                .map_err(|e| format!("não amarrei o llama-server ao agente: {e}"))?;
            Ok(Job(job))
        }
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: o handle veio de CreateJobObjectW e é fechado uma vez só.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn escolhe_a_placa_dedicada() {
        // A saída do Dell (Intel integrada + RTX 2060).
        let dell = "Available devices:\n  Vulkan0: Intel(R) UHD Graphics 630 (8098 MiB, 7437 MiB free)\n  Vulkan1: NVIDIA GeForce RTX 2060 (6182 MiB, 5275 MiB free)\n";
        assert_eq!(escolher_dispositivo(dell).as_deref(), Some("Vulkan1"));
    }

    #[test]
    fn sem_placa_dedicada_fica_no_processador() {
        let so_intel = "Available devices:\n  Vulkan0: Intel(R) Iris(R) Xe Graphics (16000 MiB, 15000 MiB free)\n";
        assert_eq!(escolher_dispositivo(so_intel), None);
        assert_eq!(escolher_dispositivo("Available devices:\n"), None);
        assert_eq!(escolher_dispositivo(""), None);
    }

    #[test]
    fn no_mac_a_placa_do_chip() {
        let mac = "Available devices:\n  MTL0: Apple M2 (10922 MiB, 10900 MiB free)\n  BLAS: Accelerate (0 MiB, 0 MiB free)\n";
        assert_eq!(escolher_dispositivo(mac).as_deref(), Some("MTL0"));
        // A saída do Mac virtual do GitHub.
        let virtual_ = "Available devices:\n  MTL0: Apple Paravirtual device (4778 MiB, 4778 MiB free)\n  BLAS: Accelerate (0 MiB, 0 MiB free)\n";
        assert_eq!(escolher_dispositivo(virtual_), None);
    }

    #[test]
    fn placa_sem_memoria_livre_fica_de_fora() {
        let cheia = "  Vulkan0: NVIDIA GeForce GTX 1050 (2048 MiB, 1800 MiB free)\n  Vulkan1: AMD Radeon RX 6600 (8176 MiB, 7900 MiB free)\n";
        assert_eq!(escolher_dispositivo(cheia).as_deref(), Some("Vulkan1"));
        let pouca = "  Vulkan0: NVIDIA GeForce GTX 1050 (2048 MiB, 1800 MiB free)\n";
        assert_eq!(escolher_dispositivo(pouca), None);
    }

    #[test]
    fn http_local_le_o_corpo_pelo_tamanho() {
        let ouvinte = TcpListener::bind("127.0.0.1:0").unwrap();
        let porta = ouvinte.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut c, _) = ouvinte.accept().unwrap();
            let mut buf = vec![0u8; 8192];
            let n = c.read(&mut buf).unwrap();
            let pedido = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(pedido.starts_with("POST /v1/chat/completions HTTP/1.1"));
            assert!(pedido.contains("Authorization: Bearer segredo"));
            assert!(pedido.ends_with("{\"a\":1}"));
            let corpo = "{\"ok\":true}";
            c.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{corpo}",
                    corpo.len()
                )
                .as_bytes(),
            )
            .unwrap();
        });
        let (status, corpo) = http(
            porta,
            "POST",
            "/v1/chat/completions",
            "segredo",
            Some("{\"a\":1}"),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!((status, corpo.as_str()), (200, "{\"ok\":true}"));
    }
}
