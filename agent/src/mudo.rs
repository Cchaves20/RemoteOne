//! O computador mudo enquanto o celular ouve o som dele.
//!
//! Só no Mac e no Linux. Lá a captura pega o som **antes** do volume e do mudo
//! do sistema (conferido nos dois), então dá para calar o alto-falante sem
//! calar o celular. No Windows a captura pega o som depois: silenciado, não
//! sobra nada para mandar, e o app nem mostra a opção.
//!
//! O que esta peça garante é a **volta**. Um computador que fica mudo depois
//! que o celular foi embora é pior do que um que nunca ficou, e quem está na
//! frente dele não teria como adivinhar o motivo. Por isso:
//!
//! - quem já estava mudo continua mudo: só é devolvido o que foi tirado daqui;
//! - se a conexão cai, o som volta sozinho depois de [`ESPERA`]. A espera
//!   existe porque ligar o som refaz a sessão de vídeo, e sem ela o
//!   alto-falante tocaria por um instante a cada reconexão;
//! - o que foi silenciado fica anotado num arquivo, e a partida seguinte do
//!   agente devolve o som se ele tiver morrido no meio.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

/// Quanto o computador continua mudo depois de a conexão com o celular cair.
const ESPERA: Duration = Duration::from_secs(10);

/// A saída de som do computador, como esta peça a enxerga.
trait Saida {
    /// Silencia e devolve qual saída foi silenciada, ou `None` se ela já
    /// estava muda.
    fn silenciar(&self) -> Result<Option<String>, String>;
    /// Tira o mudo daquela saída.
    fn devolver(&self, qual: &str) -> Result<(), String>;
}

#[derive(Debug, Default)]
struct Mudo {
    /// O último pedido do celular. Sobrevive à queda da conexão: a oferta que
    /// a refaz não diz nada sobre o mudo.
    quer: bool,
    /// Se o pedido está valendo agora.
    ativo: bool,
    /// A saída que **nós** silenciamos. `None` com `ativo` é o computador que
    /// já estava mudo.
    silenciada: Option<String>,
    /// Muda a cada decisão; a devolução agendada confere se ainda é a dela.
    vez: u64,
}

impl Mudo {
    const fn novo() -> Self {
        Self {
            quer: false,
            ativo: false,
            silenciada: None,
            vez: 0,
        }
    }

    /// O celular disse se quer o computador mudo.
    fn pedir(&mut self, saida: &dyn Saida, quer: bool) -> Result<(), String> {
        self.quer = quer;
        if quer {
            self.ouvindo(saida)
        } else {
            self.soltar(saida)
        }
    }

    /// Há alguém ouvindo. Com o mudo já valendo não mexe em nada: se a pessoa
    /// ligou o som do computador na mão, ajustar o volume no celular não pode
    /// desfazer isso.
    fn ouvindo(&mut self, saida: &dyn Saida) -> Result<(), String> {
        self.vez += 1;
        if !self.quer || self.ativo {
            return Ok(());
        }
        self.ativo = true;
        self.silenciada = saida.silenciar()?;
        Ok(())
    }

    fn soltar(&mut self, saida: &dyn Saida) -> Result<(), String> {
        self.vez += 1;
        self.ativo = false;
        match self.silenciada.take() {
            Some(qual) => saida.devolver(&qual),
            None => Ok(()),
        }
    }
}

static MUDO: Mutex<Mudo> = Mutex::new(Mudo::novo());

fn global() -> std::sync::MutexGuard<'static, Mudo> {
    MUDO.lock().unwrap_or_else(|e| e.into_inner())
}

/// O celular ligou o som, ou mudou de ideia com ele ligado.
pub fn pedir(quer: bool) {
    if let Err(e) = global().pedir(&DoSistema, quer) {
        crate::aviso::avisar(&format!("Não consegui mudar o mudo do computador: {e}."));
    }
}

