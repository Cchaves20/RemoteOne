//! Transmissão de vídeo por WebRTC (Fase 2 do `docs/webrtc-plano.md`).
//!
//! Na Fase 1 este módulo só acompanhava as sessões pelos logs. Agora ele mantém
//! as conexões de verdade: recebe a oferta de um app, responde, troca candidatos
//! ICE e escreve os quadros H.264 na faixa de vídeo.
//!
//! Duas coisas moldam o desenho:
//!
//! - **Um agente atende vários apps.** O `session_id` vem do backend justamente
//!   para isso, então tudo aqui é indexado por sessão. O quadro é codificado
//!   **uma vez** e a mesma amostra vai para todas as faixas: o custo de CPU não
//!   cresce com o número de espectadores, só o de rede.
//! - **As respostas não podem ser enviadas daqui.** Quem tem o WebSocket é o
//!   laço principal do cliente. Então o que precisa voltar ao backend sai por um
//!   canal (`Signal`), e o laço encaminha. É isso que permite ao `webrtc-rs`
//!   chamar de volta de dentro das tarefas dele sem precisar do WebSocket.
//!
//! Desde a 0.21 o `webrtc-rs` não tem mais *callbacks* por conexão: os eventos
//! chegam a um [`PeerConnectionEventHandler`] (aqui, [`Eventos`]), e o estado
//! da conexão não se consulta, se acompanha — por isso cada sessão guarda se
//! está conectada.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rtc::interceptor::{Interceptor, Packet, Slot, StreamInfo, TaggedPacket};
use rtc::media::Sample;
use rtc::media_stream::MediaStreamTrack;
use rtc::peer_connection::configuration::media_engine::{MIME_TYPE_H264, MIME_TYPE_OPUS};
use rtc::rtcp::payload_feedbacks::full_intra_request::FullIntraRequest;
use rtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use rtc::rtcp::receiver_report::ReceiverReport;
use rtc::rtcp::reception_report::ReceptionReport;
use rtc::rtp_transceiver::rtp_sender::{
    RTCRtpCodec, RTCRtpCodecParameters, RTCRtpCodingParameters, RTCRtpEncodingParameters,
    RtpCodecKind,
};
use rtc::rtp_transceiver::{PayloadType, RTCRtpTransceiverDirection};
use rtc::sansio::Protocol;
use tokio::sync::mpsc::UnboundedSender;
use webrtc::data_channel::{DataChannel, DataChannelEvent, RTCDataChannelState};
use webrtc::media_stream::track_local::static_sample::TrackLocalStaticSample;
use webrtc::media_stream::track_local::TrackLocal;
use webrtc::peer_connection::{
    register_default_interceptors, MediaEngine, PeerConnection, PeerConnectionBuilder,
    PeerConnectionEventHandler, RTCConfiguration, RTCConfigurationBuilder, RTCIceCandidateInit,
    RTCIceGatheringState, RTCIceServer, RTCPeerConnectionIceEvent, RTCPeerConnectionState,
    RTCSessionDescription, Registry,
};
use webrtc::rtp_transceiver::RtpSender;

use crate::datachannel::{InputEnvelope, Pergunta, PERGUNTAS_CHANNEL};
use crate::h264::EncodedFrame;

/// O que precisa voltar ao backend. O laço do cliente converte em
/// [`crate::protocol::ClientMessage`] e envia pelo WebSocket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    Answer {
        session_id: String,
        sdp: String,
    },
    Ice {
        session_id: String,
        candidate: String,
        sdp_mid: Option<String>,
        sdp_mline_index: Option<u32>,
    },
}

/// Nome do canal de dados de entrada. Tem que casar com o que o app cria.
pub const INPUT_CHANNEL: &str = "input";

/// Onde as conexões escutam. O curinga vira um endereço por interface de
/// rede (cada um, um candidato `host`); as duas famílias, como a versão
/// anterior da biblioteca fazia sozinha.
const ENDERECOS_UDP: [&str; 2] = ["0.0.0.0:0", "[::]:0"];

/// A posição do [`OuvidoDeRtcp`] entre os interceptadores: o último, para
/// ver o RTCP depois de todos os outros (como no exemplo `rtcp-processing`
/// da biblioteca).
const POSICAO_DO_OUVIDO: usize = 14_000;

/// Uma faixa que sai daqui, com o que é preciso para escrever nela.
///
/// O SSRC é nosso; o tipo de carga (*payload type*) é o que a negociação
/// escolheu, e só se sabe depois dela.
#[derive(Clone)]
struct Faixa {
    track: Arc<TrackLocalStaticSample>,
    ssrc: u32,
    payload_type: PayloadType,
}

impl Faixa {
    async fn escrever(&self, sample: &Sample) -> Result<(), webrtc::error::Error> {
        self.track
            .sample_writer(self.ssrc, self.payload_type)
            .write_sample(sample)
            .await
    }
}

/// Uma sessão: a conexão com um app e as faixas por onde a tela e o som saem.
struct Peer {
    connection: Arc<dyn PeerConnection>,
    /// Se a conexão está de pé agora (ver [`Eventos::on_connection_state_change`]).
    conectada: Arc<AtomicBool>,
    /// `None` quando o computador não tem como codificar H.264: a sessão
    /// existe pela entrada e pelo som, e a tela segue em JPEG.
    imagem: Option<Faixa>,
}

/// As faixas de som das sessões abertas, para quem manda o som.
///
/// O som sai por uma tarefa própria, e não pelo laço principal: lá ele
/// esperava cada quadro de imagem ser codificado (dezenas de milissegundos no
/// processador), a fila enchia e quadros de som eram jogados fora — o som
/// picotado. Esta lista é o que a tarefa precisa saber das sessões, sem tocar
/// no resto delas.
#[derive(Clone, Default)]
pub struct SaidaDeSom(Arc<Mutex<Vec<FaixaDeSom>>>);

struct FaixaDeSom {
    sessao: String,
    conectada: Arc<AtomicBool>,
    faixa: Faixa,
}

impl SaidaDeSom {
    fn por(&self, sessao: &str, conectada: Arc<AtomicBool>, faixa: Faixa) {
        if let Ok(mut l) = self.0.lock() {
            l.retain(|f| f.sessao != sessao);
            l.push(FaixaDeSom {
                sessao: sessao.to_string(),
                conectada,
                faixa,
            });
        }
    }

    fn tirar(&self, sessao: &str) {
        if let Ok(mut l) = self.0.lock() {
            l.retain(|f| f.sessao != sessao);
        }
    }

