//! Som do computador indo para o telefone.
//!
//! O caminho é o mesmo do vídeo: captura → Opus → faixa de áudio da conexão
//! WebRTC já existente. Só isso permite ouvir no celular sem plugin nenhum: o
//! Opus é obrigatório em WebRTC, e o app toca a faixa que chega sem precisar de
//! um tocador próprio.
//!
//! O que o Windows entrega (o "loopback" da placa de som) quase nunca é o que o
//! Opus aceita: vem na taxa da placa, com o número de canais dela, em blocos de
//! tamanho arbitrário. O [`Shaper`] resolve isso e é **puro** — roda e é testado
//! em qualquer sistema. A captura muda por sistema: o loopback no Windows, o
//! ScreenCaptureKit no Mac e o PipeWire no Linux.

use std::time::Duration;

/// Taxa de amostragem enviada. 48 kHz é o que o Opus usa internamente e o que a
/// placa de som do Windows entrega na maioria das máquinas.
pub const SAMPLE_RATE: u32 = 48_000;

/// Dois canais: o que se está mandando é música e vídeo, não voz.
pub const CHANNELS: usize = 2;

/// Duração de um quadro. 20 ms é o padrão do WebRTC: menos aumenta o custo por
/// byte de cabeçalho, mais aumenta a latência.
pub const FRAME: Duration = Duration::from_millis(20);

/// Amostras por canal em um quadro (48 000 / 1000 × 20).
pub const FRAME_SAMPLES: usize = 960;

/// Amostras intercaladas em um quadro (os dois canais).
pub const FRAME_INTERLEAVED: usize = FRAME_SAMPLES * CHANNELS;

/// Ganho aplicado ao som antes de codificar, compartilhado com a thread da
/// placa de som.
///
/// Existe para uma ideia simples: deixar o computador quase mudo (volume no
/// mínimo, **sem** silenciar) e recuperar o volume no telefone. O Windows
/// aplica o volume mestre na mistura que o loopback entrega, então o que se
/// captura de um computador baixinho é um sinal baixinho; multiplicar por 20
/// devolve o que se esperava ouvir.
///
/// **Antes** de codificar, e isso não é detalhe: o Opus distribui o ruído de
/// codificação em proporção ao sinal que recebe. Mandar um sinal fraquinho e
/// amplificar no telefone amplificaria o ruído junto, e o resultado seria um
/// chiado. Amplificando aqui, o codificador vê um sinal de nível normal.
///
/// `f32` guardado como bits num atômico: a thread da placa não pode esperar
/// por cadeado nenhum.
#[derive(Debug)]
pub struct Gain(std::sync::atomic::AtomicU32);

impl Gain {
    /// Teto de 32x (+30 dB). Acima disso o que se amplifica já é mais ruído do
    /// que som, e uma mensagem adulterada não pode estourar o alto-falante.
    pub const MAX: f32 = 32.0;

    pub fn new(value: f32) -> Self {
        let gain = Self(std::sync::atomic::AtomicU32::new(0));
        gain.set(value);
        gain
    }

    pub fn set(&self, value: f32) {
        let limitado = if value.is_finite() {
            value.clamp(0.0, Self::MAX)
        } else {
            1.0
        };
        self.0
            .store(limitado.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(std::sync::atomic::Ordering::Relaxed))
    }
}

/// Multiplica as amostras pelo ganho, cortando o que passar do limite.
///
/// Devolve `true` se algo foi cortado. O corte é seco, e é a escolha certa
/// aqui: um limitador suave disfarçaria o excesso, e o que se quer é que a
/// pessoa perceba que o ganho está alto demais para o volume do computador.
pub fn apply_gain(samples: &mut [f32], gain: f32) -> bool {
    if gain == 1.0 {
        return false;
    }
    let mut clipped = false;
    for s in samples.iter_mut() {
        let amplificado = *s * gain;
        if amplificado > 1.0 {
            *s = 1.0;
            clipped = true;
        } else if amplificado < -1.0 {
            *s = -1.0;
            clipped = true;
        } else {
            *s = amplificado;
        }
    }
    clipped
}

/// Quadros de som que a rede não deu conta de levar.
///
/// A thread da placa nunca espera: quando o canal está cheio, o quadro é
/// descartado. Sem contar isso, "o som está picotando" não tem como virar
/// diagnóstico - o descarte aqui e a perda no caminho até o telefone produzem
/// exatamente o mesmo sintoma, e a correção de cada um é diferente.
pub static DROPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Quantos quadros foram descartados desde a última pergunta (e zera).
pub fn take_dropped() -> u64 {
    DROPPED.swap(0, std::sync::atomic::Ordering::Relaxed)
}

/// Um quadro já codificado, pronto para a faixa de áudio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub data: Vec<u8>,
    pub duration: Duration,
}

/// Converte o que a placa de som entrega no que o Opus aceita: 48 kHz, dois
/// canais, em quadros de 20 ms exatos.
///
/// Guarda estado entre um bloco e outro de propósito. Os blocos chegam com
/// tamanhos irregulares, e tratar cada um isoladamente produziria um estalo na
/// emenda (o reamostrador precisa da última amostra do bloco anterior) e um
/// quadro incompleto no fim (o Opus recusa quadros de tamanho errado).
pub struct Shaper {
    input_rate: u32,
    input_channels: usize,
    /// Quantos quadros de entrada cabem em um de saída.
    ratio: f64,
    /// Posição do próximo quadro de saída, em quadros de entrada, contada a
    /// partir do início do bloco atual. Pode ser negativa: aí a amostra vem do
    /// bloco anterior (`prev`).
    pos: f64,
    /// Último quadro do bloco anterior (esquerdo, direito).
    prev: [f32; CHANNELS],
    /// Amostras já em 48 kHz que ainda não completaram um quadro.
    pending: Vec<f32>,
}

impl Shaper {
    /// `channels` é o número de canais da **entrada**; a saída é sempre estéreo.
    pub fn new(input_rate: u32, input_channels: usize) -> Self {
        let canais = input_channels.max(1);
        Self {
            input_rate,
            input_channels: canais,
            ratio: input_rate as f64 / SAMPLE_RATE as f64,
            pos: 0.0,
            prev: [0.0; CHANNELS],
            pending: Vec::with_capacity(FRAME_INTERLEAVED * 2),
        }
    }

    /// Se a entrada já está do jeito que o Opus quer (aí o caminho é uma cópia).
    pub fn passthrough(&self) -> bool {
        self.input_rate == SAMPLE_RATE && self.input_channels == CHANNELS
    }

    /// Empurra um bloco de amostras intercaladas e acrescenta a `out` os
    /// **quadros completos** que saírem. O resto fica guardado para a próxima.
    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let canais = self.input_channels;
        let quadros = input.len() / canais;
        if quadros == 0 {
            return;
        }

