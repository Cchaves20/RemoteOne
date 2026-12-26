//! Este computador roda a IA por voz? Conferido a cada início do agente, sem
//! baixar nada, e mandado ao app junto com as informações do computador.

use serde::{Deserialize, Serialize};

use super::idioma::t;

/// Memória mínima. "8 GB" no anúncio do PC aparece como ~7,8 GiB no Windows
/// (parte fica com o vídeo integrado), daí a folga.
pub const MEMORIA_MINIMA: u64 = 7_500 * 1024 * 1024;
/// Espaço livre para baixar e abrir tudo (modelo 2,5 GB + servidor + folga).
pub const ESPACO_MINIMO: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motivo {
    /// Só Windows, Mac e Linux (x64 ou ARM64).
    Sistema,
    /// Mac com macOS anterior ao que o llama-server exige.
    MacAntigo,
    /// Linux com a biblioteca do sistema (glibc) mais antiga que a exigida.
    LinuxAntigo,
    Memoria,
    Processador,
    Espaco,
}

impl Motivo {
    /// O texto do aviso, como o desenho define.
    pub fn aviso(self) -> &'static str {
        match self {
            Motivo::Sistema => t(
                "A IA por voz ainda não está disponível neste sistema.",
                "The voice AI is not available on this system yet.",
                "La IA por voz aún no está disponible en este sistema.",
            ),
            Motivo::MacAntigo => t(
                "A IA por voz precisa do macOS 13.3 ou mais novo. \
                 Atualize o Mac e tente de novo.",
                "The voice AI needs macOS 13.3 or newer. \
                 Update the Mac and try again.",
                "La IA por voz necesita macOS 13.3 o posterior. \
                 Actualiza el Mac e inténtalo de nuevo.",
            ),
            Motivo::LinuxAntigo => t(
                "Esta versão do Linux é antiga demais para a IA por voz. \
                 Ela funciona do Ubuntu 22.04 e do Debian 12 em diante.",
                "This version of Linux is too old for the voice AI. \
                 It works from Ubuntu 22.04 and Debian 12 on.",
                "Esta versión de Linux es demasiado antigua para la IA por voz. \
                 Funciona desde Ubuntu 22.04 y Debian 12.",
            ),
            Motivo::Memoria => t(
                "Este computador não tem memória suficiente para a IA por voz. \
                 Ela precisa de pelo menos 8 GB.",
                "This computer doesn't have enough memory for the voice AI. \
                 It needs at least 8 GB.",
                "Este equipo no tiene memoria suficiente para la IA por voz. \
                 Necesita al menos 8 GB.",
            ),
            Motivo::Processador => t(
                "O processador deste computador não é compatível com a IA por voz.",
                "This computer's processor is not compatible with the voice AI.",
                "El procesador de este equipo no es compatible con la IA por voz.",
            ),
            Motivo::Espaco => t(
                "Falta espaço no computador para a IA por voz. Libere 4 GB e tente de novo.",
                "There isn't enough space on the computer for the voice AI. \
                 Free up 4 GB and try again.",
                "Falta espacio en el equipo para la IA por voz. \
                 Libera 4 GB e inténtalo de nuevo.",
            ),
        }
    }

    /// Se a pessoa pode resolver e tentar de novo.
    pub fn resolvivel(self) -> bool {
        matches!(self, Motivo::Espaco | Motivo::MacAntigo)
    }
}

/// O que foi medido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Medida {
    /// Windows, Mac ou Linux (x64 ou ARM64): os que têm llama-server fixado.
    pub sistema: bool,
    /// macOS 13.3 ou mais novo (fora do Mac, sempre sim).
    pub macos_novo: bool,
    /// glibc 2.34 ou mais nova (fora do Linux, sempre sim).
    pub linux_novo: bool,
    pub memoria: u64,
    /// As instruções de que o llama.cpp precisa para ser rápido: AVX2 no
    /// x64; no ARM64, o produto escalar (dotprod) dos Snapdragon e dos chips
    /// Apple. No Mac com Intel, nunca: não há versão fixada para ele.
    pub instrucoes: bool,
    pub livre: u64,
    /// O modelo e o servidor já estão na pasta (aí espaço não importa).
    pub instalada: bool,
}

/// O primeiro motivo que impede, ou `None`.
pub fn avaliar(m: Medida) -> Option<Motivo> {
    if !m.sistema {
        return Some(Motivo::Sistema);
    }
    if m.memoria < MEMORIA_MINIMA {
        return Some(Motivo::Memoria);
    }
    // Sem elas o llama.cpp ainda roda, mas cada pedido levaria vários
    // segundos: melhor dizer que não dá do que entregar algo travado.
    if !m.instrucoes {
        return Some(Motivo::Processador);
    }
    if !m.macos_novo {
        return Some(Motivo::MacAntigo);
    }
    if !m.linux_novo {
        return Some(Motivo::LinuxAntigo);
    }
    if !m.instalada && m.livre < ESPACO_MINIMO {
        return Some(Motivo::Espaco);
    }
    None
}