    /// As faixas de sessões conectadas agora.
    fn conectadas(&self) -> Vec<(String, Faixa)> {
        self.0
            .lock()
            .map(|l| {
                l.iter()
                    .filter(|f| f.conectada.load(Ordering::Acquire))
                    .map(|f| (f.sessao.clone(), f.faixa.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Se alguma sessão conectada tem faixa de som - isto é, se vale capturar.
    pub fn alguem_ouvindo(&self) -> bool {
        !self.conectadas().is_empty()
    }

    /// Escreve um quadro de som em todas as faixas conectadas.
    pub async fn escrever(&self, data: &[u8], duration: Duration) {
        let sample = Sample {
            data: data.to_vec().into(),
            duration,
            ..Sample::new(Instant::now())
        };
        // A lista é copiada antes: o cadeado não atravessa o `await`.
        for (sessao, faixa) in self.conectadas() {
            if let Err(e) = faixa.escrever(&sample).await {
                eprintln!("falha ao enviar som ({sessao}): {e}");
            }
        }
    }
}

/// Liga o canal das perguntas: avisa que este agente o entende e passa cada
/// pergunta ao laço principal.
///
/// O aviso sai na hora se o canal já chegou aberto, e na abertura se não: a
/// biblioteca entrega o canal ora antes, ora depois de ele abrir, e um aviso a
/// mais não atrapalha o app (ele só marca que pode perguntar).
async fn abrir_perguntas(
    canal: Arc<dyn DataChannel>,
    perguntas: UnboundedSender<PerguntaRecebida>,
) {
    if matches!(canal.ready_state().await, Ok(RTCDataChannelState::Open)) {
        let _ = canal.send_text(&crate::datachannel::pronto()).await;
    }
    while let Some(evento) = canal.poll().await {
        match evento {
            DataChannelEvent::OnOpen => {
                let _ = canal.send_text(&crate::datachannel::pronto()).await;
            }
            DataChannelEvent::OnMessage(message) => {
                match serde_json::from_slice::<Pergunta>(&message.data) {
                    Ok(pergunta) => {
                        let _ = perguntas.send(PerguntaRecebida {
                            pergunta,
                            canal: Arc::clone(&canal),
                        });
                    }
                    Err(e) => {
                        // Um tipo que este agente não conhece: o app desiste
                        // daquela pergunta por aqui e a faz pelo servidor.
                        let id = serde_json::from_slice::<serde_json::Value>(&message.data)
                            .ok()
                            .and_then(|v| v.get("id").and_then(|i| i.as_u64()));
                        let _ = canal
                            .send_text(&crate::datachannel::erro(id, &format!("{e}")))
                            .await;
                    }
                }
            }
            DataChannelEvent::OnClose => break,
            _ => {}
        }
    }
}

/// Lê o canal de entrada (teclado, mouse) e passa cada comando ao laço
/// principal.
async fn ler_entrada(canal: Arc<dyn DataChannel>, input: UnboundedSender<InputEnvelope>) {
    while let Some(evento) = canal.poll().await {
        match evento {
            DataChannelEvent::OnMessage(message) => {
                match serde_json::from_slice::<InputEnvelope>(&message.data) {
                    Ok(envelope) => {
                        if input.send(envelope).is_err() {
                            break; // laço principal encerrou
                        }
                    }
                    Err(e) => eprintln!("Entrada inválida no canal: {e}"),
                }
            }
            DataChannelEvent::OnClose => break,
            _ => {}
        }
    }
}

/// Uma pergunta da tela, com o canal por onde a resposta volta.
pub struct PerguntaRecebida {
    pub pergunta: Pergunta,
    pub canal: Arc<dyn DataChannel>,
}

/// O que acontece numa conexão, do lado de dentro da biblioteca.
///
/// Roda na tarefa da própria conexão: o que demora (ler um canal de dados)
/// vai para uma tarefa à parte, senão a conexão inteira para esperando.
struct Eventos {
    sessao: String,
    outbox: UnboundedSender<Signal>,
    input: UnboundedSender<InputEnvelope>,
    perguntas: UnboundedSender<PerguntaRecebida>,
    conectada: Arc<AtomicBool>,
    /// Quantos candidatos de cada tipo, para o diário: é o lado do
    /// computador do "celular: 20 host + 1 srflx + 2 relay; computador: 1
    /// host" que o app mostra, e sem ele não dá para saber se o STUN e o TURN
    /// responderam.
    contagem: Mutex<BTreeMap<String, u32>>,
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Eventos {
    /// Os candidatos locais aparecem aos poucos: saem pelo canal para o laço
    /// principal despachar.
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        let init = match event.candidate.to_json() {
            Ok(init) => init,
            Err(e) => {
                eprintln!("WebRTC ({}): candidato local ilegível: {e}", self.sessao);
                return;
            }
        };
        if let Ok(mut c) = self.contagem.lock() {
            *c.entry(tipo_do_candidato(&init.candidate).to_string())
                .or_default() += 1;
        }
        let _ = self.outbox.send(Signal::Ice {
            session_id: self.sessao.clone(),
            candidate: init.candidate,
            sdp_mid: init.sdp_mid,
            sdp_mline_index: init.sdp_mline_index.map(u32::from),
        });
    }

    /// Fim dos candidatos: vira candidato vazio no fio, que é o que a outra
    /// ponta espera para parar de aguardar.
    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        if state != RTCIceGatheringState::Complete {
            return;
        }
        if let Ok(c) = self.contagem.lock() {
            crate::diario(&format!(
                "WebRTC ({}): caminhos do computador: {}",
                self.sessao,
                resumo_de_candidatos(&c)
            ));
        }
        let _ = self.outbox.send(Signal::Ice {
            session_id: self.sessao.clone(),
            candidate: String::new(),
            sdp_mid: None,
            sdp_mline_index: None,
        });
    }

    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        self.conectada.store(
            state == RTCPeerConnectionState::Connected,
            Ordering::Release,
        );
        crate::diario(&format!("WebRTC ({}): {state}", self.sessao));
    }

    /// O canal de dados é criado pelo **app** (que faz a oferta), então aqui
    /// só se recebe. Fosse o contrário, precisaria renegociar a sessão.
    async fn on_data_channel(&self, canal: Arc<dyn DataChannel>) {
        let label = canal.label().await.unwrap_or_default();
        if label == PERGUNTAS_CHANNEL {
            tokio::spawn(abrir_perguntas(canal, self.perguntas.clone()));
        } else if label == INPUT_CHANNEL {
            println!("Canal de entrada aberto (sessão {})", self.sessao);
            tokio::spawn(ler_entrada(canal, self.input.clone()));
        } else {
            println!("Canal de dados desconhecido ignorado: {label}");
        }
    }
}

/// Ouve o que o telefone responde sobre o vídeo, por RTCP.
///
/// Quando o decodificador dele se perde - o primeiro quadro-chave se perdeu
/// no caminho, um pacote sumiu, a rede engasgou -, ele pede um quadro novo
/// (PLI/FIR). Sem alguém lendo isso, o pedido morre aqui e a tela fica **preta
/// para sempre**, mesmo com a conexão perfeita: o computador segue mandando
/// quadros que se referem a uma imagem que o telefone nunca teve.
///
/// O mesmo fluxo traz os **relatórios de recepção**, que dizem quanto do que
/// saiu daqui chegou lá. É o sinal da qualidade adaptativa, e é deles que sai
/// a ida e volta medida pelo computador.
///
/// É um interceptador, e não a leitura da faixa, porque a biblioteca entrega
/// à faixa o pacote RTCP inteiro pelo **primeiro** SSRC dele: com som ligado,
/// um relatório que começa pelo bloco do som iria para a faixa do som, junto
/// com o pedido de quadro-chave que viesse atrás. Aqui passa tudo.
struct OuvidoDeRtcp {
    sessao: String,
    keyframe: UnboundedSender<()>,
    loss: UnboundedSender<f32>,
    /// Os SSRCs da faixa de imagem: o celular manda um bloco por faixa, e só
    /// o da imagem conta (ver `perda_da_imagem`).
    da_imagem: Vec<u32>,
    medidas: Medidas,
    leitura: VecDeque<TaggedPacket>,
    escrita: VecDeque<TaggedPacket>,
}

impl OuvidoDeRtcp {
    fn new(sessao: &str, keyframe: UnboundedSender<()>, loss: UnboundedSender<f32>) -> Self {
        Self {
            sessao: sessao.to_string(),
            keyframe,
            loss,
            da_imagem: Vec::new(),
            medidas: Medidas::default(),
            leitura: VecDeque::new(),
            escrita: VecDeque::new(),
        }
    }

    fn ouvir(&mut self, pacotes: &[Box<dyn rtc::rtcp::Packet>]) {
        let mut pediu = false;
        let mut pior: Option<f32> = None;
        for pacote in pacotes {
            let algum = pacote.as_any();
            if algum.is::<PictureLossIndication>() || algum.is::<FullIntraRequest>() {
                pediu = true;
            }
            if let Some(rr) = algum.downcast_ref::<ReceiverReport>() {
                if let Some(f) = perda_da_imagem(&rr.reports, &self.da_imagem) {
                    pior = Some(pior.map_or(f, |atual: f32| atual.max(f)));
                }
                let agora = ntp_meio_agora();
                for bloco in rr
                    .reports
                    .iter()
                    .filter(|b| self.da_imagem.is_empty() || self.da_imagem.contains(&b.ssrc))
                {
                    if let Some(t) = ida_e_volta(agora, bloco.last_sender_report, bloco.delay) {
                        self.medidas.anotar(t);
                    }
                }
            }
        }
        if let Some(resumo) = self.medidas.resumo_se_for_hora() {
            crate::diario(&format!(
                "WebRTC ({}): ida e volta medida pelo computador: {resumo}",
                self.sessao
            ));
        }
        // Erro no envio é o laço principal encerrado: nada a fazer.
        if pediu {
            println!("WebRTC ({}): o app pediu um quadro-chave", self.sessao);
            let _ = self.keyframe.send(());
        }
        if let Some(f) = pior {
            let _ = self.loss.send(f);
        }
    }
}

impl Protocol<TaggedPacket, TaggedPacket, ()> for OuvidoDeRtcp {
    type Rout = TaggedPacket;
    type Wout = TaggedPacket;
    type Eout = ();
    type Error = rtc::shared::error::Error;
    type Time = Instant;

    fn handle_read(&mut self, msg: TaggedPacket) -> Result<(), Self::Error> {
        if let Packet::Rtcp(pacotes) = &msg.message.packet {
            self.ouvir(pacotes);
        }
        // Segue adiante sem marca: quem age sobre o RTCP é este ouvido, não a
        // aplicação.
        self.leitura.push_back(msg);
        Ok(())
    }

    fn poll_read(&mut self) -> Option<Self::Rout> {
        self.leitura.pop_front()
    }

    fn handle_write(&mut self, msg: TaggedPacket) -> Result<(), Self::Error> {
        self.escrita.push_back(msg);
        Ok(())
    }

    fn poll_write(&mut self) -> Option<Self::Wout> {
        self.escrita.pop_front()
    }
}

impl Interceptor for OuvidoDeRtcp {
    fn bind_local_stream(&mut self, info: &StreamInfo) {
        if info.mime_type.to_lowercase().starts_with("video/")
            && !self.da_imagem.contains(&info.ssrc)
        {
            self.da_imagem.push(info.ssrc);
        }
    }

    fn unbind_local_stream(&mut self, info: &StreamInfo) {
        self.da_imagem.retain(|s| *s != info.ssrc);
    }

    fn bind_remote_stream(&mut self, _info: &StreamInfo) {}

    fn unbind_remote_stream(&mut self, _info: &StreamInfo) {}
}

/// O H.264 que o codificador produz: perfil *constrained baseline*, um
/// quadro por várias unidades NAL (modo de empacotamento 1).
fn codec_h264() -> RTCRtpCodec {
    RTCRtpCodec {
        mime_type: MIME_TYPE_H264.to_owned(),
        clock_rate: 90_000,
        channels: 0,
        sdp_fmtp_line: "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f"
            .to_owned(),
        rtcp_feedback: vec![],
    }
}

/// O Opus é obrigatório em WebRTC, então o celular toca isto sem precisar de
/// nada a mais; `stereo=1` é o que faz música chegar em dois canais em vez de
/// virar voz mono.
fn codec_opus() -> RTCRtpCodec {
    RTCRtpCodec {
        mime_type: MIME_TYPE_OPUS.to_owned(),
        clock_rate: 48_000,
        channels: 2,
        sdp_fmtp_line: "minptime=10;useinbandfec=1;stereo=1;sprop-stereo=1".to_owned(),
        rtcp_feedback: vec![],
    }
}

/// Uma faixa local com um SSRC só, sorteado aqui.
fn nova_faixa(
    kind: RtpCodecKind,
    codec: RTCRtpCodec,
    faixa: &str,
    fluxo: &str,
) -> Result<(Arc<TrackLocalStaticSample>, u32), String> {
    let ssrc = rand::random::<u32>();
    let track = TrackLocalStaticSample::new(
        Instant::now(),
        MediaStreamTrack::new(
            fluxo.to_owned(),
            faixa.to_owned(),
            faixa.to_owned(),
            kind,
            vec![RTCRtpEncodingParameters {
                rtp_coding_parameters: RTCRtpCodingParameters {
                    ssrc: Some(ssrc),
                    ..Default::default()
                },
                codec,
                ..Default::default()
            }],
        ),
    )
    .map_err(|e| format!("faixa {faixa}: {e}"))?;
    Ok((Arc::new(track), ssrc))
}

/// O tipo de carga negociado para a faixa: o do codec dela, entre os que a
/// resposta aceitou.
///
/// No H.264 a oferta do celular traz vários perfis; vale o que casa com o do
/// codificador, depois qualquer um no modo de empacotamento 1 — o único que
/// o empacotador gera —, depois qualquer H.264.
pub(crate) fn tipo_negociado(codecs: &[RTCRtpCodecParameters], mime: &str) -> Option<PayloadType> {
    let do_codec: Vec<&RTCRtpCodecParameters> = codecs
        .iter()
        .filter(|c| c.rtp_codec.mime_type.eq_ignore_ascii_case(mime))
        .collect();
    let fmtp = |c: &&&RTCRtpCodecParameters| c.rtp_codec.sdp_fmtp_line.to_lowercase();
    do_codec
        .iter()
        .find(|c| fmtp(c).contains("packetization-mode=1") && fmtp(c).contains("42e01f"))
        .or_else(|| {
            do_codec
                .iter()
                .find(|c| fmtp(c).contains("packetization-mode=1"))
        })
        .or_else(|| do_codec.first())
        .map(|c| c.payload_type)
}

/// Deixa `inactive` na resposta o que não tem o que mandar.
///
/// O app oferece o vídeo como `recvonly`; sem faixa nossa para casar, a
/// biblioteca cria um transceptor `sendonly` **sem emissor** por conta
/// própria, e a resposta prometeria uma imagem que nunca vem — o app
/// esperaria quadros e renegociaria em laço, em vez de ficar no JPEG.
async fn inativar_o_que_nao_manda(connection: &Arc<dyn PeerConnection>) {
    for transceptor in connection.get_transceivers().await {
        let sem_emissor = matches!(transceptor.sender().await, Ok(None));
        let manda = matches!(
            transceptor.direction().await,
            Ok(RTCRtpTransceiverDirection::Sendonly | RTCRtpTransceiverDirection::Sendrecv)
        );
        if sem_emissor && manda {
            let _ = transceptor
                .set_direction(RTCRtpTransceiverDirection::Inactive)
                .await;
        }
    }
}

async fn faixa_negociada(
    track: Arc<TrackLocalStaticSample>,
    ssrc: u32,
    sender: &Arc<dyn RtpSender>,
    mime: &str,
) -> Option<Faixa> {
    let parametros = sender.get_parameters().await.ok()?;
    let payload_type = tipo_negociado(&parametros.rtp_parameters.codecs, mime)?;
    Some(Faixa {
        track,
        ssrc,
        payload_type,
    })
}

/// As sessões de WebRTC deste agente.
pub struct Video {
    ice_servers: Vec<crate::protocol::IceServer>,
    peers: HashMap<String, Peer>,
    outbox: UnboundedSender<Signal>,
    /// Entrada recebida pelo canal de dados. Sai por aqui porque o injetor de
    /// teclado/mouse vive no laço principal, e o webrtc-rs chama de volta de
    /// dentro das tarefas dele — mesmo desenho da sinalização.
    input: UnboundedSender<InputEnvelope>,
    /// Perguntas da tela pelo canal `perguntas` (ver `datachannel`). Saem por
    /// aqui pelo mesmo motivo da entrada: quem tem o vigia do primeiro plano e
    /// o monitor de métricas é o laço principal.
    perguntas: UnboundedSender<PerguntaRecebida>,
    /// Pedidos de quadro-chave vindos do telefone (RTCP PLI/FIR). Mesmo
    /// desenho: quem tem o codificador é o laço principal.
    keyframe: UnboundedSender<()>,
    /// Fração de pacotes perdida, como o telefone a relata (RTCP RR). Alimenta
    /// a qualidade adaptativa; sai pelo mesmo caminho porque quem decide a
    /// resolução também é o laço principal.
    loss: UnboundedSender<f32>,
    som: SaidaDeSom,
    /// Só nos testes: o agente usa apenas o caminho de repasse (TURN).
    #[cfg(test)]
    so_repasse: bool,
}

impl Video {
    /// `stun_urls` são URLs de STUN (ex.: `stun:stun.l.google.com:19302`);
    /// vazio significa só rede local.
    pub fn new(
        outbox: UnboundedSender<Signal>,
        input: UnboundedSender<InputEnvelope>,
        perguntas: UnboundedSender<PerguntaRecebida>,
        keyframe: UnboundedSender<()>,
        loss: UnboundedSender<f32>,
        stun_urls: Vec<String>,
    ) -> Result<Self, String> {
        Ok(Self {
            ice_servers: vec![crate::protocol::IceServer {
                urls: stun_urls,
                ..Default::default()
            }],
            peers: HashMap::new(),
            outbox,
            input,
            perguntas,
            keyframe,
            loss,
            som: SaidaDeSom::default(),
            #[cfg(test)]
            so_repasse: false,
        })
    }

    /// Troca os servidores ICE (o backend os manda no `welcome`).
    ///
    /// Só vale para sessões novas, e é o suficiente: uma sessão em curso já
    /// achou (ou não) o caminho dela.
    pub fn set_ice_servers(&mut self, servers: Vec<crate::protocol::IceServer>) {
        if servers.is_empty() {
            return;
        }
        let agora = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let validade = servers
            .iter()
            .filter_map(|s| s.username.as_deref())
            .find_map(|u| segundos_ate_vencer(u, agora));
        // No diário, e não só no console: com o agente oculto, é esta linha
        // que diz se o computador tinha TURN — e se a credencial ainda valia —
        // quando o vídeo direto não fechou.
        crate::diario(&format!(
            "ICE: {} servidor(es) do backend{}",
            servers.len(),
            match validade {
                Some(s) => format!(" (com TURN, credencial vale por mais {}h)", s / 3600),
                None => " (só STUN)".to_string(),
            }
        ));
        self.ice_servers = servers;
    }

    fn configuration(&self) -> RTCConfiguration {
        let builder = RTCConfigurationBuilder::new();
        #[cfg(test)]
        let builder = if self.so_repasse {
            builder.with_ice_transport_policy(webrtc::peer_connection::RTCIceTransportPolicy::Relay)
        } else {
            builder
        };
        builder
            .with_ice_servers(
                self.ice_servers
                    .iter()
                    .filter(|s| !s.urls.is_empty())
                    .map(|s| RTCIceServer {
                        urls: s.urls.clone(),
                        username: s.username.clone().unwrap_or_default(),
                        credential: s.credential.clone().unwrap_or_default(),
                    })
                    .collect(),
            )
            .build()
    }

    /// Atende a oferta de um app: cria a conexão, adiciona a faixa de vídeo e
    /// devolve a resposta pelo canal de sinalização.
    ///
    /// Uma oferta na mesma sessão é renegociação: a conexão antiga é descartada
    /// e uma nova entra no lugar, o que é mais simples e mais previsível do que
    /// tentar reaproveitar uma conexão em estado desconhecido.
    pub async fn offer(&mut self, session_id: &str, sdp: &str) -> Result<(), String> {
        self.negociar(session_id, sdp, true).await
    }

    /// Atende a oferta **sem** faixa de vídeo, para o computador que não tem
    /// como codificar H.264 (o Windows ARM64 sem codificador na placa, por
    /// exemplo).
    ///
    /// A conexão continua valendo pelo canal de entrada e pelo som; a resposta
    /// sai com o vídeo `inactive`, e é por isso que o app sabe que não vem
    /// imagem e fica no JPEG, em vez de esperar quadros que não existem e
    /// renegociar em laço.
    pub async fn offer_sem_imagem(&mut self, session_id: &str, sdp: &str) -> Result<(), String> {
        crate::diario(&format!(
            "WebRTC ({session_id}): sem H.264 neste computador; conexão só para entrada e som"
        ));
        self.negociar(session_id, sdp, false).await
    }

    async fn negociar(
        &mut self,
        session_id: &str,
        sdp: &str,
        com_imagem: bool,
    ) -> Result<(), String> {
        self.close(session_id).await;

        let mut media = MediaEngine::default();
        media
            .register_default_codecs()
            .map_err(|e| format!("codecs: {e}"))?;
        let mut registry = register_default_interceptors(Registry::new(), &mut media)
            .map_err(|e| format!("interceptors: {e}"))?;
        if com_imagem {
            registry = registry.with(
                Slot::from(POSICAO_DO_OUVIDO),
                OuvidoDeRtcp::new(session_id, self.keyframe.clone(), self.loss.clone()),
            );
        }

        let conectada = Arc::new(AtomicBool::new(false));
        let eventos = Arc::new(Eventos {
            sessao: session_id.to_string(),
            outbox: self.outbox.clone(),
            input: self.input.clone(),
            perguntas: self.perguntas.clone(),
            conectada: Arc::clone(&conectada),
            contagem: Mutex::default(),
        });
        let connection: Arc<dyn PeerConnection> = Arc::new(
            PeerConnectionBuilder::new()
                .with_configuration(self.configuration())
                .with_media_engine(media)
                .with_interceptor_registry(registry)
                .with_handler(eventos)
                .with_udp_addrs(ENDERECOS_UDP.to_vec())
                .build()
                .await
                .map_err(|e| format!("não consegui criar a conexão: {e}"))?,
        );

        // Uma conexão que não chegou ao fim da negociação não pode ficar
        // aberta: ela continuaria com portas e tarefas sem ninguém para fechar.
        match self
            .responder(session_id, sdp, com_imagem, &connection)
            .await
        {
            Ok((imagem, som)) => {
                if let Some(faixa) = som {
                    self.som.por(session_id, Arc::clone(&conectada), faixa);
                }
                self.peers.insert(
                    session_id.to_string(),
                    Peer {
                        connection,
                        conectada,
                        imagem,
                    },
                );
                Ok(())
            }
            Err(e) => {
                let _ = connection.close().await;
                Err(e)
            }
        }
    }

    /// Faixas, oferta, resposta. Devolve as faixas de imagem e de som que
    /// ficaram valendo.
    async fn responder(
        &self,
        session_id: &str,
        sdp: &str,
        com_imagem: bool,
        connection: &Arc<dyn PeerConnection>,
    ) -> Result<(Option<Faixa>, Option<Faixa>), String> {
        let imagem = if com_imagem {
            let (track, ssrc) = nova_faixa(RtpCodecKind::Video, codec_h264(), "tela", "deskside")?;
            let sender = connection
                .add_track(Arc::clone(&track) as Arc<dyn TrackLocal>)
                .await
                .map_err(|e| format!("não consegui adicionar a faixa de vídeo: {e}"))?;
            Some((track, ssrc, sender))
        } else {
            None
        };

        // Faixa de som, quando o app a pediu.
        let som = if sdp.contains("m=audio") {
            // **Fluxo próprio, e não o `deskside` da tela.** Faixas no mesmo
            // fluxo o celular sincroniza: segura cada quadro até o som daquele
            // instante tocar, e o som toca com uma folga para não picotar. Com
            // som ligado, a imagem e o controle passavam a chegar com essa
            // folga de atraso, e engasgavam a cada variação dela. Num controle
            // remoto a imagem vale mais que lábio sincronizado: separados,
            // cada um chega no seu tempo.
            //
            // Sem `?`: **o som não pode derrubar a tela**. Ver o computador é
            // a função do app; ouvi-lo é um extra. Um erro aqui abortava a
            // negociação inteira, e o resultado no aparelho era o vídeo
            // sumindo e a tela voltando para o JPEG - um problema muito maior
            // do que ficar sem som.
            let adicionada =
                match nova_faixa(RtpCodecKind::Audio, codec_opus(), "som", "deskside-som") {
                    Ok((faixa, ssrc)) => connection
                        .add_track(Arc::clone(&faixa) as Arc<dyn TrackLocal>)
                        .await
                        .map(|sender| (faixa, ssrc, sender))
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(e),
                };
            match adicionada {
                Ok(s) => {
                    println!("WebRTC ({session_id}): sessão com faixa de som");
                    Some(s)
                }
                Err(e) => {
                    eprintln!("WebRTC ({session_id}): sessão sem som ({e})");
                    None
                }
            }
        } else {
            // App antigo (sem transceptor de áudio na oferta). Vale dizer: é a
            // explicação de "liguei o som e não ouvi nada".
            println!(
                "WebRTC ({session_id}): oferta sem faixa de som - o app pode \
                 estar desatualizado"
            );
            None
        };

        let remote = RTCSessionDescription::offer(sdp.to_string())
            .map_err(|e| format!("oferta inválida: {e}"))?;
        connection
            .set_remote_description(remote)
            .await
            .map_err(|e| format!("não consegui aplicar a oferta: {e}"))?;
        inativar_o_que_nao_manda(connection).await;
        let answer = connection
            .create_answer(None)
            .await
            .map_err(|e| format!("não consegui criar a resposta: {e}"))?;

        // A resposta vai para a fila **antes** de aplicar a descrição local, e a
        // ordem importa: aplicar a descrição é o que dispara os candidatos ICE.
        // Se a resposta saísse depois, candidatos poderiam chegar ao app antes
        // dela — e `addCandidate` sem descrição remota falha. O app também
        // enfileira por conta própria, mas não custa nada garantir dos dois
        // lados, e aqui a garantia é absoluta.
        self.outbox
            .send(Signal::Answer {
                session_id: session_id.to_string(),
                sdp: answer.sdp.clone(),
            })
            .map_err(|_| "canal de sinalização fechado".to_string())?;

        connection
            .set_local_description(answer)
            .await
            .map_err(|e| format!("não consegui aplicar a resposta: {e}"))?;

        // Só agora, negociado, se sabe o tipo de carga de cada faixa.
        let imagem = match imagem {
            Some((track, ssrc, sender)) => {
                match faixa_negociada(track, ssrc, &sender, MIME_TYPE_H264).await {
                    Some(f) => Some(f),
                    None => {
                        crate::diario(&format!(
                            "WebRTC ({session_id}): a resposta ficou sem H.264 para a tela"
                        ));
                        None
                    }
                }
            }
            None => None,
        };
        let som = match som {
            Some((track, ssrc, sender)) => {
                faixa_negociada(track, ssrc, &sender, MIME_TYPE_OPUS).await
            }
            None => None,
        };
        Ok((imagem, som))
    }

    /// Adiciona um candidato ICE do app.
    ///
    /// Devolve `false` se a sessão é desconhecida — candidato atrasado de sessão
    /// já encerrada, que é para ser ignorado e não tratado como falha.
    pub async fn candidate(
        &mut self,
        session_id: &str,
        candidate: &str,
        sdp_mid: Option<String>,
        sdp_mline_index: Option<u32>,
    ) -> bool {
        let Some(peer) = self.peers.get(session_id) else {
            return false;
        };
        // Candidato vazio é o "acabaram os meus": nada a adicionar.
        if candidate.is_empty() {
            return true;
        }
        let init = RTCIceCandidateInit {
            candidate: candidate.to_string(),
            sdp_mid,
            sdp_mline_index: sdp_mline_index.map(|i| i as u16),
            ..Default::default()
        };
        if let Err(e) = peer.connection.add_ice_candidate(init).await {
            eprintln!("candidato ICE recusado ({session_id}): {e}");
        }
        true
    }

    /// Encerra uma sessão. Devolve `true` se havia o que encerrar.
    pub async fn close(&mut self, session_id: &str) -> bool {
        self.som.tirar(session_id);
        match self.peers.remove(session_id) {
            None => false,
            Some(peer) => {
                if let Err(e) = peer.connection.close().await {
                    eprintln!("falha ao fechar a conexão ({session_id}): {e}");
                }
                true
            }
        }
    }

    /// Se há alguma sessão **conectada** — isto é, se vale capturar e codificar.
    ///
    /// Sessão em negociação não conta: gastar CPU codificando para uma conexão
    /// que ainda não fechou (ou que falhou) seria desperdício.
    pub fn wants_video(&self) -> bool {
        self.peers
            .values()
            .any(|p| p.imagem.is_some() && p.conectada.load(Ordering::Acquire))
    }

    /// Quantas sessões existem, conectadas ou não.
    pub fn len(&self) -> usize {
        self.peers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.peers.is_empty()
    }

    /// Escreve o quadro codificado em todas as faixas conectadas.
    ///
    /// Uma faixa que falhe não interrompe as outras: um app com problema não
    /// pode derrubar a transmissão dos demais.
    pub async fn write(&self, frame: &EncodedFrame, duration: Duration) {
        let sample = Sample {
            data: frame.data.clone().into(),
            duration,
            ..Sample::new(Instant::now())
        };
        for (session_id, peer) in &self.peers {
            let Some(faixa) = &peer.imagem else {
                continue;
            };
            if !peer.conectada.load(Ordering::Acquire) {
                continue;
            }
            if let Err(e) = faixa.escrever(&sample).await {
                eprintln!("falha ao enviar quadro ({session_id}): {e}");
            }
        }
    }

    /// Se alguma sessão conectada tem faixa de som - isto é, se vale capturar.
    pub fn wants_audio(&self) -> bool {
        self.som.alguem_ouvindo()
    }

    /// Por onde o som sai, para a tarefa dele (ver [`SaidaDeSom`]).
    pub fn saida_de_som(&self) -> SaidaDeSom {
        self.som.clone()
    }

    /// Fecha todas as sessões (usado quando a conexão com o backend cai).
    pub async fn close_all(&mut self) {
        let sessions: Vec<String> = self.peers.keys().cloned().collect();
        for session_id in sessions {
            self.close(&session_id).await;
        }
    }
}

/// A perda da imagem num relatório de recepção do celular.
///
/// `fraction_lost` é a perda desde o relatório anterior, em 1/256 avos. O
/// relatório traz um bloco por faixa — a da imagem e, com o som ligado, a do
/// som —, e o pior **da imagem** manda. Contar o do som era o defeito: o som
/// perde pacotes que o Opus disfarça sem ninguém notar, e cada perda dele
/// fazia a qualidade da imagem cair à toa — só com o som ligado.
///
/// Sem saber qual é a faixa da imagem (lista vazia), conta todos, como antes.
fn perda_da_imagem(blocos: &[ReceptionReport], da_imagem: &[u32]) -> Option<f32> {
    blocos
        .iter()
        .filter(|b| da_imagem.is_empty() || da_imagem.contains(&b.ssrc))
        .map(|b| b.fraction_lost as f32 / 256.0)
        .reduce(f32::max)
}

/// A ida e volta da rede pelo relatório RTCP do celular (RFC 3550, 6.4.1).
///
/// O bloco do relatório traz o instante do nosso último relatório que ele
/// recebeu (LSR) e quanto tempo ele segurou antes de responder (DLSR), os dois
/// em 1/65536 s, no meio de um carimbo NTP. Do agora, tirando os dois, sobra o
/// tempo na rede, ida e volta.
///
/// Existe para dizer de que lado está a demora: o número do app é a ida e volta
/// inteira, e com ele sozinho não se separa rede de celular ocupado. A pilha
/// WebRTC do agente tem o campo de ida e volta, mas ele fica sempre em zero.
pub(crate) fn ida_e_volta(agora: u32, lsr: u32, dlsr: u32) -> Option<Duration> {
    if lsr == 0 {
        return None; // o celular ainda não recebeu relatório nosso
    }
    let unidades = agora.wrapping_sub(lsr).wrapping_sub(dlsr);
    // Relógio que voltou dá um número enorme; acima de 10 s é isso, e não rede.
    if unidades > 10 * 65_536 {
        return None;
    }
    Some(Duration::from_micros(
        u64::from(unidades) * 1_000_000 / 65_536,
    ))
}

/// Os 32 bits do meio do carimbo NTP de agora, no formato do LSR.
fn ntp_meio_agora() -> u32 {
    let desde_1970 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    // O NTP conta desde 1900.
    let segundos = desde_1970.as_secs() + 2_208_988_800;
    let fracao = (u64::from(desde_1970.subsec_nanos()) << 32) / 1_000_000_000;
    (((segundos << 32) | fracao) >> 16) as u32
}

/// As idas e voltas de uma sessão, resumidas no diário a cada 30 s.
struct Medidas {
    valores: Vec<Duration>,
    desde: std::time::Instant,
}

impl Default for Medidas {
    fn default() -> Self {
        Self {
            valores: Vec::new(),
            desde: std::time::Instant::now(),
        }
    }
}

impl Medidas {
    const INTERVALO: Duration = Duration::from_secs(30);

    fn anotar(&mut self, t: Duration) {
        self.valores.push(t);
    }

    /// "mín 3 ms, mediana 5 ms, máx 12 ms (6 medidas)", uma vez por intervalo.
    fn resumo_se_for_hora(&mut self) -> Option<String> {
        if self.desde.elapsed() < Self::INTERVALO || self.valores.is_empty() {
            return None;
        }
        self.desde = std::time::Instant::now();
        let mut v = std::mem::take(&mut self.valores);
        v.sort();
        let ms = |d: &Duration| d.as_millis();
        Some(format!(
            "mín {} ms, mediana {} ms, máx {} ms ({} medidas)",
            ms(&v[0]),
            ms(&v[v.len() / 2]),
            ms(&v[v.len() - 1]),
            v.len()
        ))
    }
}

/// O tipo de um candidato ICE (`host`, `srflx`, `relay`), lido do texto dele.
pub(crate) fn tipo_do_candidato(candidato: &str) -> &str {
    let mut partes = candidato.split_whitespace();
    while let Some(p) = partes.next() {
        if p == "typ" {
            return partes.next().unwrap_or("?");
        }
    }
    "?"
}

/// `1 host + 1 srflx`, ou `nenhum`. O mesmo formato do app.
pub(crate) fn resumo_de_candidatos(contagem: &std::collections::BTreeMap<String, u32>) -> String {
    if contagem.is_empty() {
        return "nenhum".into();
    }
    contagem
        .iter()
        .map(|(tipo, n)| format!("{n} {tipo}"))
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Quantos segundos faltam para a credencial de TURN vencer.
///
/// O usuário é `<vence em unix>:<quem>` (ver `backend/app/ice.py`). `None`
/// se não estiver nesse formato.
pub(crate) fn segundos_ate_vencer(usuario: &str, agora_unix: i64) -> Option<i64> {
    let vence: i64 = usuario.split_once(':')?.0.parse().ok()?;
    Some(vence - agora_unix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;
    use webrtc::media_stream::track_remote::{TrackRemote, TrackRemoteEvent};

    /// O que o "app" vê da conexão: candidatos locais (`None` é o fim deles)
    /// e o tamanho de cada pacote RTP recebido, por tipo de faixa.
    struct EventosDoApp {
        ice: mpsc::UnboundedSender<Option<RTCIceCandidateInit>>,
        rtp: mpsc::UnboundedSender<(RtpCodecKind, usize)>,
    }

    #[async_trait::async_trait]
    impl PeerConnectionEventHandler for EventosDoApp {
        async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
            if let Ok(init) = event.candidate.to_json() {
                let _ = self.ice.send(Some(init));
            }
        }

        async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
            if state == RTCIceGatheringState::Complete {
                let _ = self.ice.send(None);
            }
        }

        async fn on_track(&self, track: Arc<dyn TrackRemote>) {
            let rtp = self.rtp.clone();
            tokio::spawn(async move {
                let kind = track.kind().await;
                while let Some(evento) = track.poll().await {
                    match evento {
                        TrackRemoteEvent::OnRtpPacket(p) => {
                            if rtp.send((kind, p.payload.len())).is_err() {
                                break;
                            }
                        }
                        TrackRemoteEvent::OnEnded => break,
                        _ => {}
                    }
                }
            });
        }
    }

    /// O "app": uma conexão que quer receber vídeo, como o Flutter faz.
    struct App {
        pc: Arc<dyn PeerConnection>,
        ice: mpsc::UnboundedReceiver<Option<RTCIceCandidateInit>>,
        rtp: mpsc::UnboundedReceiver<(RtpCodecKind, usize)>,
    }

    async fn app_peer() -> App {
        app(false).await
    }

    /// O mesmo "app", agora pedindo **som** além da tela - que é o que o
    /// Flutter passou a oferecer. Existe separado porque foi exatamente esta
    /// diferença que quebrou o vídeo uma vez: a faixa de som entrou na oferta,
    /// algo falhou do lado do agente e a negociação inteira morreu junto.
    async fn app_peer_com_som() -> App {
        app(true).await
    }

    async fn app(com_som: bool) -> App {
        let mut media = MediaEngine::default();
        media.register_default_codecs().unwrap();
        let registry = register_default_interceptors(Registry::new(), &mut media).unwrap();
        let (ice_tx, ice) = mpsc::unbounded_channel();
        let (rtp_tx, rtp) = mpsc::unbounded_channel();
        let pc: Arc<dyn PeerConnection> = Arc::new(
            PeerConnectionBuilder::new()
                .with_configuration(RTCConfigurationBuilder::new().build())
                .with_media_engine(media)
                .with_interceptor_registry(registry)
                .with_handler(Arc::new(EventosDoApp {
                    ice: ice_tx,
                    rtp: rtp_tx,
                }))
                .with_udp_addrs(vec!["0.0.0.0:0"])
                .with_tcp_addrs(vec!["0.0.0.0:0"])
                .build()
                .await
                .unwrap(),
        );
        pc.add_transceiver_from_kind(RtpCodecKind::Video, None)
            .await
            .unwrap();
        if com_som {
            pc.add_transceiver_from_kind(RtpCodecKind::Audio, None)
                .await
                .unwrap();
        }
        App { pc, ice, rtp }
    }

    fn video() -> (Video, mpsc::UnboundedReceiver<Signal>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let (input_tx, _input_rx) = mpsc::unbounded_channel();
        // O receptor de entrada é descartado de propósito: estes testes cuidam
        // da negociação e do vídeo. O envio pelo canal é coberto no `datachannel`.
        std::mem::forget(_input_rx);
        // O canal de quadro-chave é descartado: estes testes cuidam da
        // negociação. O pedido em si é do laço principal.
        let (perguntas_tx, _perguntas_rx) = mpsc::unbounded_channel();
        std::mem::forget(_perguntas_rx);
        let (keyframe_tx, _keyframe_rx) = mpsc::unbounded_channel();
        std::mem::forget(_keyframe_rx);
        // Idem para a perda: a política que a consome é testada, pura, no
        // `adaptive`.
        let (loss_tx, _loss_rx) = mpsc::unbounded_channel();
        std::mem::forget(_loss_rx);
        (
            Video::new(tx, input_tx, perguntas_tx, keyframe_tx, loss_tx, vec![]).unwrap(),
            rx,
        )
    }

    #[tokio::test]
    async fn responde_a_oferta_com_uma_resposta_sdp() {
        let (mut agent, mut signals) = video();
        let app = app_peer().await;
        let offer = app.pc.create_offer(None).await.unwrap();
        app.pc.set_local_description(offer.clone()).await.unwrap();

        agent.offer("s1", &offer.sdp).await.unwrap();

        // A primeira coisa no canal tem que ser a resposta, com a sessão certa.
        let signal = signals.recv().await.unwrap();
        match signal {
            Signal::Answer { session_id, sdp } => {
                assert_eq!(session_id, "s1");
                assert!(sdp.starts_with("v=0"), "SDP inesperado: {sdp}");
                // A resposta precisa oferecer H.264, senão o iPhone não
                // decodifica por hardware (é o motivo da escolha do codec).
                assert!(
                    sdp.to_lowercase().contains("h264"),
                    "a resposta não anuncia H.264"
                );
            }
            outro => panic!("esperava a resposta primeiro, veio {outro:?}"),
        }
        assert_eq!(agent.len(), 1);
        agent.close_all().await;
        app.pc.close().await.unwrap();
    }

    #[test]
    fn ida_e_volta_pelo_relatorio_do_celular() {
        // 100 ms na rede e 50 ms segurados pelo celular, em 1/65536 s.
        let lsr = 1_000_000;
        let dlsr = 3_277;
        let agora = lsr + dlsr + 6_554;
        let t = ida_e_volta(agora, lsr, dlsr).unwrap();
        assert!((99..=101).contains(&t.as_millis()), "{t:?}");
        // O contador dá a volta: continua certo.
        let lsr = u32::MAX - 1_000;
        let t = ida_e_volta(lsr.wrapping_add(dlsr + 6_554), lsr, dlsr).unwrap();
        assert!((99..=101).contains(&t.as_millis()), "{t:?}");
        // Sem relatório nosso recebido ainda, não há medida.
        assert_eq!(ida_e_volta(agora, 0, 0), None);
        // Relógio que voltou não vira 18 horas de rede.
        assert_eq!(ida_e_volta(lsr - 10, lsr, 0), None);
    }

    /// Sem H.264 no computador: a resposta não pode prometer imagem. O app lê
    /// a direção do vídeo na resposta para saber que fica no JPEG; com
    /// `sendonly`, ele esperaria quadros que nunca vêm e renegociaria em laço.
    #[tokio::test]
    async fn sem_h264_a_resposta_nao_manda_imagem() {
        let (mut agent, mut signals) = video();
        let app = app_peer().await;
        let offer = app.pc.create_offer(None).await.unwrap();
        app.pc.set_local_description(offer.clone()).await.unwrap();

        agent.offer_sem_imagem("s1", &offer.sdp).await.unwrap();

        let Some(Signal::Answer { sdp, .. }) = signals.recv().await else {
            panic!("esperava a resposta");
        };
        let inicio = sdp
            .find("m=video")
            .expect("a resposta sem a seção de vídeo");
        let resto = &sdp[inicio + 1..];
        let video = &sdp[inicio..inicio + 1 + resto.find("\nm=").unwrap_or(resto.len())];
        assert!(
            !video.contains("a=sendonly") && !video.contains("a=sendrecv"),
            "a resposta promete imagem: {video}"
        );
        // O app aceita a resposta: a conexão vale pela entrada e pelo som.
        app.pc
            .set_remote_description(RTCSessionDescription::answer(sdp).unwrap())
            .await
            .unwrap();
        assert_eq!(agent.len(), 1);
        assert!(!agent.wants_video(), "sem faixa não há o que codificar");
        agent.close_all().await;
        app.pc.close().await.unwrap();
    }

    /// Oferta com som: a resposta precisa trazer as duas faixas **e** ser
    /// aceita pelo app. Aplicar a resposta do outro lado é a prova real - uma
    /// resposta malformada passa por `starts_with("v=0")` e falha aqui.
    #[tokio::test]
    async fn oferta_com_som_responde_com_tela_e_som() {
        let (mut agent, mut signals) = video();
        let app = app_peer_com_som().await;
        let offer = app.pc.create_offer(None).await.unwrap();
        app.pc.set_local_description(offer.clone()).await.unwrap();
        assert!(offer.sdp.contains("m=audio"), "a oferta devia pedir som");

        agent.offer("s1", &offer.sdp).await.unwrap();

        let Some(Signal::Answer { sdp, .. }) = signals.recv().await else {
            panic!("esperava a resposta");
        };
        let minusculo = sdp.to_lowercase();
        assert!(minusculo.contains("m=video"), "a resposta perdeu a tela");
        assert!(minusculo.contains("h264"), "a resposta perdeu o H.264");
        assert!(minusculo.contains("m=audio"), "a resposta perdeu o som");
        assert!(minusculo.contains("opus"), "a resposta não anuncia Opus");
        // Som e tela em fluxos diferentes: no mesmo, o celular atrasaria a
        // imagem para esperar o som.
        assert!(
            sdp.contains("a=msid:deskside tela"),
            "a tela saiu do fluxo dela"
        );
        assert!(
            sdp.contains("a=msid:deskside-som som"),
            "o som ficou no fluxo da tela"
        );

        // O app aplica a resposta. É aqui que uma resposta inconsistente
        // (faixa a mais, faixa fora de ordem, codec que não casa) aparece.
        let resposta = RTCSessionDescription::answer(sdp).unwrap();
        app.pc
            .set_remote_description(resposta)
            .await
            .expect("o app precisa aceitar a resposta");

        agent.close_all().await;
        app.pc.close().await.unwrap();
    }

    /// App sem som (versão antiga): a sessão continua valendo, só que sem
    /// faixa de áudio. Ninguém pode ficar sem tela por não ter pedido som.
    #[tokio::test]
    async fn oferta_sem_som_continua_valendo() {
        let (mut agent, mut signals) = video();
        let app = app_peer().await;
        let offer = app.pc.create_offer(None).await.unwrap();
        app.pc.set_local_description(offer.clone()).await.unwrap();
        assert!(!offer.sdp.contains("m=audio"));

        agent.offer("s1", &offer.sdp).await.unwrap();

        let Some(Signal::Answer { sdp, .. }) = signals.recv().await else {
            panic!("esperava a resposta");
        };
        assert!(sdp.to_lowercase().contains("m=video"));
        let resposta = RTCSessionDescription::answer(sdp).unwrap();
        app.pc.set_remote_description(resposta).await.unwrap();
        assert!(!agent.wants_audio(), "não há faixa de som para escrever");

        agent.close_all().await;
        app.pc.close().await.unwrap();
    }

    #[tokio::test]
    async fn oferta_invalida_nao_deixa_sessao_pendurada() {
        let (mut agent, _signals) = video();
        assert!(agent.offer("s1", "isto não é um SDP").await.is_err());
        assert!(
            agent.is_empty(),
            "sessão inválida não deve ficar registrada"
        );
    }

    /// A resposta tem que sair **antes** de qualquer candidato.
    ///
    /// Não é preciosismo: no app, `addCandidate` antes de `setRemoteDescription`
    /// falha, e um candidato perdido é exatamente o tipo de coisa que faz a
    /// conexão nunca fechar sem dar erro em lugar nenhum.
    #[tokio::test]
    async fn a_resposta_sai_antes_dos_candidatos() {
        let (mut agent, mut signals) = video();
        let app = app_peer().await;
        let offer = app.pc.create_offer(None).await.unwrap();
        agent.offer("s1", &offer.sdp).await.unwrap();

        // Deixa os candidatos serem gerados antes de olhar a fila, para o teste
        // não passar só por chegar primeiro na corrida.
        tokio::time::sleep(Duration::from_millis(500)).await;

        let mut recebidos = Vec::new();
        while let Ok(signal) = signals.try_recv() {
            recebidos.push(signal);
        }
        assert!(recebidos.len() > 1, "só veio {recebidos:?}");
        assert!(
            matches!(recebidos[0], Signal::Answer { .. }),
            "o primeiro sinal precisa ser a resposta, veio {:?}",
            recebidos[0]
        );
        agent.close_all().await;
        app.pc.close().await.unwrap();
    }

    #[tokio::test]
    async fn emite_candidatos_ice_pelo_canal() {
        let (mut agent, mut signals) = video();
        let app = app_peer().await;
        let offer = app.pc.create_offer(None).await.unwrap();
        agent.offer("s1", &offer.sdp).await.unwrap();

        // Depois da resposta vêm os candidatos, e o último é o vazio (fim).
        let mut vistos = 0;
        let mut fim = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < deadline && !fim {
            match tokio::time::timeout_at(deadline, signals.recv()).await {
                Ok(Some(Signal::Ice { candidate, .. })) => {
                    if candidate.is_empty() {
                        fim = true;
                    } else {
                        vistos += 1;
                    }
                }
                Ok(Some(Signal::Answer { .. })) => {}
                Ok(None) | Err(_) => break,
            }
        }
        assert!(vistos > 0, "nenhum candidato ICE local foi emitido");
        assert!(fim, "o fim dos candidatos não foi avisado");
        agent.close_all().await;
        app.pc.close().await.unwrap();
    }

    #[tokio::test]
    async fn candidato_de_sessao_desconhecida_e_recusado() {
        let (mut agent, _signals) = video();
        assert!(
            !agent
                .candidate("fantasma", "candidate:1 ...", None, None)
                .await
        );
    }

    #[test]
    fn le_o_tipo_do_candidato() {
        assert_eq!(
            tipo_do_candidato("candidate:1 1 udp 2130706431 192.168.0.10 50000 typ host"),
            "host"
        );
        assert_eq!(
            tipo_do_candidato(
                "candidate:2 1 udp 1694498815 200.1.2.3 50000 typ srflx raddr 0.0.0.0 rport 0"
            ),
            "srflx"
        );
        assert_eq!(tipo_do_candidato("lixo"), "?");
    }

    #[test]
    fn resume_os_candidatos_como_o_app() {
        let mut c = std::collections::BTreeMap::new();
        assert_eq!(resumo_de_candidatos(&c), "nenhum");
        c.insert("host".to_string(), 1);
        c.insert("relay".to_string(), 2);
        assert_eq!(resumo_de_candidatos(&c), "1 host + 2 relay");
    }

    #[test]
    fn sabe_quanto_falta_para_a_credencial_vencer() {
        assert_eq!(segundos_ate_vencer("1000:agent-x", 400), Some(600));
        // Vencida: negativo, e o diário mostra isso.
        assert_eq!(segundos_ate_vencer("1000:agent-x", 1600), Some(-600));
        assert_eq!(segundos_ate_vencer("sem-prazo", 0), None);
    }

    /// O tipo de carga é o da oferta do celular, que não é fixo: o do perfil
    /// do codificador primeiro, depois qualquer H.264 empacotável.
    #[test]
    fn escolhe_o_tipo_de_carga_negociado() {
        let codec = |pt, mime: &str, fmtp: &str| RTCRtpCodecParameters {
            rtp_codec: RTCRtpCodec {
                mime_type: mime.to_owned(),
                sdp_fmtp_line: fmtp.to_owned(),
                ..Default::default()
            },
            payload_type: pt,
        };
        let codecs = [
            codec(96, "video/VP8", ""),
            codec(97, "video/rtx", "apt=96"),
            codec(
                98,
                "video/H264",
                "packetization-mode=0;profile-level-id=42e01f",
            ),
            codec(
                100,
                "video/H264",
                "packetization-mode=1;profile-level-id=640c1f",
            ),
            codec(
                102,
                "video/H264",
                "packetization-mode=1;profile-level-id=42e01f",
            ),
        ];
        assert_eq!(tipo_negociado(&codecs, MIME_TYPE_H264), Some(102));
        assert_eq!(tipo_negociado(&codecs[..4], MIME_TYPE_H264), Some(100));
        assert_eq!(tipo_negociado(&codecs[..3], MIME_TYPE_H264), Some(98));
        assert_eq!(tipo_negociado(&codecs[..2], MIME_TYPE_H264), None);
        assert_eq!(
            tipo_negociado(&[codec(111, "audio/opus", "minptime=10")], MIME_TYPE_OPUS),
            Some(111)
        );
    }

    /// O pedido de quadro-chave e a perda chegam ao laço principal mesmo
    /// quando o relatório começa pelo bloco do som — o caso em que a
    /// biblioteca entregaria tudo à faixa errada.
    #[test]
    fn o_ouvido_acha_o_pedido_e_a_perda_da_imagem() {
        let (keyframe_tx, mut keyframe_rx) = mpsc::unbounded_channel();
        let (loss_tx, mut loss_rx) = mpsc::unbounded_channel();
        let mut ouvido = OuvidoDeRtcp::new("s1", keyframe_tx, loss_tx);
        ouvido.bind_local_stream(&StreamInfo {
            ssrc: 111,
            mime_type: MIME_TYPE_H264.to_owned(),
            ..Default::default()
        });
        ouvido.bind_local_stream(&StreamInfo {
            ssrc: 222,
            mime_type: MIME_TYPE_OPUS.to_owned(),
            ..Default::default()
        });
        let bloco = |ssrc, fraction_lost| ReceptionReport {
            ssrc,
            fraction_lost,
            ..Default::default()
        };
        let pacotes: Vec<Box<dyn rtc::rtcp::Packet>> = vec![
            Box::new(ReceiverReport {
                ssrc: 9,
                reports: vec![bloco(222, 200), bloco(111, 64)],
                ..Default::default()
            }),
            Box::new(PictureLossIndication {
                sender_ssrc: 9,
                media_ssrc: 111,
            }),
        ];
        ouvido.ouvir(&pacotes);
        assert!(keyframe_rx.try_recv().is_ok(), "o pedido se perdeu");
        assert_eq!(loss_rx.try_recv().ok(), Some(0.25), "contou a perda do som");

        // Sem pedido nem relatório, nada sai.
        ouvido.ouvir(&[]);
        assert!(keyframe_rx.try_recv().is_err());
        assert!(loss_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn candidato_vazio_e_aceito_sem_erro() {
        let (mut agent, _signals) = video();
        let app = app_peer().await;
        let offer = app.pc.create_offer(None).await.unwrap();
        agent.offer("s1", &offer.sdp).await.unwrap();
        assert!(agent.candidate("s1", "", None, None).await);
        agent.close_all().await;
        app.pc.close().await.unwrap();
    }

    #[tokio::test]
    async fn close_remove_e_e_idempotente() {
        let (mut agent, _signals) = video();
        let app = app_peer().await;
        let offer = app.pc.create_offer(None).await.unwrap();
        agent.offer("s1", &offer.sdp).await.unwrap();
        assert!(agent.close("s1").await);
        assert!(!agent.close("s1").await, "fechar de novo não é erro");
        assert!(agent.is_empty());
        app.pc.close().await.unwrap();
    }

    #[tokio::test]
    async fn renegociar_substitui_a_conexao_sem_duplicar_sessao() {
        let (mut agent, _signals) = video();
        let app = app_peer().await;
        let offer = app.pc.create_offer(None).await.unwrap();
        agent.offer("s1", &offer.sdp).await.unwrap();
        agent.offer("s1", &offer.sdp).await.unwrap();
        assert_eq!(agent.len(), 1);
        agent.close_all().await;
        app.pc.close().await.unwrap();
    }

    #[tokio::test]
    async fn sem_sessao_conectada_nao_vale_codificar() {
        let (mut agent, _signals) = video();
        assert!(!agent.wants_video(), "sem sessão nenhuma");

        let app = app_peer().await;
        let offer = app.pc.create_offer(None).await.unwrap();
        agent.offer("s1", &offer.sdp).await.unwrap();
        // Sessão só negociada, sem ICE trocado: não conectou, então não vale
        // gastar CPU codificando.
        assert!(!agent.wants_video(), "sessão em negociação não conta");
        agent.close_all().await;
        app.pc.close().await.unwrap();
    }

    /// Negocia uma sessão entre o "app" e o agente e troca candidatos até a
    /// conexão fechar. Tudo numa tarefa só, então o `&mut agent` não conflita
    /// com nada.
    async fn conectar(
        agent: &mut Video,
        signals: &mut mpsc::UnboundedReceiver<Signal>,
        app: &mut App,
    ) {
        // Oferta do app → resposta do agente.
        let offer = app.pc.create_offer(None).await.unwrap();
        app.pc.set_local_description(offer.clone()).await.unwrap();
        agent.offer("s1", &offer.sdp).await.unwrap();

        let Some(Signal::Answer { sdp, .. }) = signals.recv().await else {
            panic!("a resposta SDP não veio");
        };
        app.pc
            .set_remote_description(RTCSessionDescription::answer(sdp).unwrap())
            .await
            .unwrap();

        // Troca de candidatos nas duas direções até a conexão fechar.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
        while !agent.wants_video() && tokio::time::Instant::now() < deadline {
            tokio::select! {
                Some(signal) = signals.recv() => {
                    if let Signal::Ice { candidate, sdp_mid, sdp_mline_index, .. } = signal {
                        if !candidate.is_empty() {
                            let init = RTCIceCandidateInit {
                                candidate, sdp_mid,
                                sdp_mline_index: sdp_mline_index.map(|i| i as u16),
                                ..Default::default()
                            };
                            let _ = app.pc.add_ice_candidate(init).await;
                        }
                    }
                }
                Some(init) = app.ice.recv() => {
                    match init {
                        Some(init) => {
                            agent.candidate(
                                "s1", &init.candidate, init.sdp_mid,
                                init.sdp_mline_index.map(u32::from),
                            ).await;
                        }
                        None => { agent.candidate("s1", "", None, None).await; }
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
        assert!(
            agent.wants_video(),
            "a conexão não fechou em 25s — sem isso não há o que medir"
        );
    }

    /// As perguntas da tela atravessam o canal direto de verdade: o agente
    /// avisa que entende o canal, a pergunta chega ao laço principal com o
    /// canal da resposta, a resposta volta ao app — e um tipo que este agente
    /// não conhece volta como erro, para o app perguntar pelo servidor.
    #[tokio::test]
    async fn perguntas_atravessam_o_canal_direto() {
        use crate::datachannel::{resposta, Tipo};

        let (tx, mut signals) = mpsc::unbounded_channel();
        let (input_tx, _input_rx) = mpsc::unbounded_channel();
        std::mem::forget(_input_rx);
        let (perguntas_tx, mut perguntas_rx) = mpsc::unbounded_channel();
        let (keyframe_tx, _keyframe_rx) = mpsc::unbounded_channel();
        std::mem::forget(_keyframe_rx);
        let (loss_tx, _loss_rx) = mpsc::unbounded_channel();
        std::mem::forget(_loss_rx);
        let mut agent =
            Video::new(tx, input_tx, perguntas_tx, keyframe_tx, loss_tx, vec![]).unwrap();

        let mut app = app_peer().await;
        // Como o app: o canal nasce antes da oferta.
        let canal = app
            .pc
            .create_data_channel(PERGUNTAS_CHANNEL, None)
            .await
            .unwrap();
        let (msg_tx, mut msg_rx) = mpsc::unbounded_channel::<serde_json::Value>();
        let leitor = Arc::clone(&canal);
        tokio::spawn(async move {
            while let Some(evento) = leitor.poll().await {
                if let DataChannelEvent::OnMessage(m) = evento {
                    if let Ok(v) = serde_json::from_slice(&m.data) {
                        let _ = msg_tx.send(v);
                    }
                }
            }
        });
        conectar(&mut agent, &mut signals, &mut app).await;

        // Próxima mensagem que não seja o aviso (ele pode vir duas vezes).
        async fn proxima(
            rx: &mut mpsc::UnboundedReceiver<serde_json::Value>,
            pular_pronto: bool,
        ) -> serde_json::Value {
            loop {
                let v = tokio::time::timeout(Duration::from_secs(10), rx.recv())
                    .await
                    .expect("nada chegou pelo canal")
                    .unwrap();
                if !(pular_pronto && v == serde_json::json!({ "tipo": "pronto" })) {
                    return v;
                }
            }
        }

        assert_eq!(
            proxima(&mut msg_rx, false).await,
            serde_json::json!({ "tipo": "pronto" })
        );

        canal
            .send_text(r#"{"id":5,"tipo":"metricas"}"#)
            .await
            .unwrap();
        let recebida = tokio::time::timeout(Duration::from_secs(10), perguntas_rx.recv())
            .await
            .expect("a pergunta não chegou ao laço")
            .unwrap();
        assert_eq!(recebida.pergunta.id, 5);
        assert_eq!(recebida.pergunta.tipo, Tipo::Metricas);
        recebida
            .canal
            .send_text(&resposta(5, serde_json::json!({ "cpu_percent": 12.5 })))
            .await
            .unwrap();
        assert_eq!(
            proxima(&mut msg_rx, true).await,
            serde_json::json!({ "id": 5, "resposta": { "cpu_percent": 12.5 } })
        );

        canal
            .send_text(r#"{"id":6,"tipo":"pergunta_do_futuro"}"#)
            .await
            .unwrap();
        let erro = proxima(&mut msg_rx, true).await;
        assert_eq!(erro["id"], 6);
        assert!(erro["erro"].is_string(), "{erro}");

        agent.close_all().await;
        app.pc.close().await.unwrap();
    }

    /// O teste que fecha a Fase 2: quadros H.264 de verdade, saídos do
    /// codificador, atravessando uma conexão WebRTC de verdade até o outro lado.
    ///
    /// Cobre o caminho inteiro — codificador → faixa → RTP/DTLS → receptor —
    /// que é justamente o que não dá para verificar por partes. Roda no Linux,
    /// sem tela e sem Windows, porque o quadro é sintético.
    async fn servidor_turn(
        ouvinte: tokio::net::TcpListener,
    ) -> tokio::task::JoinHandle<turn::server::Server> {
        let lidos_no_servidor = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let ip_do_repasse = ip_da_rede()
            .await
            .unwrap_or(std::net::IpAddr::from([127, 0, 0, 1]));
        tokio::spawn(async move {
            let (fluxo, _) = ouvinte.accept().await.unwrap();
            turn::server::Server::new(turn::server::config::ServerConfig {
                conn_configs: vec![turn::server::config::ConnConfig {
                    conn: Arc::new(ServidorTcp::sobre(fluxo, lidos_no_servidor)),
                    relay_addr_generator: Box::new(
                        turn::relay::relay_static::RelayAddressGeneratorStatic {
                            relay_address: ip_do_repasse,
                            address: ip_do_repasse.to_string(),
                            net: Arc::new(webrtc_util::vnet::net::Net::new(None)),
                        },
                    ),
                }],
                realm: "deskside".to_owned(),
                auth_handler: Arc::new(Senha),
                channel_bind_timeout: Duration::from_secs(0),
                alloc_close_notify: None,
            })
            .await
            .unwrap()
        })
    }

    /// O caso do MateBook: o celular oferece um caminho por TCP, o agente se
    /// conecta, e o celular derruba a conexão sem se despedir. O agente não
    /// pode ficar lendo a conexão morta (um núcleo a 100%), nem parar.
    ///
    /// Sozinho (`--ignored`): mede o processador do processo inteiro, e os
    /// outros testes entrariam na conta. Ver `agente-queda.yml`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore]
    async fn caminho_tcp_derrubado_nao_prende_o_agente() {
        fn processador() -> Duration {
            use sysinfo::{Pid, ProcessesToUpdate, System};
            let mut s = System::new().unwrap();
            let eu = Pid::from_u32(std::process::id());
            s.refresh_processes(ProcessesToUpdate::Some(&[eu]), true);
            Duration::from_millis(s.process(eu).unwrap().accumulated_cpu_time())
        }
        let (mut agent, mut signals) = video();
        let app = app_peer().await;
        let offer = app.pc.create_offer(None).await.unwrap();
        app.pc.set_local_description(offer.clone()).await.unwrap();
        agent.offer("s1", &offer.sdp).await.unwrap();
        while !matches!(signals.recv().await, Some(Signal::Answer { .. })) {}

        let ouvinte = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let porta = ouvinte.local_addr().unwrap().port();
        let candidato =
            format!("candidate:1 1 tcp 1518280447 127.0.0.1 {porta} typ host tcptype passive");
        assert!(
            agent
                .candidate("s1", &candidato, Some("0".into()), Some(0))
                .await
        );
        let (fluxo, _) = tokio::time::timeout(Duration::from_secs(10), ouvinte.accept())
            .await
            .expect("o agente não se conectou ao caminho por TCP")
            .unwrap();
        // Prazo zero: fechar manda um RST, e não um fim comum.
        #[allow(deprecated)]
        fluxo.set_linger(Some(Duration::ZERO)).unwrap();
        drop(fluxo);

        // Medido de fora do runtime: se ele parar, os prazos dele param junto.
        let (pronto_tx, pronto) = std::sync::mpsc::channel();
        let medida = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            let antes = processador();
            std::thread::sleep(Duration::from_secs(3));
            let usou = processador() - antes;
            println!("processador em 3 s: {usou:?}");
            let vivo = pronto.recv_timeout(Duration::from_secs(5)).is_ok();
            println!("runtime vivo: {vivo}");
            if !vivo {
                eprintln!("o runtime parou");
                std::process::exit(101);
            }
            usou
        });
        for _ in 0..80 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let _ = pronto_tx.send(());
        let usou = tokio::task::spawn_blocking(move || medida.join().unwrap())
            .await
            .unwrap();
        agent.close_all().await;
        app.pc.close().await.unwrap();
        assert!(
            usou < Duration::from_millis(1500),
            "girando em falso: {usou:?}"
        );
    }

    /// O que cada sistema devolve ao ler, várias vezes, uma conexão TCP que o
    /// outro lado derrubou. No Windows, o mesmo erro sempre: por isso ele não
    /// pode ser tratado como passageiro (ver `tcp_transport.rs`, na cópia da
    /// `webrtc`).
    #[tokio::test]
    #[ignore]
    async fn leitura_de_conexao_tcp_derrubada() {
        let ouvinte = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endereco = ouvinte.local_addr().unwrap();
        let (daqui, de_la) =
            tokio::join!(tokio::net::TcpStream::connect(endereco), ouvinte.accept());
        let (daqui, (de_la, _)) = (daqui.unwrap(), de_la.unwrap());
        // Fechar com algo por ler manda um RST, e não um fim comum.
        daqui.writable().await.unwrap();
        daqui.try_write(&[1; 64]).unwrap();
        de_la.readable().await.unwrap();
        drop(de_la);
        for i in 0..6 {
            let lido = tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    daqui.readable().await?;
                    match daqui.try_read(&mut [0; 64]) {
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
                        outro => return outro,
                    }
                }
            })
            .await;
            println!("leitura {i}: {lido:?}");
        }
    }

    /// O celular que some (app fechado, sem sinal) não pode travar quem fecha a
    /// sessão depois: é o laço que fala com o servidor. Leva 40 s.
    async fn celular_que_some(com_canais: bool, com_turn: bool) {
        let (tx, mut signals) = mpsc::unbounded_channel();
        let (input_tx, _input_rx) = mpsc::unbounded_channel();
        let (perguntas_tx, mut perguntas_rx) = mpsc::unbounded_channel();
        let (keyframe_tx, _keyframe_rx) = mpsc::unbounded_channel();
        let (loss_tx, _loss_rx) = mpsc::unbounded_channel();
        let mut agent =
            Video::new(tx, input_tx, perguntas_tx, keyframe_tx, loss_tx, vec![]).unwrap();
        let mut _servidor = None;
        if com_turn {
            let ouvinte = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let porta = ouvinte.local_addr().unwrap().port();
            _servidor = Some(servidor_turn(ouvinte).await);
            agent.set_ice_servers(vec![crate::protocol::IceServer {
                urls: vec![format!("turn:127.0.0.1:{porta}?transport=tcp")],
                username: Some("usuario".to_owned()),
                credential: Some("senha".to_owned()),
            }]);
        }
        // O "celular" num ambiente só dele: derrubá-lo fecha as portas sem
        // avisar ninguém, como o app que o sistema matou.
        let celular = tokio::runtime::Runtime::new().unwrap();
        let mut app = celular.spawn(app_peer_com_som()).await.unwrap();
        let mut canais = Vec::new();
        if com_canais {
            for nome in [INPUT_CHANNEL, PERGUNTAS_CHANNEL] {
                canais.push(app.pc.create_data_channel(nome, None).await.unwrap());
            }
        }
        conectar(&mut agent, &mut signals, &mut app).await;
        assert!(agent.wants_video());
        tokio::time::sleep(Duration::from_secs(1)).await;
        // O agente responde perguntas o tempo todo: algumas estão a caminho
        // quando o celular some.
        let mut respostas = None;
        if let Some(canal) = canais.last() {
            // O canal pode levar mais de um segundo para abrir.
            let inicio = std::time::Instant::now();
            while let Err(e) = canal
                .send_text(r#"{"id":1,"tipo":"programas_abertos"}"#)
                .await
            {
                assert!(inicio.elapsed() < Duration::from_secs(10), "{e}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            println!("canal aberto após mais {:?}", inicio.elapsed());
            let recebida = tokio::time::timeout(Duration::from_secs(5), perguntas_rx.recv())
                .await
                .expect("a pergunta não chegou")
                .unwrap();
            respostas = Some(tokio::spawn(async move {
                let texto = "x".repeat(20_000);
                loop {
                    let _ = recebida.canal.send_text(&texto).await;
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }));
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        celular.shutdown_background();
        let inicio = std::time::Instant::now();
        let quadro = EncodedFrame {
            data: [0, 0, 0, 1, 0x65, 1, 2, 3].repeat(4000),
            keyframe: true,
        };
        while inicio.elapsed() < Duration::from_secs(38) {
            tokio::time::timeout(
                Duration::from_secs(5),
                agent.write(&quadro, Duration::from_millis(33)),
            )
            .await
            .unwrap_or_else(|_| panic!("escrita travou aos {:?}", inicio.elapsed()));
            tokio::time::sleep(Duration::from_millis(33)).await;
        }
        let t = std::time::Instant::now();
        tokio::time::timeout(Duration::from_secs(10), agent.close("s1"))
            .await
            .expect("o fechamento travou");
        if let Some(r) = respostas {
            r.abort();
        }
        println!("fechou em {:?}", t.elapsed());
        assert!(t.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore]
    async fn celular_que_some_simples() {
        celular_que_some(false, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore]
    async fn celular_que_some_com_canais() {
        celular_que_some(true, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore]
    async fn celular_que_some_com_turn() {
        celular_que_some(true, true).await;
    }

    #[tokio::test]
    async fn video_h264_atravessa_a_conexao() {
        let (mut agent, mut signals) = video();
        let mut app = app_peer().await;

        conectar(&mut agent, &mut signals, &mut app).await;

        // Agora o que importa: codificar quadros de verdade e mandá-los.
        let (w, h) = (320u32, 240u32);
        let mut encoder = crate::h264::Encoder::new(w, h, 30, 800_000).unwrap();
        let mut enviados = 0usize;
        for step in 0..30u32 {
            let mut rgb = vec![210u8; (w * h * 3) as usize];
            let x0 = (step * 9) % (w - 30);
            for y in 20..(h - 20) {
                for x in x0..(x0 + 30) {
                    let i = ((y * w + x) * 3) as usize;
                    rgb[i..i + 3].copy_from_slice(&[10, 60, 120]);
                }
            }
            let frame = encoder
                .encode(&rgb, w, h, Duration::from_millis(step as u64 * 33))
                .unwrap();
            enviados += frame.data.len();
            agent.write(&frame, Duration::from_millis(33)).await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(enviados > 0, "o codificador não produziu nada");

        // Espera os pacotes chegarem e soma o que atravessou.
        let mut recebidos = 0usize;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while recebidos * 2 < enviados && tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, app.rtp.recv()).await {
                Ok(Some((RtpCodecKind::Video, bytes))) => recebidos += bytes,
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }
        // Metade é folga suficiente: alguns pacotes podem estar em trânsito e o
        // RTP tem cabeçalho próprio. O ponto é que o vídeo atravessou de fato,
        // não um pacote solto.
        assert!(
            recebidos * 2 >= enviados,
            "atravessaram {recebidos} B de {enviados} B codificados"
        );

        agent.close_all().await;
        app.pc.close().await.unwrap();
    }

    /// O som sai por uma tarefa separada do agente (ver `SaidaDeSom`) e chega
    /// do outro lado de uma conexão de verdade. É a garantia de que a tarefa
    /// do som não precisa do laço principal para nada.
    #[tokio::test]
    async fn som_sai_por_tarefa_propria_e_atravessa_a_conexao() {
        let (mut agent, mut signals) = video();
        let mut app = app_peer_com_som().await;

        conectar(&mut agent, &mut signals, &mut app).await;
        assert!(agent.wants_audio(), "a sessão conectada tem faixa de som");

        // Outra tarefa, só com a saída de som: o agente fica parado aqui.
        let saida = agent.saida_de_som();
        let tarefa = tokio::spawn(async move {
            for _ in 0..50 {
                saida
                    .escrever(&[0xF8, 0xFF, 0xFE], Duration::from_millis(20))
                    .await;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        let mut pacotes = 0;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while pacotes < 25 {
            match tokio::time::timeout_at(deadline, app.rtp.recv()).await {
                Ok(Some((RtpCodecKind::Audio, _))) => pacotes += 1,
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }
        tarefa.await.unwrap();
        assert!(pacotes >= 25, "só {pacotes} pacotes de som atravessaram");

        // Fechada a sessão, a faixa sai da lista do som.
        agent.close_all().await;
        assert!(!agent.saida_de_som().alguem_ouvindo());
        app.pc.close().await.unwrap();
    }

    #[test]
    fn a_perda_do_som_nao_derruba_a_imagem() {
        let bloco = |ssrc, fraction_lost| ReceptionReport {
            ssrc,
            fraction_lost,
            ..Default::default()
        };
        // Imagem (111) sem perda; som (222) perdendo um terço.
        let blocos = [bloco(111, 0), bloco(222, 85)];
        assert_eq!(perda_da_imagem(&blocos, &[111]), Some(0.0));
        // A da imagem conta.
        let blocos = [bloco(111, 64), bloco(222, 0)];
        assert_eq!(perda_da_imagem(&blocos, &[111]), Some(0.25));
        // Relatório só do som: nada a dizer sobre a imagem.
        assert_eq!(perda_da_imagem(&[bloco(222, 200)], &[111]), None);
        // Sem saber qual é a da imagem, o pior de todos, como antes.
        assert_eq!(perda_da_imagem(&[bloco(222, 128)], &[]), Some(0.5));
    }

    /// O lado do servidor do TURN por TCP no teste: as mensagens uma atrás
    /// da outra, sem cabeçalho, com o ChannelData completado até múltiplo de
    /// 4 (RFC 5766, §11.5) — o mesmo que o computador fala do lado dele.
    struct ServidorTcp {
        leitura: tokio::sync::Mutex<(tokio::net::tcp::OwnedReadHalf, Vec<u8>)>,
        escrita: tokio::sync::Mutex<tokio::net::tcp::OwnedWriteHalf>,
        local: std::net::SocketAddr,
        cliente: std::net::SocketAddr,
        /// Quanto chegou do computador pelo TCP: a prova de que a imagem
        /// passou pelo repasse, e não por um caminho direto.
        lidos: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl ServidorTcp {
        fn sobre(fluxo: tokio::net::TcpStream, lidos: Arc<std::sync::atomic::AtomicUsize>) -> Self {
            fluxo.set_nodelay(true).unwrap();
            let local = fluxo.local_addr().unwrap();
            let cliente = fluxo.peer_addr().unwrap();
            let (leitura, escrita) = fluxo.into_split();
            Self {
                leitura: tokio::sync::Mutex::new((leitura, Vec::new())),
                escrita: tokio::sync::Mutex::new(escrita),
                local,
                cliente,
                lidos,
            }
        }
    }

    #[async_trait::async_trait]
    impl webrtc_util::Conn for ServidorTcp {
        async fn connect(&self, _addr: std::net::SocketAddr) -> webrtc_util::Result<()> {
            Err(webrtc_util::Error::Other("já conectado".into()))
        }

        async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
            self.recv_from(buf).await.map(|(n, _)| n)
        }

        async fn recv_from(
            &self,
            buf: &mut [u8],
        ) -> webrtc_util::Result<(usize, std::net::SocketAddr)> {
            use tokio::io::AsyncReadExt;
            let mut l = self.leitura.lock().await;
            loop {
                if l.1.len() >= 4 {
                    let comprimento = u16::from_be_bytes([l.1[2], l.1[3]]) as usize;
                    let (util, total) = match l.1[0] >> 6 {
                        0b00 => (20 + comprimento, 20 + comprimento),
                        0b01 => (4 + comprimento, (4 + comprimento + 3) & !3),
                        _ => return Err(webrtc_util::Error::Other("fluxo perdido".into())),
                    };
                    if l.1.len() >= total {
                        buf[..util].copy_from_slice(&l.1[..util]);
                        l.1.drain(..total);
                        return Ok((util, self.cliente));
                    }
                }
                let mut pedaco = [0u8; 4096];
                let n = l.0.read(&mut pedaco).await?;
                if n == 0 {
                    return Err(webrtc_util::Error::Other("o cliente fechou".into()));
                }
                self.lidos.fetch_add(n, Ordering::Relaxed);
                l.1.extend_from_slice(&pedaco[..n]);
            }
        }

        async fn send(&self, buf: &[u8]) -> webrtc_util::Result<usize> {
            use tokio::io::AsyncWriteExt;
            let zeros = [0u8; 3];
            let falta = if buf.first().is_some_and(|b| b >> 6 == 0b01) {
                (4 - buf.len() % 4) % 4
            } else {
                0
            };
            let mut e = self.escrita.lock().await;
            e.write_all(buf).await?;
            e.write_all(&zeros[..falta]).await?;
            Ok(buf.len())
        }

        async fn send_to(
            &self,
            buf: &[u8],
            _alvo: std::net::SocketAddr,
        ) -> webrtc_util::Result<usize> {
            self.send(buf).await
        }

        fn local_addr(&self) -> webrtc_util::Result<std::net::SocketAddr> {
            Ok(self.local)
        }

        fn remote_addr(&self) -> Option<std::net::SocketAddr> {
            Some(self.cliente)
        }

        async fn close(&self) -> webrtc_util::Result<()> {
            Ok(())
        }

        fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
            self
        }
    }

    /// O IP desta máquina na rede (o da rota padrão). Conectar UDP não manda
    /// nada: só escolhe a interface.
    async fn ip_da_rede() -> Option<std::net::IpAddr> {
        let s = tokio::net::UdpSocket::bind("0.0.0.0:0").await.ok()?;
        s.connect("192.0.2.1:9").await.ok()?;
        let ip = s.local_addr().ok()?.ip();
        (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
    }

    struct Senha;

    impl turn::auth::AuthHandler for Senha {
        fn auth_handle(
            &self,
            username: &str,
            realm: &str,
            _src_addr: std::net::SocketAddr,
        ) -> Result<Vec<u8>, turn::Error> {
            Ok(turn::auth::generate_auth_key(username, realm, "senha"))
        }
    }

    /// O repasse por TCP de ponta a ponta: um servidor TURN de verdade atrás
    /// de TCP, o agente com a URL `?transport=tcp` do backend, e o app só
    /// sabendo do caminho de repasse do agente. A imagem tem que atravessar
    /// por ele.
    ///
    /// É o caso da rede que bloqueia UDP para fora (Wi-Fi de faculdade, de
    /// empresa): sem o TURN por TCP, a biblioteca pula a URL com "Skipping
    /// unsupported non-UDP TURN url" e não há caminho nenhum.
    #[tokio::test]
    async fn a_imagem_atravessa_o_repasse_por_tcp() {
        use std::net::IpAddr;

        let ouvinte = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let porta = ouvinte.local_addr().unwrap().port();
        let lidos = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let lidos_no_servidor = Arc::clone(&lidos);
        // O repasse sai pelo IP da rede, e não pelo 127.0.0.1: o app escuta
        // no IP da rede, e o Windows não entrega UDP entre o loopback e ele
        // (o Linux e o Mac entregam). Um servidor TURN de verdade tem IP
        // público, e lá isso não existe. Sem rede, fica o loopback.
        let ip_do_repasse = ip_da_rede().await.unwrap_or(IpAddr::from([127, 0, 0, 1]));
        let servidor = tokio::spawn(async move {
            let (fluxo, _) = ouvinte.accept().await.unwrap();
            turn::server::Server::new(turn::server::config::ServerConfig {
                conn_configs: vec![turn::server::config::ConnConfig {
                    conn: Arc::new(ServidorTcp::sobre(fluxo, lidos_no_servidor)),
                    relay_addr_generator: Box::new(
                        turn::relay::relay_static::RelayAddressGeneratorStatic {
                            relay_address: ip_do_repasse,
                            address: ip_do_repasse.to_string(),
                            net: Arc::new(webrtc_util::vnet::net::Net::new(None)),
                        },
                    ),
                }],
                realm: "deskside".to_owned(),
                auth_handler: Arc::new(Senha),
                channel_bind_timeout: Duration::from_secs(0),
                alloc_close_notify: None,
            })
            .await
            .unwrap()
        });

        let (mut agent, mut signals) = video();
        agent.set_ice_servers(vec![crate::protocol::IceServer {
            urls: vec![format!("turn:127.0.0.1:{porta}?transport=tcp")],
            username: Some("usuario".to_owned()),
            credential: Some("senha".to_owned()),
        }]);
        // Só o repasse do lado do agente: senão ele acha o app direto, pela
        // rede local, e o TURN fica de enfeite.
        agent.so_repasse = true;
        let mut app = app_peer().await;
        conectar(&mut agent, &mut signals, &mut app).await;

        let (w, h) = (320u32, 240u32);
        let mut encoder = crate::h264::Encoder::new(w, h, 30, 800_000).unwrap();
        let mut enviados = 0usize;
        for step in 0..30u32 {
            let rgb = vec![(step * 8) as u8; (w * h * 3) as usize];
            let frame = encoder
                .encode(&rgb, w, h, Duration::from_millis(step as u64 * 33))
                .unwrap();
            enviados += frame.data.len();
            agent.write(&frame, Duration::from_millis(33)).await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut recebidos = 0usize;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while recebidos * 2 < enviados && tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, app.rtp.recv()).await {
                Ok(Some((RtpCodecKind::Video, bytes))) => recebidos += bytes,
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }
        assert!(
            recebidos * 2 >= enviados,
            "pelo repasse atravessaram {recebidos} B de {enviados} B"
        );
        let pelo_tcp = lidos.load(Ordering::Relaxed);
        assert!(
            pelo_tcp >= enviados,
            "a imagem não passou pelo TURN: {pelo_tcp} B pelo TCP, {enviados} B codificados"
        );

        agent.close_all().await;
        app.pc.close().await.unwrap();
        servidor.await.unwrap().close().await.unwrap();
    }

    #[tokio::test]
    async fn escrever_sem_sessao_nao_quebra() {
        let (agent, _signals) = video();
        let frame = EncodedFrame {
            data: vec![0, 0, 0, 1, 0x65],
            keyframe: true,
        };
        agent.write(&frame, Duration::from_millis(33)).await;
    }
}
