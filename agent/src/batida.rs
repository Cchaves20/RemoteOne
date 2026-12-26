//! O agente que para de responder se reinicia sozinho.
//!
//! Um computador que se controla de longe não pode depender de alguém ir até
//! ele e abrir o programa de novo. Em 26/12 um defeito da biblioteca de vídeo
//! deixou o agente girando em falso: aberto, com o ícone ao lado do relógio, e
//! fora do ar para sempre. O defeito foi corrigido; isto cobre o próximo.
//!
//! O laço que fala com o servidor chama [`bater`] a cada poucos segundos. Uma
//! thread comum, fora do runtime (que pode ser justamente quem parou), olha se
//! as batidas continuam. Três minutos sem nenhuma, ela sobe um agente novo e
//! encerra este.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// O argumento do agente que entra no lugar de um parado: ele espera o outro
/// sair antes de assumir.
pub const ARG_RECOMECAR: &str = "recomecar";

const ENTRE_OLHADAS: Duration = Duration::from_secs(15);

/// Quantas olhadas sem batida até desistir (três minutos). O laço bate a cada
/// 10 s com o servidor no ar, e no máximo a cada 40 s tentando reconectar.
const OLHADAS: u32 = 12;

static BATIDAS: AtomicU64 = AtomicU64::new(0);

/// O laço da conexão está vivo.
pub fn bater() {
    BATIDAS.fetch_add(1, Ordering::Relaxed);
}

/// Conta olhadas, e não o relógio: com o computador suspenso esta thread também
/// para, e ao acordar as horas de sono não contam como silêncio.
#[derive(Default)]
struct Vigia {
    ultima: u64,
    paradas: u32,
}

impl Vigia {
    /// `true` quando é hora de recomeçar.
    fn olhar(&mut self, batidas: u64) -> bool {
        if batidas != self.ultima {
            self.ultima = batidas;
            self.paradas = 0;
            return false;
        }
        // Antes da primeira batida o agente ainda está subindo.
        if batidas > 0 {
            self.paradas += 1;
        }
        self.paradas >= OLHADAS
    }
}

/// Vigia as batidas, numa thread própria.
pub fn vigiar() {
    let _ = std::thread::Builder::new()
        .name("deskside-batida".into())
        .spawn(|| {
            let mut vigia = Vigia::default();
            loop {
                std::thread::sleep(ENTRE_OLHADAS);
                if vigia.olhar(BATIDAS.load(Ordering::Relaxed)) {
                    recomecar();
                    vigia = Vigia::default();
                }
            }
        });
}

fn recomecar() {
    crate::diario("o agente parou de responder; subindo outro no lugar");
    let novo = std::env::current_exe().and_then(|exe| subir(&exe));
    if let Err(e) = novo {
        // Sem um novo, este continua: ao menos a janela responde.
        crate::diario(&format!("não consegui subir outro agente: {e}"));
        return;
    }
    // A saída comum devolve o som e fecha a tela compartilhada. Se ela também
    // travar, sai assim mesmo: o novo está esperando.
    std::thread::spawn(|| crate::sair(1));
    std::thread::sleep(Duration::from_secs(5));
    std::process::exit(1);
}

fn subir(exe: &std::path::Path) -> std::io::Result<()> {
    let mut comando = std::process::Command::new(exe);
    comando.arg(ARG_RECOMECAR);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Fora do grupo de processos da tarefa agendada, quando ela deixa (ver
        // `atualizacao::lancar`).
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        comando.creation_flags(CREATE_BREAKAWAY_FROM_JOB);
        if comando.spawn().is_ok() {
            return Ok(());
        }
        comando.creation_flags(0);
    }
    comando.spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn so_recomeca_depois_de_tres_minutos_de_silencio() {
        let mut v = Vigia::default();
        // Subindo: ainda não bateu.
        assert!((0..100).all(|_| !v.olhar(0)));
        // Batendo.
        assert!((1..100).all(|n| !v.olhar(n)));
        // Parou.
        assert!((0..OLHADAS - 1).all(|_| !v.olhar(99)));
        assert!(v.olhar(99));
    }

    #[test]
    fn uma_batida_atrasada_zera_a_conta() {
        let mut v = Vigia::default();
        v.olhar(1);
        for _ in 0..OLHADAS - 1 {
            assert!(!v.olhar(1));
        }
        assert!(!v.olhar(2));
        assert!((0..OLHADAS - 1).all(|_| !v.olhar(2)));
    }
}