        // Cópia local do quadro anterior: a função abaixo não pode segurar um
        // empréstimo de `self`, porque o laço mexe em `self.pending`.
        let prev = self.prev;
        // Pega um quadro da entrada já reduzido a estéreo. Índice -1 é o último
        // quadro do bloco anterior.
        let frame = |i: isize| -> [f32; CHANNELS] {
            if i < 0 {
                return prev;
            }
            let base = (i as usize) * canais;
            let esquerdo = input[base];
            // Mono vira estéreo repetindo; 5.1 e afins ficam nos dois primeiros
            // canais, que no Windows são justamente esquerdo e direito.
            let direito = if canais > 1 {
                input[base + 1]
            } else {
                esquerdo
            };
            [esquerdo, direito]
        };

        while self.pos < quadros as f64 {
            let i = self.pos.floor();
            let frac = (self.pos - i) as f32;
            let a = frame(i as isize);
            let proximo = i as isize + 1;
            // No último quadro do bloco não há "próximo" ainda: segura o valor.
            // O erro é de uma amostra e some na emenda com o bloco seguinte.
            let b = if (proximo as usize) < quadros {
                frame(proximo)
            } else {
                a
            };
            self.pending.push(a[0] + (b[0] - a[0]) * frac);
            self.pending.push(a[1] + (b[1] - a[1]) * frac);
            self.pos += self.ratio;
        }
        // Rebase para o próximo bloco: o que sobrou de `pos` continua valendo.
        self.pos -= quadros as f64;
        self.prev = frame(quadros as isize - 1);

        let completos = self.pending.len() / FRAME_INTERLEAVED * FRAME_INTERLEAVED;
        if completos > 0 {
            out.extend_from_slice(&self.pending[..completos]);
            self.pending.drain(..completos);
        }
    }
}

/// Junta canais separados (`[esquerdo...]`, `[direito...]`) em amostras
/// intercaladas (`[e, d, e, d...]`), que é como o resto deste arquivo trabalha.
///
/// O Mac entrega o som assim, um bloco por canal; o Windows já entrega
/// intercalado. Canais de tamanhos diferentes param no menor.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn intercalar(canais: &[&[f32]], saida: &mut Vec<f32>) {
    let quadros = canais.iter().map(|c| c.len()).min().unwrap_or(0);
    saida.clear();
    saida.reserve(quadros * canais.len());
    for i in 0..quadros {
        for canal in canais {
            saida.push(canal[i]);
        }
    }
}

/// O caminho do som depois da captura: ajusta para 48 kHz estéreo, aplica o
/// ganho, codifica em Opus e entrega à conexão.
///
/// É o mesmo que a chamada de retorno do Windows faz por dentro, separado aqui
/// para o Mac usar e para ser testado em qualquer sistema.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
pub struct Processador {
    shaper: Shaper,
    codificador: crate::opus_puro::Codificador,
    ganho: std::sync::Arc<Gain>,
    tx: tokio::sync::mpsc::Sender<Packet>,
    quadros: Vec<f32>,
    saida: Vec<u8>,
    avisou_corte: bool,
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
impl Processador {
    pub fn novo(
        taxa: u32,
        canais: usize,
        tx: tokio::sync::mpsc::Sender<Packet>,
        ganho: std::sync::Arc<Gain>,
    ) -> Result<Self, String> {
        Ok(Self {
            shaper: Shaper::new(taxa, canais),
            codificador: crate::opus_puro::Codificador::novo()?,
            ganho,
            tx,
            quadros: Vec::with_capacity(FRAME_INTERLEAVED * 4),
            // Teto folgado para um quadro de 20 ms a 96 kbps (~240 bytes).
            saida: vec![0u8; 4000],
            avisou_corte: false,
        })
    }

