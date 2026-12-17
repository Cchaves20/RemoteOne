//! Este computador roda a IA por voz? Conferido a cada início do agente, sem
//! baixar nada, e mandado ao app junto com as informações do computador.

use serde::{Deserialize, Serialize};

/// Memória mínima. "8 GB" no anúncio do PC aparece como ~7,8 GiB no Windows
/// (parte fica com o vídeo integrado), daí a folga.
pub const MEMORIA_MINIMA: u64 = 7_500 * 1024 * 1024;
/// Espaço livre para baixar e abrir tudo (modelo 2,5 GB + servidor + folga).
pub const ESPACO_MINIMO: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motivo {
    /// Fase 1 é só Windows, em x64 ou ARM64.
    Sistema,
    Memoria,
    Processador,
    Espaco,
}

impl Motivo {
    /// O texto do aviso, como o desenho define.
    pub fn aviso(self) -> &'static str {
        match self {
            Motivo::Sistema => "A IA por voz ainda não está disponível neste sistema.",
            Motivo::Memoria => {
                "Este computador não tem memória suficiente para a IA por voz. \
                 Ela precisa de pelo menos 8 GB."
            }
            Motivo::Processador => {
                "O processador deste computador não é compatível com a IA por voz."
            }
            Motivo::Espaco => {
                "Falta espaço no computador para a IA por voz. Libere 4 GB e tente de novo."
            }
        }
    }

    /// Se a pessoa pode resolver e tentar de novo.
    pub fn resolvivel(self) -> bool {
        matches!(self, Motivo::Espaco)
    }
}

/// O que foi medido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Medida {
    /// Windows x64 ou ARM64: os dois para que há llama-server fixado.
    pub windows: bool,
    pub memoria: u64,
    /// As instruções de que o llama.cpp precisa para ser rápido: AVX2 no
    /// x64; no ARM64, o produto escalar (dotprod) dos Snapdragon.
    pub instrucoes: bool,
    pub livre: u64,
    /// O modelo e o servidor já estão na pasta (aí espaço não importa).
    pub instalada: bool,
}

/// O primeiro motivo que impede, ou `None`.
pub fn avaliar(m: Medida) -> Option<Motivo> {
    if !m.windows {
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
        windows: cfg!(all(
            windows,
            any(target_arch = "x86_64", target_arch = "aarch64")
        )),
        memoria: sistema.as_ref().map_or(0, |s| s.total_memory()),
        instrucoes: tem_instrucoes(),
        livre,
        instalada,
    }
}

fn tem_instrucoes() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2")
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
            windows: true,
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
    fn fora_do_windows_nao() {
        let m = Medida {
            windows: false,
            ..boa()
        };
        assert_eq!(avaliar(m), Some(Motivo::Sistema));
        assert!(!Motivo::Sistema.resolvivel());
    }

    #[test]
    fn mede_sem_quebrar() {
        // Só não pode entrar em pânico; os valores dependem da máquina.
        let m = medir(&std::env::temp_dir(), false);
        assert!(m.memoria > 0);
    }
}