/// O som voltou por uma conexão refeita: vale o último pedido.
pub fn ouvindo() {
    if let Err(e) = global().ouvindo(&DoSistema) {
        crate::aviso::avisar(&format!("Não consegui silenciar o computador: {e}."));
    }
}

/// Ninguém mais ouvindo, sem que o celular tenha pedido para parar.
pub fn sem_ninguem() {
    let vez = {
        let mut m = global();
        if !m.ativo {
            return;
        }
        m.vez += 1;
        m.vez
    };
    std::thread::spawn(move || {
        std::thread::sleep(ESPERA);
        let mut m = global();
        if m.vez == vez {
            avisar_no_diario(m.soltar(&DoSistema));
        }
    });
}

/// O agente vai sair: o som volta agora.
pub fn ao_sair() {
    // `try_lock`: a saída não pode ficar presa numa troca em curso. O que
    // sobrar, a próxima partida devolve.
    if let Ok(mut m) = MUDO.try_lock() {
        avisar_no_diario(m.soltar(&DoSistema));
    }
}

/// Na partida: devolve o som se o agente anterior morreu com o computador mudo.
pub fn recuperar() {
    if anotada().is_none() {
        return;
    }
    std::thread::spawn(|| {
        // Logo depois do login o serviço de som pode ainda não estar de pé.
        for _ in 0..20 {
            {
                let m = global();
                // Já há alguém ouvindo: quem devolve é o caminho normal.
                if m.ativo {
                    return;
                }
                let Some(qual) = anotada() else { return };
                if DoSistema.devolver(&qual).is_ok() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_secs(3));
        }
        // A saída de som não existe mais (um fone que foi embora).
        crate::diario("mudo: não achei a saída que ficou silenciada");
        let _ = std::fs::remove_file(arquivo());
    });
}

fn avisar_no_diario(r: Result<(), String>) {
    if let Err(e) = r {
        crate::diario(&format!("mudo: o som do computador não voltou: {e}"));
    }
}

/// Onde fica anotada a saída silenciada, enquanto está.
fn arquivo() -> PathBuf {
    crate::config_dir().join("som-silenciado.txt")
}