    /// Um bloco de amostras intercaladas, do tamanho que vier.
    pub fn empurrar(&mut self, amostras: &[f32]) {
        self.shaper.push(amostras, &mut self.quadros);
        if apply_gain(&mut self.quadros, self.ganho.get()) && !self.avisou_corte {
            self.avisou_corte = true;
            eprintln!(
                "Áudio: o ganho está alto demais para o volume do computador e o \
                 som está sendo cortado."
            );
        }
        for quadro in self.quadros.as_chunks::<FRAME_INTERLEAVED>().0 {
            match self.codificador.codificar(quadro, &mut self.saida) {
                // `try_send`, como no Windows: quem chama é a fila do sistema,
                // e esperar a rede ali engasgaria a captura.
                Ok(n) => {
                    if self
                        .tx
                        .try_send(Packet {
                            data: self.saida[..n].to_vec(),
                            duration: FRAME,
                        })
                        .is_err()
                    {
                        DROPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                Err(e) => eprintln!("Falha ao codificar áudio: {e}"),
            }
        }
        self.quadros.clear();
    }
}

// A condição acompanha a das dependências no Cargo.toml, e o motivo está lá:
// o Opus do `audiopus_sys` só existe pronto para x86 e x64. Windows em ARM cai
// no stub abaixo, junto com Linux e macOS.
#[cfg(all(windows, any(target_arch = "x86", target_arch = "x86_64")))]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use audiopus::coder::Encoder;
    use audiopus::{Application, Bitrate, Channels, SampleRate};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    use super::{Packet, Shaper, FRAME, FRAME_INTERLEAVED};

    /// 96 kbps em estéreo: transparente o bastante para música e barato o
    /// bastante para 4G. O vídeo, ao lado, usa muito mais que isso.
    const BITRATE: i32 = 96_000;

    /// Captura em curso. Cair fora de escopo para a captura.
    pub struct Capture {
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for Capture {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    /// Liga a captura do som que **sai** pelo alto-falante.
    ///
    /// A thread própria não é enfeite: o fluxo do WASAPI não é `Send`, então
    /// precisa nascer e morrer na mesma thread. Ela fica parada esperando o
    /// sinal de desligar - quem trabalha é a chamada de retorno da placa.
    pub fn start(
        tx: tokio::sync::mpsc::Sender<Packet>,
        gain: Arc<super::Gain>,
    ) -> Result<Capture, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let sinal = Arc::clone(&stop);
        let (pronto_tx, pronto_rx) = std::sync::mpsc::channel::<Result<(), String>>();

        let thread = std::thread::spawn(move || match build_stream(tx, gain) {
            Err(e) => {
                let _ = pronto_tx.send(Err(e));
            }
            Ok(stream) => {
                let _ = pronto_tx.send(Ok(()));
                while !sinal.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                }
                drop(stream);
            }
        });

        match pronto_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Capture {
                stop,
                thread: Some(thread),
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("a placa de som não respondeu".to_string()),
        }
    }

    fn build_stream(
        tx: tokio::sync::mpsc::Sender<Packet>,
        gain: Arc<super::Gain>,
    ) -> Result<cpal::Stream, String> {
        let host = cpal::default_host();
        // O truque do loopback: **abrir o dispositivo de saída como entrada**.
        // O cpal liga o AUDCLNT_STREAMFLAGS_LOOPBACK sozinho nesse caso, e o
        // que chega é a mistura que iria para o alto-falante.
        let device = host
            .default_output_device()
            .ok_or("nenhum dispositivo de som encontrado")?;
        let suportado = device
            .default_output_config()
            .map_err(|e| format!("configuração de som: {e}"))?;

        if suportado.sample_format() != cpal::SampleFormat::F32 {
            // O modo compartilhado do WASAPI mistura em float; qualquer outra
            // coisa é fora do comum, e um palpite errado aqui viraria ruído.
            return Err(format!(
                "formato de som não suportado: {:?}",
                suportado.sample_format()
            ));
        }

        let taxa = suportado.sample_rate();
        let canais = suportado.channels() as usize;
        println!("Áudio: capturando a {taxa} Hz, {canais} canal(is)");

        let mut shaper = Shaper::new(taxa, canais);
        let encoder = Encoder::new(SampleRate::Hz48000, Channels::Stereo, Application::Audio)
            .map_err(|e| format!("codificador Opus: {e}"))?;
        let mut encoder = encoder;
        encoder
            .set_bitrate(Bitrate::BitsPerSecond(BITRATE))
            .map_err(|e| format!("taxa do Opus: {e}"))?;
        // Correção de erro embutida. O SDP já anunciava `useinbandfec=1` e o
        // codificador nunca a ligava - anunciar sem produzir é pior do que não
        // anunciar: o telefone conta com uma recuperação que não existe.
        //
        // Com ela, cada quadro leva uma versão comprimida do anterior, e um
        // pacote perdido é reconstruído em vez de virar buraco. Custa uns
        // poucos kbps e é exatamente o que falta numa rede móvel passando por
        // relay, onde perder pacote é rotina.
        encoder
            .set_inband_fec(true)
            .map_err(|e| format!("FEC do Opus: {e}"))?;
        // A perda que o codificador deve *supor*. Zero desliga a FEC na
        // prática; 10% é o meio-termo usado em telefonia móvel - protege sem
        // gastar metade da banda com redundância.
        encoder
            .set_packet_loss_perc(10)
            .map_err(|e| format!("perda esperada do Opus: {e}"))?;
        // Complexidade 5 em vez do padrão 10. A codificação roda na thread da
        // placa de som, que tem prazo de milissegundos: estourá-lo faz o
        // Windows descartar o bloco, e o que se ouve é picote. A 96 kbps
        // estéreo a diferença de qualidade entre 5 e 10 é inaudível; a de
        // custo de CPU é de duas a três vezes - e esta máquina está
        // codificando vídeo 1080p ao mesmo tempo.
        encoder
            .set_complexity(5)
            .map_err(|e| format!("complexidade do Opus: {e}"))?;

        let mut quadros: Vec<f32> = Vec::with_capacity(FRAME_INTERLEAVED * 4);
        // Um aviso por captura: um por bloco encheria o console 50 vezes por
        // segundo, que é ruído, não informação.
        let mut avisou_corte = false;
        // Teto folgado para um quadro de 20 ms a 96 kbps (~240 bytes).
        let mut saida = vec![0u8; 4000];

        let stream = device
            .build_input_stream(
                suportado.config(),
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    shaper.push(data, &mut quadros);
                    // O ganho é lido a cada bloco: mexer no controle do
                    // telefone tem efeito imediato, sem reabrir a captura.
                    if super::apply_gain(&mut quadros, gain.get()) && !avisou_corte {
                        avisou_corte = true;
                        eprintln!(
                            "Áudio: o ganho está alto demais para o volume do \
                             computador e o som está sendo cortado."
                        );
                    }
                    for quadro in quadros.as_chunks::<FRAME_INTERLEAVED>().0 {
                        match encoder.encode_float(quadro, &mut saida) {
                            Ok(n) => {
                                // `try_send`, nunca `send`: esta é a thread da
                                // placa de som. Bloquear aqui engasga o áudio
                                // do computador inteiro - melhor perder um
                                // quadro quando a rede não acompanha.
                                if tx
                                    .try_send(Packet {
                                        data: saida[..n].to_vec(),
                                        duration: FRAME,
                                    })
                                    .is_err()
                                {
                                    super::DROPPED
                                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                }
                            }
                            Err(e) => eprintln!("Falha ao codificar áudio: {e}"),
                        }
                    }
                    quadros.clear();
                },
                |e| eprintln!("Erro no fluxo de áudio: {e}"),
                None,
            )
            .map_err(|e| format!("não consegui abrir o som: {e}"))?;

        stream.play().map_err(|e| format!("som parado: {e}"))?;
        Ok(stream)
    }
}

/// No Mac: o som do sistema pelo ScreenCaptureKit (macOS 13 ou mais novo).
///
/// É o mesmo mecanismo da Gravação de Tela, e vale a mesma permissão — não há
/// driver de som para instalar, que era o jeito antigo (Soundflower,
/// BlackHole) e que ninguém deveria precisar fazer para ouvir o computador.
///
/// O ScreenCaptureKit não sabe capturar só som: ele abre um fluxo de tela e
/// entrega o som junto. A tela daqui é pedida no menor tamanho e no menor
/// ritmo possíveis, porque quem manda a imagem ao celular é o `capture.rs`.
///
/// O som do próprio Deskside fica de fora (`excludesCurrentProcessAudio`).
#[cfg(target_os = "macos")]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass};
    use objc2_core_audio_types::{AudioBuffer, AudioBufferList};
    use objc2_core_media::{
        CMAudioFormatDescriptionGetStreamBasicDescription, CMSampleBuffer, CMTime,
    };
    use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
    use objc2_screen_capture_kit::{
        SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate,
        SCStreamOutput, SCStreamOutputType,
    };

    use super::{Packet, Processador};

