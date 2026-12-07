//! TURN por TCP — acrescentado pelo Deskside, não existe no webrtc-rs 0.21.1.
//!
//! O cliente TURN do `rtc` já sabe falar com o servidor por TCP (sem
//! retransmitir, como manda a RFC 8656); o que faltava era a camada de cima: o
//! repassador pulava a URL com "Skipping unsupported non-UDP TURN url", e o
//! transporte TCP só conhecia o enquadramento do ICE-TCP (RFC 4571, com dois
//! bytes de tamanho na frente), que não é o do TURN.
//!
//! O enquadramento do TURN por TCP é o da RFC 5766, §2.1 e §11.5: sem
//! cabeçalho próprio, as mensagens vão uma atrás da outra, e o tamanho de cada
//! uma sai dela mesma:
//!
//! - **STUN** (os dois primeiros bits `00`): 20 bytes de cabeçalho mais o
//!   comprimento do campo nos bytes 2–3.
//! - **ChannelData** (os dois primeiros bits `01`): 4 bytes de cabeçalho mais
//!   o comprimento, **completado até múltiplo de 4** — por TCP o preenchimento
//!   é obrigatório.
//!
//! A alocação continua sendo de **UDP** no servidor: o que muda é só o trecho
//! entre este computador e o TURN. É o que basta para a rede que bloqueia UDP
//! para fora — o servidor é que repassa o vídeo, por UDP, ao celular.

use std::time::Duration;

/// Quanto esperar pela conexão TCP com o servidor TURN.
pub(crate) const PRAZO_DE_CONEXAO: Duration = Duration::from_secs(5);

/// O tamanho de uma mensagem a partir dos 4 primeiros bytes dela.
///
/// Devolve `(tamanho útil, tamanho no fio)`: o segundo inclui o preenchimento
/// do ChannelData. `None` quando os bytes não começam nem STUN nem
/// ChannelData — o fluxo se perdeu, e não há como achar a próxima mensagem.
pub(crate) fn tamanho_da_mensagem(inicio: &[u8]) -> Option<(usize, usize)> {
    if inicio.len() < 4 {
        return None;
    }
    let comprimento = u16::from_be_bytes([inicio[2], inicio[3]]) as usize;
    match inicio[0] >> 6 {
        0b00 => Some((20 + comprimento, 20 + comprimento)),
        0b01 => {
            let util = 4 + comprimento;
            Some((util, (util + 3) & !3))
        }
        _ => None,
    }
}

/// Quantos zeros faltam depois desta mensagem para ela ir pelo TCP.
///
/// O `rtc` já completa o ChannelData que ele monta; isto é a garantia para o
/// que vier sem.
pub(crate) fn preenchimento(mensagem: &[u8]) -> usize {
    if mensagem.first().is_some_and(|b| b >> 6 == 0b01) {
        (4 - mensagem.len() % 4) % 4
    } else {
        0
    }
}

/// O fluxo não começa nem STUN nem ChannelData: não há como continuar nele.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FluxoPerdido;

/// Remonta as mensagens do TURN a partir dos pedaços que o TCP entrega.
///
/// Uma mensagem pode chegar partida em dois `read`, ou duas grudadas num só.
#[derive(Default)]
pub(crate) struct DecodificadorTurnTcp {
    pendente: Vec<u8>,
}

impl DecodificadorTurnTcp {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn acrescentar(&mut self, bytes: &[u8]) {
        self.pendente.extend_from_slice(bytes);
    }

    /// A próxima mensagem inteira, sem o preenchimento; `Ok(None)` se ainda
    /// falta chegar parte dela.
    pub(crate) fn proxima(&mut self) -> Result<Option<Vec<u8>>, FluxoPerdido> {
        if self.pendente.len() < 4 {
            return Ok(None);
        }
        let (util, no_fio) = tamanho_da_mensagem(&self.pendente).ok_or(FluxoPerdido)?;
        if self.pendente.len() < no_fio {
            return Ok(None);
        }
        let mensagem = self.pendente[..util].to_vec();
        self.pendente.drain(..no_fio);
        Ok(Some(mensagem))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stun(comprimento: u16) -> Vec<u8> {
        let mut m = vec![0x00, 0x01];
        m.extend_from_slice(&comprimento.to_be_bytes());
        m.extend_from_slice(&[0x21, 0x12, 0xA4, 0x42]);
        m.extend_from_slice(&[7u8; 12]);
        m.extend(std::iter::repeat_n(9u8, comprimento as usize));
        m
    }

    fn channel_data(dados: &[u8]) -> Vec<u8> {
        let mut m = vec![0x40, 0x00];
        m.extend_from_slice(&(dados.len() as u16).to_be_bytes());
        m.extend_from_slice(dados);
        m
    }

    #[test]
    fn tamanho_de_stun_e_de_channel_data() {
        assert_eq!(tamanho_da_mensagem(&stun(8)), Some((28, 28)));
        // 4 + 5 = 9 úteis, 12 no fio.
        assert_eq!(
            tamanho_da_mensagem(&channel_data(&[1, 2, 3, 4, 5])),
            Some((9, 12))
        );
        assert_eq!(tamanho_da_mensagem(&[0x00, 0x01]), None, "incompleto");
        assert_eq!(
            tamanho_da_mensagem(&[0xC0, 0, 0, 0]),
            None,
            "nem STUN nem ChannelData"
        );
    }

    #[test]
    fn so_channel_data_e_completado() {
        assert_eq!(preenchimento(&channel_data(&[1, 2, 3, 4, 5])), 3);
        assert_eq!(preenchimento(&channel_data(&[1, 2, 3, 4])), 0);
        assert_eq!(preenchimento(&stun(8)), 0);
    }

    #[test]
    fn remonta_mensagens_partidas_e_grudadas() {
        let a = stun(8);
        let mut b = channel_data(&[1, 2, 3, 4, 5]);
        let b_util = b.clone();
        b.extend_from_slice(&[0, 0, 0]); // o preenchimento, no fio
        let c = stun(0);

        let mut fio = Vec::new();
        fio.extend_from_slice(&a);
        fio.extend_from_slice(&b);
        fio.extend_from_slice(&c);

        let mut d = DecodificadorTurnTcp::new();
        // Em pedaços de 7 bytes: mensagens partidas e grudadas ao mesmo tempo.
        let mut saida = Vec::new();
        for pedaco in fio.chunks(7) {
            d.acrescentar(pedaco);
            while let Some(m) = d.proxima().unwrap() {
                saida.push(m);
            }
        }
        assert_eq!(saida, vec![a, b_util, c]);
    }

    #[test]
    fn lixo_no_fluxo_vira_erro_e_nao_laco() {
        let mut d = DecodificadorTurnTcp::new();
        d.acrescentar(&[0xC0, 0, 0, 4, 1, 2, 3, 4]);
        assert_eq!(d.proxima(), Err(FluxoPerdido));
    }
}
