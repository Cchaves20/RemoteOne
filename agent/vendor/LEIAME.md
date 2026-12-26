# Bibliotecas corrigidas pelo Deskside

## webrtc 0.21.1

Cópia da versão publicada, com o repasse (TURN) por TCP e um conserto.

Na versão publicada, o repassador só conhece UDP: uma URL
`turn:...?transport=tcp` é pulada com o aviso "Skipping unsupported non-UDP
TURN url". Numa rede que bloqueia UDP para fora (Wi-Fi de faculdade, de
empresa, de hotel), o computador fica só com o endereço da rede local, e o
vídeo direto não fecha vindo de fora.

O cliente TURN do núcleo (`rtc-turn`) já sabe falar com o servidor por TCP;
faltava a camada de cima. O que mudou, e é tudo:

- `src/peer_connection/transport/turn_tcp.rs` (novo): o enquadramento do TURN
  por TCP (RFC 5766, §2.1 e §11.5) — mensagens uma atrás da outra, sem
  cabeçalho, com o ChannelData completado até múltiplo de 4. Tem testes.
- `src/peer_connection/transport/turn_relayer.rs`: aceita `transport=tcp`,
  conecta por TCP (5 s de prazo) e entrega o fluxo aberto ao condutor.
- `src/peer_connection/transport/tcp_transport.rs`: os fluxos do TURN são
  lidos e escritos com o enquadramento acima, e não com o do ICE-TCP (RFC
  4571, dois bytes de tamanho na frente).
- `src/peer_connection/driver.rs`: depois da coleta, registra os fluxos TCP
  do repassador no transporte TCP.
- `src/peer_connection/transport/mod.rs`: a declaração do módulo.
- **O celular que some no Windows** (26/12): `tcp_transport.rs` lia de novo,
  para sempre, uma conexão TCP que o outro lado derrubou
  (`tcp_read_error_is_transient`), e o laço do condutor (`driver.rs`) girava
  sem dar a vez: o agente inteiro parava, com um núcleo a 100%. Agora a conexão
  derrubada é fechada, e o laço dá a vez a cada 64 voltas. Vale avisar o
  webrtc-rs: é um defeito da versão publicada.
- `Cargo.toml`: sem os exemplos, os testes de integração e as dependências
  deles, que não vieram junto.

Ligada no `Cargo.toml` do agente por `[patch.crates-io]`. O teste de ponta a
ponta está no agente (`a_imagem_atravessa_o_repasse_por_tcp`, em
`src/webrtc.rs`): um servidor TURN de verdade atrás de TCP, o agente só com o
caminho de repasse, e a imagem tendo que passar por ele.

**Para atualizar o webrtc-rs:** se a versão nova já trouxer TURN por TCP, apague
esta pasta e o `[patch]`. Se não, copie a versão nova para cá e reaplique as
mudanças acima.