    /// Captura em curso. Cair fora de escopo para a captura.
    pub struct Capture {
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for Capture {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    /// O que a captura precisa entre um bloco e outro. `None` até o primeiro
    /// bloco dizer a taxa e o número de canais.
    struct Estado {
        processador: Option<Processador>,
        tx: tokio::sync::mpsc::Sender<Packet>,
        ganho: Arc<super::Gain>,
        intercalado: Vec<f32>,
        /// Para o diário dizer uma vez só que o formato veio diferente do
        /// esperado: os blocos chegam dezenas de vezes por segundo.
        avisou_formato: bool,
    }

    define_class!(
        // SAFETY: NSObject não exige nada de quem herda dele, e esta classe
        // não implementa `Drop`.
        #[unsafe(super(NSObject))]
        #[name = "DesksideSaidaDeSom"]
        #[ivars = Mutex<Estado>]
        struct SaidaDeSom;

        unsafe impl NSObjectProtocol for SaidaDeSom {}

        unsafe impl SCStreamOutput for SaidaDeSom {
            #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
            fn chegou(&self, _stream: &SCStream, amostra: &CMSampleBuffer, tipo: SCStreamOutputType) {
                // A imagem pequena que o fluxo exige chega aqui também, e vai
                // fora (ver `abrir`).
                if tipo != SCStreamOutputType::Audio {
                    return;
                }
                if let Ok(mut estado) = self.ivars().lock() {
                    receber(&mut estado, amostra);
                }
            }
        }

        unsafe impl SCStreamDelegate for SaidaDeSom {
            #[unsafe(method(stream:didStopWithError:))]
            fn parou(&self, _stream: &SCStream, erro: &NSError) {
                crate::diario(&format!(
                    "Som do Mac: a captura parou: {}",
                    erro.localizedDescription()
                ));
            }
        }
    );

    impl SaidaDeSom {
        fn nova(estado: Estado) -> Retained<Self> {
            let this = Self::alloc().set_ivars(Mutex::new(estado));
            unsafe { msg_send![super(this), init] }
        }
    }

    /// `kAudioFormatFlagIsFloat` e `kAudioFormatFlagIsNonInterleaved`.
    const EM_FLOAT: u32 = 1 << 0;
    const SEPARADOS: u32 = 1 << 5;
    /// `kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment`.
    const ALINHADO: u32 = 1 << 0;

    /// Empresta os canais de um bloco de som a `usar`. `Ok(None)` se o bloco
    /// veio vazio; o erro é o código do sistema.
    ///
    /// A lista de canais tem tamanho variável, e o sistema quer o espaço
    /// **exato**: com lugar de sobra (cabiam oito canais, e o som tem dois) ele
    /// respondia -12737, "lista do tamanho errado", e nenhum som saía. Por isso
    /// se pergunta o tamanho antes.
    fn com_os_canais<R>(
        amostra: &CMSampleBuffer,
        usar: impl FnOnce(&[&[f32]]) -> R,
    ) -> Result<Option<R>, i32> {
        let mut tamanho = 0usize;
        // SAFETY: só pergunta o tamanho; os destinos nulos dizem isso.
        let r = unsafe {
            amostra.audio_buffer_list_with_retained_block_buffer(
                &mut tamanho,
                std::ptr::null_mut(),
                0,
                None,
                None,
                ALINHADO,
                std::ptr::null_mut(),
            )
        };
        if tamanho < std::mem::size_of::<AudioBufferList>() {
            return if r != 0 { Err(r) } else { Ok(None) };
        }
        // De 8 em 8 bytes: o alinhamento que a lista pede, por ter ponteiros.
        let mut memoria = vec![0u64; tamanho.div_ceil(8)];
        let lista = memoria.as_mut_ptr().cast::<AudioBufferList>();
        let mut bloco: *mut objc2_core_media::CMBlockBuffer = std::ptr::null_mut();
        // SAFETY: `lista` tem os `tamanho` bytes que o sistema pediu.
        let r = unsafe {
            amostra.audio_buffer_list_with_retained_block_buffer(
                std::ptr::null_mut(),
                lista,
                tamanho,
                None,
                None,
                ALINHADO,
                &mut bloco,
            )
        };
        if r != 0 {
            return Err(r);
        }
        // O bloco devolvido é nosso; soltá-lo no fim desta função é o que
        // libera a memória do som.
        let _bloco = std::ptr::NonNull::new(bloco)
            .map(|b| unsafe { objc2_core_foundation::CFRetained::from_raw(b) });
        // SAFETY: a lista declara um canal e os outros vêm logo depois, dentro
        // de `memoria`; cada um aponta para dentro de `_bloco`, vivo até aqui.
        let canais: Vec<&[f32]> = unsafe {
            let quantos = (*lista).mNumberBuffers as usize;
            let primeiro = std::ptr::addr_of!((*lista).mBuffers).cast::<AudioBuffer>();
            std::slice::from_raw_parts(primeiro, quantos)
                .iter()
                .filter(|b| !b.mData.is_null())
                .map(|b| {
                    std::slice::from_raw_parts(
                        b.mData as *const f32,
                        b.mDataByteSize as usize / std::mem::size_of::<f32>(),
                    )
                })
                .collect()
        };
        Ok((!canais.is_empty()).then(|| usar(&canais)))
    }

    fn receber(estado: &mut Estado, amostra: &CMSampleBuffer) {
        let Some(formato) = (unsafe { amostra.format_description() }) else {
            return;
        };
        let asbd = unsafe { CMAudioFormatDescriptionGetStreamBasicDescription(&formato) };
        if asbd.is_null() {
            return;
        }
        let asbd = unsafe { *asbd };
        if asbd.mFormatFlags & EM_FLOAT == 0 || asbd.mBitsPerChannel != 32 {
            // O ScreenCaptureKit entrega float de 32 bits; qualquer outra
            // coisa viraria ruído se lida como float.
            if !estado.avisou_formato {
                estado.avisou_formato = true;
                crate::diario(&format!(
                    "Som do Mac: formato inesperado (flags {:#x}, {} bits); som descartado",
                    asbd.mFormatFlags, asbd.mBitsPerChannel
                ));
            }
            return;
        }

        let intercalado = &mut estado.intercalado;
        let separados = asbd.mFormatFlags & SEPARADOS != 0;
        let lido = com_os_canais(amostra, |canais| {
            if separados {
                super::intercalar(canais, intercalado);
                canais.len()
            } else {
                intercalado.clear();
                intercalado.extend_from_slice(canais[0]);
                asbd.mChannelsPerFrame.max(1) as usize
            }
        });
        let n_canais = match lido {
            Ok(Some(n)) => n,
            Ok(None) => return,
            Err(r) => {
                if !estado.avisou_formato {
                    estado.avisou_formato = true;
                    crate::diario(&format!(
                        "Som do Mac: não consegui ler o bloco de som (erro {r})"
                    ));
                }
                return;
            }
        };

        if estado.processador.is_none() {
            let taxa = asbd.mSampleRate.round() as u32;
            crate::diario(&format!(
                "Som do Mac: primeiro bloco, {taxa} Hz, {n_canais} canal(is)"
            ));
            match Processador::novo(taxa, n_canais, estado.tx.clone(), estado.ganho.clone()) {
                Ok(p) => estado.processador = Some(p),
                Err(e) => {
                    crate::diario(&format!("Som do Mac: {e}"));
                    return;
                }
            }
        }
        if let Some(p) = estado.processador.as_mut() {
            p.empurrar(&estado.intercalado);
        }
    }

    /// Espera um bloco de conclusão do sistema, com prazo.
    fn esperar<T>(rx: &mpsc::Receiver<T>, o_que: &str) -> Result<T, String> {
        rx.recv_timeout(Duration::from_secs(5))
            .map_err(|_| format!("o Mac não respondeu ao {o_que}"))
    }

    fn erro(e: *mut NSError) -> Option<String> {
        unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string())
    }