fn anotada() -> Option<String> {
    std::fs::read_to_string(arquivo())
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// A saída de som de verdade, com a anotação em volta.
struct DoSistema;

impl Saida for DoSistema {
    fn silenciar(&self) -> Result<Option<String>, String> {
        let (qual, ja_mudo) = sistema::saida_atual()?;
        if ja_mudo {
            // Muda por nossa causa, de uma vez em que o agente morreu no meio?
            return Ok(anotada().filter(|a| *a == qual));
        }
        // A anotação vem antes: morrer entre as duas coisas só custa tirar o
        // mudo de quem não estava mudo.
        let _ = std::fs::write(arquivo(), &qual);
        if let Err(e) = sistema::definir(&qual, true) {
            let _ = std::fs::remove_file(arquivo());
            return Err(e);
        }
        crate::diario("mudo: computador silenciado enquanto o celular ouve");
        Ok(Some(qual))
    }

    fn devolver(&self, qual: &str) -> Result<(), String> {
        sistema::definir(qual, false)?;
        let _ = std::fs::remove_file(arquivo());
        crate::diario("mudo: som do computador devolvido");
        Ok(())
    }
}

/// O Mac, pelo CoreAudio. A saída é guardada pelo identificador fixo dela
/// (UID), que é o mesmo depois de desligar e ligar o fone ou o computador.
#[cfg(target_os = "macos")]
mod sistema {
    use std::ffi::c_void;
    use std::ptr::{null, NonNull};

    use objc2_core_foundation::{CFRetained, CFString};

    #[repr(C)]
    struct Endereco {
        seletor: u32,
        escopo: u32,
        elemento: u32,
    }

    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectIsPropertySettable(objeto: u32, e: *const Endereco, pode: *mut u8) -> i32;
        fn AudioObjectGetPropertyData(
            objeto: u32,
            e: *const Endereco,
            tamanho_do_extra: u32,
            extra: *const c_void,
            tamanho: *mut u32,
            dado: *mut c_void,
        ) -> i32;
        fn AudioObjectSetPropertyData(
            objeto: u32,
            e: *const Endereco,
            tamanho_do_extra: u32,
            extra: *const c_void,
            tamanho: u32,
            dado: *const c_void,
        ) -> i32;
    }

    /// `kAudioObjectSystemObject`.
    const SISTEMA: u32 = 1;
    const GLOBAL: u32 = u32::from_be_bytes(*b"glob");
    const SAIDA: u32 = u32::from_be_bytes(*b"outp");
    const SAIDA_PADRAO: u32 = u32::from_be_bytes(*b"dOut");
    const UID: u32 = u32::from_be_bytes(*b"uid ");
    const UID_PARA_SAIDA: u32 = u32::from_be_bytes(*b"uidd");
    const MUDO: u32 = u32::from_be_bytes(*b"mute");

    /// Lê uma propriedade que cabe num valor simples.
    fn ler<T: Copy>(
        objeto: u32,
        seletor: u32,
        escopo: u32,
        elemento: u32,
        extra: Option<&CFString>,
        vazio: T,
    ) -> Result<T, String> {
        let e = Endereco {
            seletor,
            escopo,
            elemento,
        };
        let mut valor = vazio;
        let mut tamanho = std::mem::size_of::<T>() as u32;
        // O extra, quando existe, é um ponteiro para a referência do texto.
        let referencia = extra.map(|t| t as *const CFString);
        let (tam_extra, p_extra) = match &referencia {
            Some(r) => (
                std::mem::size_of::<*const CFString>() as u32,
                (r as *const *const CFString).cast(),
            ),
            None => (0, null()),
        };
        // SAFETY: os tamanhos são os dos valores apontados, vivos até o fim.
        let r = unsafe {
            AudioObjectGetPropertyData(
                objeto,
                &e,
                tam_extra,
                p_extra,
                &mut tamanho,
                (&mut valor as *mut T).cast(),
            )
        };
        if r == 0 {
            Ok(valor)
        } else {
            Err(format!("o sistema de som respondeu {r}"))
        }
    }

    /// Onde está o mudo desta saída: num controle só (o comum) ou num por
    /// canal. Vazio em saídas sem mudo, como a de vários monitores HDMI.
    fn controles(saida: u32) -> Vec<u32> {
        let tem = |elemento: &u32| {
            let e = Endereco {
                seletor: MUDO,
                escopo: SAIDA,
                elemento: *elemento,
            };
            let mut pode = 0u8;
            // SAFETY: só pergunta.
            let r = unsafe { AudioObjectIsPropertySettable(saida, &e, &mut pode) };
            r == 0 && pode != 0
        };
        if tem(&0) {
            return vec![0];
        }
        [1, 2].into_iter().filter(tem).collect()
    }

    /// A saída em uso (o UID dela) e se já está muda.
    pub fn saida_atual() -> Result<(String, bool), String> {
        let saida: u32 = ler(SISTEMA, SAIDA_PADRAO, GLOBAL, 0, None, 0)?;
        let uid: *mut CFString = ler(saida, UID, GLOBAL, 0, None, std::ptr::null_mut())?;
        let uid = NonNull::new(uid).ok_or("a saída de som não tem identificador")?;
        // SAFETY: o CoreAudio entrega o texto para quem pediu soltar.
        let uid = unsafe { CFRetained::from_raw(uid) }.to_string();
        let controles = controles(saida);
        if controles.is_empty() {
            return Err("esta saída de som não tem controle de mudo".into());
        }
        let mut mudo = true;
        for c in controles {
            mudo &= ler(saida, MUDO, SAIDA, c, None, 0u32)? != 0;
        }
        Ok((uid, mudo))
    }

    pub fn definir(uid: &str, mudo: bool) -> Result<(), String> {
        let texto = CFString::from_str(uid);
        let saida: u32 = ler(SISTEMA, UID_PARA_SAIDA, GLOBAL, 0, Some(&texto), 0)?;
        if saida == 0 {
            return Err("a saída de som não está mais ligada".into());
        }
        let valor = u32::from(mudo);
        for elemento in controles(saida) {
            let e = Endereco {
                seletor: MUDO,
                escopo: SAIDA,
                elemento,
            };
            // SAFETY: o tamanho é o do valor apontado.
            let r = unsafe {
                AudioObjectSetPropertyData(
                    saida,
                    &e,
                    0,
                    null(),
                    std::mem::size_of::<u32>() as u32,
                    (&valor as *const u32).cast(),
                )
            };
            if r != 0 {
                return Err(format!("o sistema de som respondeu {r}"));
            }
        }
        Ok(())
    }
}