/// Mede este computador. `pasta` é onde a IA fica (o espaço livre é o do disco
/// dela).
pub fn medir(pasta: &std::path::Path, instalada: bool) -> Medida {
    use sysinfo::{Disks, MemoryRefreshKind, RefreshKind, System};
    let sistema = System::new_with_specifics(
        RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()),
    );
    let discos = Disks::new_with_refreshed_list();
    // O disco com o ponto de montagem mais longo que contém a pasta.
    let livre = discos
        .iter()
        .flat_map(|d| d.iter())
        .filter(|d| pasta.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map_or(0, |d| d.available_space());
    Medida {
        sistema: cfg!(all(
            any(windows, target_os = "macos", target_os = "linux"),
            any(target_arch = "x86_64", target_arch = "aarch64")
        )),
        macos_novo: !cfg!(target_os = "macos")
            || System::os_version().is_ok_and(|v| macos_serve(&v)),
        linux_novo: linux_serve(),
        memoria: sistema.as_ref().map_or(0, |s| s.total_memory()),
        instrucoes: tem_instrucoes(),
        livre,
        instalada,
    }
}

/// O macOS mínimo do llama-server fixado (o `minos` do executável).
fn macos_serve(versao: &str) -> bool {
    let mut partes = versao.split('.').map(|p| p.trim().parse::<u32>());
    let Some(Ok(maior)) = partes.next() else {
        return false;
    };
    let menor = partes.next().and_then(Result::ok).unwrap_or(0);
    (maior, menor) >= (13, 3)
}

/// A glibc mínima do llama-server fixado (os símbolos `GLIBC_2.34`).
fn linux_serve() -> bool {
    #[cfg(target_os = "linux")]
    {
        extern "C" {
            fn gnu_get_libc_version() -> *const std::ffi::c_char;
        }
        // SAFETY: devolve um texto fixo da própria biblioteca.
        let versao = unsafe { std::ffi::CStr::from_ptr(gnu_get_libc_version()) };
        glibc_serve(&versao.to_string_lossy())
    }
    #[cfg(not(target_os = "linux"))]
    true
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn glibc_serve(versao: &str) -> bool {
    let mut partes = versao.split('.').map(|p| p.trim().parse::<u32>());
    matches!(
        (partes.next(), partes.next()),
        (Some(Ok(maior)), Some(Ok(menor))) if (maior, menor) >= (2, 34)
    )
}

fn tem_instrucoes() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        !cfg!(target_os = "macos") && std::arch::is_x86_feature_detected!("avx2")
    }
    // O dotprod (ARMv8.2) é o que deixa a multiplicação de pesos quantizados
    // rápida no ARM. Todo Snapdragon de notebook Windows desde o 8cx tem; no
    // Windows o Rust pergunta ao sistema (`IsProcessorFeaturePresent`).
    #[cfg(target_arch = "aarch64")]
    {
        std::arch::is_aarch64_feature_detected!("dotprod")
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1024 * 1024 * 1024;

    fn boa() -> Medida {
        Medida {
            sistema: true,
            macos_novo: true,
            linux_novo: true,
            memoria: 16 * GB,
            instrucoes: true,
            livre: 100 * GB,
            instalada: false,
        }
    }

    #[test]
    fn pc_comum_passa() {
        assert_eq!(avaliar(boa()), None);
    }

    #[test]
    fn linux_antigo() {
        assert!(glibc_serve("2.35"));
        assert!(glibc_serve("2.34"));
        assert!(!glibc_serve("2.31"));
        assert!(!glibc_serve("musl"));
        let m = Medida {
            linux_novo: false,
            ..boa()
        };
        assert_eq!(avaliar(m), Some(Motivo::LinuxAntigo));
    }

    #[test]
    fn oito_giga_de_anuncio_passam() {
        // 8 GB com vídeo integrado: o Windows mostra ~7,8 GiB.
        let m = Medida {
            memoria: 7_800 * 1024 * 1024,
            ..boa()
        };
        assert_eq!(avaliar(m), None);
        let m = Medida {
            memoria: 4 * GB,
            ..boa()
        };
        assert_eq!(avaliar(m), Some(Motivo::Memoria));
    }

    #[test]
    fn processador_sem_as_instrucoes() {
        let m = Medida {
            instrucoes: false,
            ..boa()
        };
        assert_eq!(avaliar(m), Some(Motivo::Processador));
    }

    #[test]
    fn espaco_so_conta_antes_de_instalar() {
        let pouco = Medida { livre: GB, ..boa() };
        assert_eq!(avaliar(pouco), Some(Motivo::Espaco));
        assert!(Motivo::Espaco.resolvivel());
        let instalada = Medida {
            instalada: true,
            ..pouco
        };
        assert_eq!(avaliar(instalada), None);
    }

    #[test]
    fn sistema_sem_versao_nao() {
        let m = Medida {
            sistema: false,
            ..boa()
        };
        assert_eq!(avaliar(m), Some(Motivo::Sistema));
        assert!(!Motivo::Sistema.resolvivel());
    }

    #[test]
    fn macos_minimo() {
        for (versao, serve) in [
            ("13.3", true),
            ("13.3.1", true),
            ("14", true),
            ("26.7.3", true),
            ("13.2.1", false),
            ("12.7", false),
            ("", false),
        ] {
            assert_eq!(macos_serve(versao), serve, "{versao}");
        }
        let m = Medida {
            macos_novo: false,
            ..boa()
        };
        assert_eq!(avaliar(m), Some(Motivo::MacAntigo));
    }

    #[test]
    fn mede_sem_quebrar() {
        // Só não pode entrar em pânico; os valores dependem da máquina.
        let m = medir(&std::env::temp_dir(), false);
        assert!(m.memoria > 0);
    }
}