    fn abrir(
        tx: tokio::sync::mpsc::Sender<Packet>,
        ganho: Arc<super::Gain>,
    ) -> Result<(Retained<SCStream>, Retained<SaidaDeSom>), String> {
        if !objc2::available!(macos = 13.0) {
            return Err("o som do computador exige macOS 13 ou mais novo".into());
        }

        // 1. Qual tela. O som não depende dela, mas o fluxo exige uma.
        let (conteudo_tx, conteudo_rx) =
            mpsc::channel::<Result<Retained<SCShareableContent>, String>>();
        let ao_listar = RcBlock::new(move |conteudo: *mut SCShareableContent, e: *mut NSError| {
            let r = match unsafe { Retained::retain(conteudo) } {
                Some(c) => Ok(c),
                None => Err(erro(e).unwrap_or_else(|| "sem tela para capturar".into())),
            };
            let _ = conteudo_tx.send(r);
        });
        unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&ao_listar) };
        let conteudo = esperar(&conteudo_rx, "pedido das telas")?
            .map_err(|e| format!("sem acesso à captura do Mac ({e}); libere a Gravação de Tela"))?;
        let tela = unsafe { conteudo.displays() }
            .firstObject()
            .ok_or("o Mac não listou nenhuma tela")?;

        // 2. O fluxo: som em 48 kHz estéreo, tela mínima.
        let filtro = unsafe {
            SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                &tela,
                &NSArray::new(),
            )
        };
        let config = unsafe { SCStreamConfiguration::new() };
        unsafe {
            config.setCapturesAudio(true);
            config.setExcludesCurrentProcessAudio(true);
            config.setSampleRate(super::SAMPLE_RATE as isize);
            config.setChannelCount(super::CHANNELS as isize);
            // Uma imagem pequena, mas não minúscula: 2x2 era o mínimo
            // possível, e um tamanho fora do comum é o tipo de coisa que o
            // sistema pode recusar sem dizer nada.
            config.setWidth(128);
            config.setHeight(72);
            config.setMinimumFrameInterval(CMTime::new(1, 1));
        }

        let saida = SaidaDeSom::nova(Estado {
            processador: None,
            tx,
            ganho,
            intercalado: Vec::new(),
            avisou_formato: false,
        });
        // Com delegado: se o Mac encerrar o fluxo, o motivo vai para o diário
        // em vez de o som simplesmente não chegar.
        let fluxo = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filtro,
                &config,
                Some(ProtocolObject::from_ref(&*saida)),
            )
        };
        // Uma fila só para o som: os blocos chegam em ordem, um de cada vez.
        let fila = dispatch2::DispatchQueue::new("br.com.deskside.som", None);
        // A saída de imagem também, mesmo jogando fora: sem ela o fluxo fica
        // com quadros sem destino, e não arriscamos que isso trave o som.
        for tipo in [SCStreamOutputType::Audio, SCStreamOutputType::Screen] {
            unsafe {
                fluxo.addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*saida),
                    tipo,
                    Some(&fila),
                )
            }
            .map_err(|e| format!("não consegui ligar o som: {}", e.localizedDescription()))?;
        }

        // 3. Começa.
        let (inicio_tx, inicio_rx) = mpsc::channel::<Option<String>>();
        let ao_comecar = RcBlock::new(move |e: *mut NSError| {
            let _ = inicio_tx.send(erro(e));
        });
        unsafe { fluxo.startCaptureWithCompletionHandler(Some(&ao_comecar)) };
        if let Some(e) = esperar(&inicio_rx, "início da captura")? {
            return Err(format!("o Mac não começou a captura do som: {e}"));
        }
        crate::diario("Som do Mac: captura iniciada; esperando o primeiro bloco");
        Ok((fluxo, saida))
    }

    /// Liga a captura do som do computador.
    ///
    /// Numa thread própria, como no Windows: os objetos do ScreenCaptureKit
    /// não podem mudar de thread, então nascem, vivem e param na mesma.
    pub fn start(
        tx: tokio::sync::mpsc::Sender<Packet>,
        gain: Arc<super::Gain>,
    ) -> Result<Capture, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let sinal = Arc::clone(&stop);
        let (pronto_tx, pronto_rx) = mpsc::channel::<Result<(), String>>();

        let thread = std::thread::spawn(move || match abrir(tx, gain) {
            Err(e) => {
                let _ = pronto_tx.send(Err(e));
            }
            Ok((fluxo, _saida)) => {
                let _ = pronto_tx.send(Ok(()));
                while !sinal.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                }
                let (fim_tx, fim_rx) = mpsc::channel::<()>();
                let ao_parar = RcBlock::new(move |_e: *mut NSError| {
                    let _ = fim_tx.send(());
                });
                unsafe { fluxo.stopCaptureWithCompletionHandler(Some(&ao_parar)) };
                let _ = fim_rx.recv_timeout(Duration::from_secs(2));
            }
        });

        match pronto_rx.recv_timeout(Duration::from_secs(12)) {
            Ok(Ok(())) => Ok(Capture {
                stop,
                thread: Some(thread),
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("o Mac não respondeu ao pedido de som".to_string()),
        }
    }

    #[cfg(test)]
    mod testes {
        use super::*;
        use objc2_core_audio_types::AudioStreamBasicDescription;
        use objc2_core_foundation::CFRetained;
        use std::ffi::c_void;
        use std::ptr::{null, null_mut, NonNull};

        #[link(name = "CoreMedia", kind = "framework")]
        extern "C" {
            fn CMAudioFormatDescriptionCreate(
                alocador: *const c_void,
                asbd: *const AudioStreamBasicDescription,
                tamanho_do_arranjo: usize,
                arranjo: *const c_void,
                tamanho_do_extra: usize,
                extra: *const c_void,
                extensoes: *const c_void,
                saida: *mut *mut c_void,
            ) -> i32;
            fn CMBlockBufferCreateWithMemoryBlock(
                alocador: *const c_void,
                memoria: *mut c_void,
                tamanho: usize,
                alocador_da_memoria: *const c_void,
                fonte: *const c_void,
                inicio: usize,
                usados: usize,
                opcoes: u32,
                saida: *mut *mut c_void,
            ) -> i32;
            fn CMAudioSampleBufferCreateReadyWithPacketDescriptions(
                alocador: *const c_void,
                dados: *mut c_void,
                formato: *mut c_void,
                quadros: isize,
                quando: CMTime,
                pacotes: *const c_void,
                saida: *mut *mut CMSampleBuffer,
            ) -> i32;
        }
        #[link(name = "CoreFoundation", kind = "framework")]
        extern "C" {
            /// "Não solte esta memória": ela é do teste.
            static kCFAllocatorNull: *const c_void;
        }

        /// Um bloco como os do ScreenCaptureKit: float, 48 kHz, um canal
        /// depois do outro.
        fn bloco(canais: u32, dados: &mut [f32]) -> CFRetained<CMSampleBuffer> {
            let quadros = dados.len() / canais as usize;
            let asbd = AudioStreamBasicDescription {
                mSampleRate: 48_000.0,
                mFormatID: u32::from_be_bytes(*b"lpcm"),
                // Float, empacotado, canais separados.
                mFormatFlags: EM_FLOAT | (1 << 3) | SEPARADOS,
                mBytesPerPacket: 4,
                mFramesPerPacket: 1,
                mBytesPerFrame: 4,
                mChannelsPerFrame: canais,
                mBitsPerChannel: 32,
                mReserved: 0,
            };
            unsafe {
                let mut formato = null_mut();
                let r = CMAudioFormatDescriptionCreate(
                    null(),
                    &asbd,
                    0,
                    null(),
                    0,
                    null(),
                    null(),
                    &mut formato,
                );
                assert_eq!(r, 0, "formato");
                let tamanho = std::mem::size_of_val(dados);
                let mut memoria = null_mut();
                let r = CMBlockBufferCreateWithMemoryBlock(
                    null(),
                    dados.as_mut_ptr().cast(),
                    tamanho,
                    kCFAllocatorNull,
                    null(),
                    0,
                    tamanho,
                    0,
                    &mut memoria,
                );
                assert_eq!(r, 0, "memória");
                let mut amostra = null_mut();
                let r = CMAudioSampleBufferCreateReadyWithPacketDescriptions(
                    null(),
                    memoria,
                    formato,
                    quadros as isize,
                    CMTime::new(0, 48_000),
                    null(),
                    &mut amostra,
                );
                assert_eq!(r, 0, "amostra");
                CFRetained::from_raw(NonNull::new(amostra).unwrap())
            }
        }

        #[test]
        fn le_os_dois_canais_de_um_bloco() {
            let mut dados: Vec<f32> = (0..960).map(|i| i as f32).collect();
            let amostra = bloco(2, &mut dados);
            let lido = com_os_canais(&amostra, |canais| {
                let mut junto = Vec::new();
                super::super::intercalar(canais, &mut junto);
                (canais.len(), junto)
            });
            let (quantos, junto) = lido.expect("o sistema recusou").expect("bloco vazio");
            assert_eq!((quantos, junto.len()), (2, 960));
            // Esquerda e direita do mesmo instante, lado a lado.
            assert_eq!(&junto[..4], &[0.0, 480.0, 1.0, 481.0]);
        }

        /// O caminho inteiro: blocos do Mac entram, pacotes de Opus saem.
        #[test]
        fn o_som_do_mac_vira_pacotes() {
            let (tx, mut rx) = tokio::sync::mpsc::channel(64);
            let mut estado = Estado {
                processador: None,
                tx,
                ganho: Arc::new(super::super::Gain::new(1.0)),
                intercalado: Vec::new(),
                avisou_formato: false,
            };
            for _ in 0..10 {
                let mut dados: Vec<f32> = (0..1920)
                    .map(|i| ((i % 960) as f32 * 0.05).sin() * 0.5)
                    .collect();
                let amostra = bloco(2, &mut dados);
                receber(&mut estado, &amostra);
            }
            assert!(!estado.avisou_formato);
            // Dez blocos de 20 ms.
            let mut pacotes = 0;
            while let Ok(p) = rx.try_recv() {
                assert!(!p.data.is_empty());
                pacotes += 1;
            }
            assert!((9..=10).contains(&pacotes), "{pacotes} pacotes");
        }

        /// Guarda o motivo da correção: quanto espaço a mais o sistema aceita.
        #[test]
        fn espaco_de_sobra_na_lista() {
            let mut dados = vec![0f32; 960];
            let amostra = bloco(2, &mut dados);
            let mut memoria = [0u64; 32];
            for tamanho in [40usize, 56, 136] {
                let mut b = null_mut();
                let r = unsafe {
                    amostra.audio_buffer_list_with_retained_block_buffer(
                        null_mut(),
                        memoria.as_mut_ptr().cast(),
                        tamanho,
                        None,
                        None,
                        ALINHADO,
                        &mut b,
                    )
                };
                println!("lista de {tamanho} bytes para 2 canais: {r}");
                let _ = NonNull::new(b).map(|b| unsafe { CFRetained::from_raw(b) });
                if tamanho == 40 {
                    assert_eq!(r, 0);
                }
            }
        }
    }
}