/// O Linux, pelo `wpctl`, que vem com o WirePlumber: o mesmo par do PipeWire
/// que a captura já exige. A saída é guardada pelo nome dela, porque o número
/// muda a cada login.
#[cfg(target_os = "linux")]
mod sistema {
    const PADRAO: &str = "@DEFAULT_AUDIO_SINK@";

    fn wpctl(args: &[&str]) -> Result<String, String> {
        let s = std::process::Command::new("wpctl")
            .args(args)
            .output()
            .map_err(|e| format!("o wpctl não rodou: {e}"))?;
        if s.status.success() {
            Ok(String::from_utf8_lossy(&s.stdout).into_owned())
        } else {
            Err("o sistema de som não respondeu".into())
        }
    }

    /// O número e o nome, da resposta do `wpctl inspect`.
    pub(super) fn numero_e_nome(texto: &str) -> Option<(String, String)> {
        let numero = texto.trim_start().strip_prefix("id ")?.split(',').next()?;
        let nome = texto.lines().find_map(|l| {
            l.trim_start_matches([' ', '*', '\t'])
                .strip_prefix("node.name = ")
        })?;
        Some((numero.trim().into(), nome.trim().trim_matches('"').into()))
    }

    fn inspecionar(qual: &str) -> Result<(String, String), String> {
        numero_e_nome(&wpctl(&["inspect", qual])?)
            .ok_or_else(|| "não reconheci a saída de som".to_string())
    }

    /// A saída em uso (número e nome) e se já está muda.
    pub fn saida_atual() -> Result<(String, bool), String> {
        let (numero, nome) = inspecionar(PADRAO)?;
        let mudo = wpctl(&["get-volume", &numero])?.contains("[MUTED]");
        Ok((format!("{numero} {nome}"), mudo))
    }

