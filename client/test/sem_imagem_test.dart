// O MateBook (Windows ARM64) não tem como codificar H.264, e o agente passou a
// responder sem a faixa de imagem. O app tem que ler isso na resposta: antes,
// esperava 8 s por um quadro que nunca vinha e renegociava em laço.
import 'package:deskside_client/services/video_session.dart';
import 'package:flutter_test/flutter_test.dart';

String _resposta(String direcaoDoVideo, {String porta = '9'}) => [
      'v=0',
      'o=- 1 2 IN IP4 0.0.0.0',
      's=-',
      't=0 0',
      'm=video $porta UDP/TLS/RTP/SAVPF 102',
      'a=mid:0',
      direcaoDoVideo,
      'a=rtpmap:102 H264/90000',
      'm=application 9 UDP/DTLS/SCTP webrtc-datachannel',
      'a=mid:1',
      'a=sendrecv',
      '',
    ].join('\r\n');

void main() {
  test('resposta com imagem', () {
    expect(respostaSemImagem(_resposta('a=sendonly')), isFalse);
    expect(respostaSemImagem(_resposta('a=sendrecv')), isFalse);
  });

  test('resposta sem imagem', () {
    expect(respostaSemImagem(_resposta('a=inactive')), isTrue);
    expect(respostaSemImagem(_resposta('a=recvonly')), isTrue);
    expect(respostaSemImagem(_resposta('a=sendonly', porta: '0')), isTrue);
  });

  test('o sendrecv do canal de dados não conta como imagem', () {
    // A seção seguinte tem `a=sendrecv`; só a do vídeo importa.
    expect(respostaSemImagem(_resposta('a=inactive')), isTrue);
  });

  test('sem seção de vídeo, sem imagem', () {
    expect(respostaSemImagem('v=0\r\nm=application 9 x\r\na=sendrecv\r\n'),
        isTrue);
  });
}