/// No Linux: o que vai para o alto-falante, pelo PipeWire.
///
/// Um fluxo de gravação com `stream.capture.sink`: em vez de um microfone, o
/// PipeWire o liga ao "monitor" da saída de som padrão — e o religa sozinho
/// se a pessoa trocar de saída. Sem portal e sem janela de permissão, no
/// Wayland e no X11. O formato é pedido pronto (48 kHz, estéreo, `f32`), e o
/// PipeWire converte o que a placa tiver.
///
/// **Sem o ganho do app.** O monitor do PipeWire entrega o som **antes** do
/// volume do computador — e antes do mudo: medido com um tom, o nível gravado
/// foi o mesmo em 100%, em 10% e no mudo. O truque do Windows (computador
/// baixinho, ganho alto no telefone) não é preciso aqui, e o ganho alto só
/// cortaria o som. O computador pode ficar mudo, e o telefone ouve normal.
#[cfg(target_os = "linux")]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    use super::{Packet, Processador, CHANNELS, SAMPLE_RATE};

    /// Captura em curso. Cair fora de escopo para a captura.
    pub struct Capture {
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for Capture {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    struct Dados {
        formato: pipewire::spa::param::audio::AudioInfoRaw,
        processador: Option<Processador>,
        tx: tokio::sync::mpsc::Sender<Packet>,
        ganho: Arc<super::Gain>,
        amostras: Vec<f32>,
    }

    fn gravar(
        tx: tokio::sync::mpsc::Sender<Packet>,
        ganho: Arc<super::Gain>,
        pronto: mpsc::Sender<Result<(), String>>,
        parar: Arc<AtomicBool>,
    ) -> Result<(), String> {
        use pipewire as pw;
        use pw::spa;
        use pw::spa::param::format::{MediaSubtype, MediaType};
        use pw::spa::pod::Pod;

        pw::init();
        let laco = pw::main_loop::MainLoopRc::new(None).map_err(|e| e.to_string())?;
        let contexto = pw::context::ContextRc::new(&laco, None).map_err(|e| e.to_string())?;
        let nucleo = contexto
            .connect_rc(None)
            .map_err(|_| "este Linux não usa o PipeWire, e é por ele que o som sai".to_string())?;
        let fluxo = pw::stream::StreamRc::new(
            nucleo,
            "Deskside",
            pw::properties::properties! {
                *pw::keys::MEDIA_TYPE => "Audio",
                *pw::keys::MEDIA_CATEGORY => "Capture",
                *pw::keys::MEDIA_ROLE => "Music",
                *pw::keys::STREAM_CAPTURE_SINK => "true",
                *pw::keys::NODE_NAME => "deskside-som",
                *pw::keys::APP_NAME => "Deskside",
            },
        )
        .map_err(|e| e.to_string())?;

        let dados = Dados {
            formato: Default::default(),
            processador: None,
            tx,
            ganho,
            amostras: Vec::new(),
        };
        let _ouvinte = fluxo
            .add_local_listener_with_user_data(dados)
            .param_changed(|_, d, id, param| {
                let Some(param) = param else { return };
                if id != pw::spa::param::ParamType::Format.as_raw() {
                    return;
                }
                if !matches!(
                    pw::spa::param::format_utils::parse_format(param),
                    Ok((MediaType::Audio, MediaSubtype::Raw))
                ) {
                    return;
                }
                if d.formato.parse(param).is_err() {
                    return;
                }
                // O formato combinado: quase sempre o pedido, mas quem decide
                // é o PipeWire, e o `Shaper` acerta o que vier.
                let (taxa, canais) = (d.formato.rate(), d.formato.channels().max(1) as usize);
                match Processador::novo(taxa, canais, d.tx.clone(), Arc::clone(&d.ganho)) {
                    Ok(p) => d.processador = Some(p),
                    Err(e) => crate::diario(&format!("Áudio: codificador: {e}")),
                }
            })
            .process(|fluxo, d| {
                let Some(mut buffer) = fluxo.dequeue_buffer() else {
                    return;
                };
                let Some(dado) = buffer.datas_mut().first_mut() else {
                    return;
                };
                let (inicio, ocupado) = {
                    let pedaco = dado.chunk();
                    (pedaco.offset() as usize, pedaco.size() as usize)
                };
                let Some(bytes) = dado.data() else { return };
                if ocupado == 0 || inicio + ocupado > bytes.len() {
                    return;
                }
                d.amostras.clear();
                d.amostras.extend(
                    bytes[inicio..inicio + ocupado]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| f32::from_le_bytes(*b)),
                );
                if let Some(p) = d.processador.as_mut() {
                    p.empurrar(&d.amostras);
                }
            })
            .register()
            .map_err(|e| e.to_string())?;

        let mut formato = spa::param::audio::AudioInfoRaw::new();
        formato.set_format(spa::param::audio::AudioFormat::F32LE);
        formato.set_rate(SAMPLE_RATE);
        formato.set_channels(CHANNELS as u32);
        let mut posicoes = [0u32; spa::sys::SPA_AUDIO_MAX_CHANNELS as usize];
        posicoes[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
        posicoes[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
        formato.set_position(posicoes);
        let objeto = spa::pod::Object {
            type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
            id: spa::param::ParamType::EnumFormat.as_raw(),
            properties: formato.into(),
        };
        let bytes = spa::pod::serialize::PodSerializer::serialize(
            std::io::Cursor::new(Vec::new()),
            &spa::pod::Value::Object(objeto),
        )
        .map_err(|e| format!("{e:?}"))?
        .0
        .into_inner();
        let mut parametros = [Pod::from_bytes(&bytes).ok_or("formato inválido")?];
        fluxo
            .connect(
                spa::utils::Direction::Input,
                None,
                pw::stream::StreamFlags::AUTOCONNECT
                    | pw::stream::StreamFlags::MAP_BUFFERS
                    | pw::stream::StreamFlags::RT_PROCESS,
                &mut parametros,
            )
            .map_err(|e| e.to_string())?;

        let _ = pronto.send(Ok(()));
        // Em voltas curtas, como a tela (ver `wayland::receber`).
        while !parar.load(Ordering::Relaxed) {
            laco.loop_()
                .iterate(pw::loop_::Timeout::Finite(Duration::from_millis(100)));
        }
        Ok(())
    }

    /// Liga a captura do som do computador, numa thread própria: os objetos
    /// do PipeWire vivem e morrem no laço que os criou.
    pub fn start(
        tx: tokio::sync::mpsc::Sender<Packet>,
        _gain: Arc<super::Gain>,
    ) -> Result<Capture, String> {
        // Ganho fixo em 1 (ver acima).
        let gain = Arc::new(super::Gain::new(1.0));
        let stop = Arc::new(AtomicBool::new(false));
        let sinal = Arc::clone(&stop);
        let (pronto_tx, pronto_rx) = mpsc::channel::<Result<(), String>>();
        let thread = std::thread::Builder::new()
            .name("deskside-som".into())
            .spawn(move || {
                if let Err(e) = gravar(tx, gain, pronto_tx.clone(), sinal) {
                    crate::diario(&format!("Áudio: {e}"));
                    let _ = pronto_tx.send(Err(e));
                }
            })
            .map_err(|e| e.to_string())?;
        match pronto_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Capture {
                stop,
                thread: Some(thread),
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("o PipeWire não respondeu".to_string()),
        }
    }
}

#[cfg(not(any(
    all(windows, any(target_arch = "x86", target_arch = "x86_64")),
    target_os = "macos",
    target_os = "linux"
)))]
mod imp {
    use super::Packet;