    pub fn definir(qual: &str, mudo: bool) -> Result<(), String> {
        let (numero, nome) = qual.split_once(' ').ok_or("anotação sem o nome")?;
        // O número só vale se ainda for o da mesma saída. Senão, a padrão, se
        // for ela.
        let numero = [numero, PADRAO]
            .into_iter()
            .filter_map(|q| inspecionar(q).ok())
            .find(|(_, n)| n == nome)
            .map(|(numero, _)| numero)
            .ok_or("a saída de som não está mais ligada")?;
        wpctl(&["set-mute", &numero, if mudo { "1" } else { "0" }]).map(|_| ())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod sistema {
    const NAO_DA: &str = "neste sistema, silenciar o computador cortaria o som do celular também";

    pub fn saida_atual() -> Result<(String, bool), String> {
        Err(NAO_DA.into())
    }

    pub fn definir(_qual: &str, _mudo: bool) -> Result<(), String> {
        Err(NAO_DA.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Uma saída de som de mentira: só sabe se está muda.
    #[derive(Default)]
    struct Falsa(Cell<bool>);

    impl Saida for Falsa {
        fn silenciar(&self) -> Result<Option<String>, String> {
            Ok((!self.0.replace(true)).then(|| "caixa".to_string()))
        }
        fn devolver(&self, qual: &str) -> Result<(), String> {
            assert_eq!(qual, "caixa");
            self.0.set(false);
            Ok(())
        }
    }

    #[test]
    fn silencia_ao_ouvir_e_devolve_ao_parar() {
        let (mut m, s) = (Mudo::novo(), Falsa::default());
        m.pedir(&s, true).unwrap();
        assert!(s.0.get());
        m.pedir(&s, false).unwrap();
        assert!(!s.0.get());
    }

    #[test]
    fn quem_ja_estava_mudo_continua_mudo() {
        let (mut m, s) = (Mudo::novo(), Falsa(Cell::new(true)));
        m.pedir(&s, true).unwrap();
        m.pedir(&s, false).unwrap();
        assert!(s.0.get());
    }

    /// O controle de volume do celular manda o pedido inteiro de novo.
    #[test]
    fn repetir_o_pedido_nao_desfaz_o_que_a_pessoa_fez_na_mao() {
        let (mut m, s) = (Mudo::novo(), Falsa::default());
        m.pedir(&s, true).unwrap();
        s.0.set(false);
        m.pedir(&s, true).unwrap();
        assert!(!s.0.get());
    }

    #[test]
    fn conexao_refeita_volta_a_silenciar_so_se_foi_pedido() {
        let (mut m, s) = (Mudo::novo(), Falsa::default());
        m.ouvindo(&s).unwrap();
        assert!(!s.0.get(), "ninguém pediu o mudo");
        m.pedir(&s, true).unwrap();
        m.soltar(&s).unwrap(); // a conexão caiu e a espera acabou
        assert!(!s.0.get());
        m.ouvindo(&s).unwrap();
        assert!(s.0.get());
    }

    #[test]
    fn reconectar_cancela_a_devolucao_agendada() {
        let (mut m, s) = (Mudo::novo(), Falsa::default());
        m.pedir(&s, true).unwrap();
        let agendada = m.vez;
        m.ouvindo(&s).unwrap();
        assert_ne!(m.vez, agendada);
        assert!(s.0.get());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn le_a_resposta_do_wpctl() {
        let texto = "id 52, type PipeWire:Interface:Node\n    alsa.card = \"0\"\n  * media.class = \"Audio/Sink\"\n  * node.name = \"alsa_output.pci\"\n";
        assert_eq!(
            sistema::numero_e_nome(texto),
            Some(("52".into(), "alsa_output.pci".into()))
        );
        assert_eq!(sistema::numero_e_nome("Object '9' not found"), None);
    }

    /// Mexe no som desta máquina de verdade: só à mão e no workflow do Mac.
    #[test]
    #[ignore]
    fn na_maquina_de_verdade() {
        std::env::set_var(
            "DESKSIDE_CONFIG_DIR",
            std::env::temp_dir().join("mudo-teste"),
        );
        let _ = std::fs::create_dir_all(crate::config_dir());
        let (qual, antes) = match sistema::saida_atual() {
            Ok(v) => v,
            Err(e) => panic!("sem saída de som: {e}"),
        };
        println!("saída: {qual}; muda: {antes}");
        sistema::definir(&qual, false).unwrap();

        let mudo = || sistema::saida_atual().unwrap().1;
        pedir(true);
        assert!(mudo(), "não silenciou");
        assert!(anotada().is_some());
        pedir(false);
        assert!(!mudo(), "não devolveu");
        assert!(anotada().is_none());

        // O agente morreu mudo: a partida seguinte devolve.
        std::fs::write(arquivo(), &qual).unwrap();
        sistema::definir(&qual, true).unwrap();
        recuperar();
        std::thread::sleep(Duration::from_secs(1));
        assert!(!mudo(), "não recuperou");

        // A conexão caiu: volta sozinho, mas não na hora.
        pedir(true);
        sem_ninguem();
        std::thread::sleep(Duration::from_secs(2));
        assert!(mudo(), "devolveu cedo demais");
        std::thread::sleep(ESPERA);
        assert!(!mudo(), "não devolveu depois da espera");

        sistema::definir(&qual, antes).unwrap();
    }
}