    /// Sem captura aqui: no Windows em ARM falta o Opus pronto (ver
    /// `Cargo.toml`). O resto do agente funciona igual — tela, teclado,
    /// mouse, arquivos —, só não vai som.
    pub struct Capture;

    pub fn start(
        _tx: tokio::sync::mpsc::Sender<Packet>,
        _gain: std::sync::Arc<super::Gain>,
    ) -> Result<Capture, String> {
        Err("captura de som indisponível nesta plataforma".to_string())
    }
}

pub use imp::{start, Capture};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canais_separados_viram_intercalados() {
        let mut saida = Vec::new();
        intercalar(&[&[1.0, 2.0, 3.0], &[-1.0, -2.0, -3.0]], &mut saida);
        assert_eq!(saida, vec![1.0, -1.0, 2.0, -2.0, 3.0, -3.0]);
        // Tamanhos diferentes param no menor, em vez de ler fora do bloco.
        intercalar(&[&[1.0, 2.0], &[9.0]], &mut saida);
        assert_eq!(saida, vec![1.0, 9.0]);
    }

    #[test]
    fn o_processador_entrega_um_pacote_por_quadro_de_20_ms() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        let ganho = std::sync::Arc::new(Gain::new(1.0));
        let mut p = Processador::novo(48_000, 2, tx, ganho).unwrap();
        // Blocos de tamanho que não casa com 20 ms, como a captura entrega:
        // cada um tem 500 quadros estéreo (1000 amostras intercaladas).
        let bloco: Vec<f32> = (0..1_000)
            .map(|i| ((i as f32) * 0.05).sin() * 0.3)
            .collect();
        for _ in 0..4 {
            p.empurrar(&bloco);
        }
        p.empurrar(&bloco[..800]);
        // 2400 quadros estéreo são 50 ms: dois quadros de 20 ms cheios, e o
        // resto espera o próximo bloco.
        let mut pacotes = 0;
        while let Ok(pacote) = rx.try_recv() {
            assert_eq!(pacote.duration, FRAME);
            assert!(!pacote.data.is_empty());
            pacotes += 1;
        }
        assert_eq!(pacotes, 2);
    }

    /// Um bloco de `frames` quadros com um valor por canal, para conferir de
    /// onde cada amostra veio.
    fn bloco(frames: usize, canais: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(frames * canais);
        for i in 0..frames {
            for c in 0..canais {
                v.push(i as f32 + c as f32 / 10.0);
            }
        }
        v
    }

    #[test]
    fn ja_na_taxa_certa_o_som_passa_igual() {
        let mut shaper = Shaper::new(48_000, 2);
        assert!(shaper.passthrough());
        let entrada = bloco(FRAME_SAMPLES, 2);
        let mut saida = Vec::new();
        shaper.push(&entrada, &mut saida);
        assert_eq!(saida.len(), FRAME_INTERLEAVED);
        // Sem reamostragem, as amostras têm que ser as mesmas - qualquer
        // "quase igual" aqui seria distorção introduzida à toa.
        assert_eq!(saida[0], 0.0);
        assert_eq!(saida[1], 0.1);
        assert_eq!(saida[2], 1.0);
    }

    #[test]
    fn quadro_incompleto_espera_o_proximo_bloco() {
        // A placa entrega blocos de tamanho arbitrário; o Opus só aceita
        // quadros exatos. Meio quadro não pode virar quadro.
        let mut shaper = Shaper::new(48_000, 2);
        let mut saida = Vec::new();
        shaper.push(&bloco(FRAME_SAMPLES / 2, 2), &mut saida);
        assert!(saida.is_empty(), "meio quadro não devia sair");
        shaper.push(&bloco(FRAME_SAMPLES / 2, 2), &mut saida);
        assert_eq!(saida.len(), FRAME_INTERLEAVED);
    }

    #[test]
    fn bloco_grande_vira_varios_quadros() {
        let mut shaper = Shaper::new(48_000, 2);
        let mut saida = Vec::new();
        shaper.push(&bloco(FRAME_SAMPLES * 3, 2), &mut saida);
        assert_eq!(saida.len(), FRAME_INTERLEAVED * 3);
    }

    #[test]
    fn mono_vira_estereo() {
        // Placa mono existe, e mandar um canal só onde o Opus espera dois
        // faria o som sair pela metade (ou virar ruído).
        let mut shaper = Shaper::new(48_000, 1);
        assert!(!shaper.passthrough());
        let mut saida = Vec::new();
        shaper.push(&bloco(FRAME_SAMPLES, 1), &mut saida);
        assert_eq!(saida.len(), FRAME_INTERLEAVED);
        assert_eq!(saida[0], saida[1], "os dois canais deviam ser iguais");
        assert_eq!(saida[2], saida[3]);
    }

    #[test]
    fn cinco_pontos_um_fica_nos_dois_primeiros_canais() {
        let mut shaper = Shaper::new(48_000, 6);
        let mut saida = Vec::new();
        shaper.push(&bloco(FRAME_SAMPLES, 6), &mut saida);
        assert_eq!(saida.len(), FRAME_INTERLEAVED);
        assert_eq!(saida[0], 0.0);
        assert_eq!(saida[1], 0.1);
    }

    #[test]
    fn quarenta_e_quatro_vira_quarenta_e_oito() {
        // 44,1 kHz é a outra taxa comum. Sem reamostrar, o Opus recusaria o
        // quadro - e se aceitasse, o som sairia com o tom errado.
        let mut shaper = Shaper::new(44_100, 2);
        assert!(!shaper.passthrough());
        let mut saida = Vec::new();
        // Um segundo de som: 44 100 quadros de entrada devem virar ~48 000 de
        // saída (só saem os quadros completos, então o resto fica guardado).
        shaper.push(&bloco(44_100, 2), &mut saida);
        let quadros_saida = saida.len() / CHANNELS;
        assert!(
            (47_000..=48_000).contains(&quadros_saida),
            "esperava ~48 000 quadros, saíram {quadros_saida}"
        );
    }

    #[test]
    fn a_reamostragem_continua_entre_blocos() {
        // O erro clássico: reiniciar a fase a cada bloco, o que faz o som
        // ganhar um estalo periódico. Dois blocos seguidos têm que render o
        // mesmo total que um bloco do dobro do tamanho.
        let mut um = Shaper::new(44_100, 2);
        let mut a = Vec::new();
        um.push(&bloco(1000, 2), &mut a);
        um.push(&bloco(1000, 2), &mut a);

        let mut outro = Shaper::new(44_100, 2);
        let mut b = Vec::new();
        outro.push(&bloco(2000, 2), &mut b);

        assert_eq!(a.len(), b.len());
    }

    #[test]
    fn bloco_vazio_nao_quebra() {
        let mut shaper = Shaper::new(48_000, 2);
        let mut saida = Vec::new();
        shaper.push(&[], &mut saida);
        assert!(saida.is_empty());
    }

    #[test]
    fn ganho_neutro_nao_toca_no_som() {
        let mut som = vec![0.5, -0.25, 0.125];
        assert!(!apply_gain(&mut som, 1.0));
        assert_eq!(som, vec![0.5, -0.25, 0.125]);
    }

    #[test]
    fn ganho_amplifica_o_computador_baixinho() {
        // O caso de uso: computador no volume mínimo, telefone no volume certo.
        let mut som = vec![0.02, -0.02];
        assert!(!apply_gain(&mut som, 20.0));
        assert!((som[0] - 0.4).abs() < 1e-6, "{som:?}");
        assert!((som[1] + 0.4).abs() < 1e-6, "{som:?}");
    }

    #[test]
    fn ganho_alto_demais_corta_e_avisa() {
        // Sem o corte, o valor passaria de 1.0 e o Opus receberia lixo.
        let mut som = vec![0.5, -0.5, 0.1];
        assert!(apply_gain(&mut som, 4.0), "devia avisar o corte");
        assert_eq!(som[0], 1.0);
        assert_eq!(som[1], -1.0);
        assert!((som[2] - 0.4).abs() < 1e-6);
    }

    #[test]
    fn ganho_zero_silencia() {
        let mut som = vec![0.9, -0.9];
        assert!(!apply_gain(&mut som, 0.0));
        assert_eq!(som, vec![0.0, -0.0]);
    }

    #[test]
    fn ganho_recusa_valor_impossivel() {
        // Mensagem adulterada não pode virar estouro no ouvido de ninguém.
        let g = Gain::new(1.0);
        g.set(1000.0);
        assert_eq!(g.get(), Gain::MAX);
        g.set(-5.0);
        assert_eq!(g.get(), 0.0);
        g.set(f32::NAN);
        assert_eq!(g.get(), 1.0);
        g.set(3.5);
        assert_eq!(g.get(), 3.5);
    }

    #[test]
    fn um_quadro_tem_vinte_milissegundos() {
        // Se estes números discordarem, o áudio chega com o relógio errado e
        // o app o toca acelerado ou lento.
        assert_eq!(
            FRAME_SAMPLES as u32 * 1000 / SAMPLE_RATE,
            FRAME.as_millis() as u32
        );
        assert_eq!(FRAME_INTERLEAVED, FRAME_SAMPLES * CHANNELS);
    }
}
