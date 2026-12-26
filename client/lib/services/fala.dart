/// A fala da pessoa virando texto, para a IA por voz.
///
/// Quem reconhece é o próprio sistema do celular (SFSpeechRecognizer no iOS,
/// SpeechRecognizer no Android), no idioma do app. Só o texto sai daqui para o
/// servidor.
///
/// Uma interface pequena para o painel de voz poder ser testado sem
/// microfone: os testes passam uma [Fala] de mentira.
library;

import 'dart:ui' show Locale, PlatformDispatcher;

import 'package:speech_to_text/speech_to_text.dart';

/// Por que a escuta não começou, ou parou sem texto.
enum FalhaDaFala {
  /// A pessoa recusou o microfone (ou o reconhecimento de fala, no iOS).
  semPermissao,

  /// O celular não tem reconhecimento de voz disponível.
  indisponivel,

  /// Ouviu, mas não entendeu palavra nenhuma.
  naoOuviu,

  /// Qualquer outra coisa (rede, serviço ocupado).
  outra,
}

abstract class Fala {
  /// Prepara o reconhecimento; na primeira vez, o sistema pede o microfone.
  /// `null` quando está pronto para ouvir.
  Future<FalhaDaFala?> preparar();

  /// Começa a ouvir. [aoOuvir] recebe o texto até agora (e `fim` quando o
  /// sistema fechou a frase, seja pelo silêncio, seja por [parar]).
  /// [aoFalhar] avisa de um erro no meio da escuta.
  Future<void> ouvir({
    required void Function(String texto, bool fim) aoOuvir,
    required void Function(FalhaDaFala falha) aoFalhar,
  });

  /// Para de ouvir e fecha a frase: o último [ouvir] chega com `fim`.
  Future<void> parar();

  /// Para de ouvir e descarta o que foi dito.
  Future<void> cancelar();
}

/// A [Fala] de verdade, pelo pacote `speech_to_text`.
class FalaDoSistema implements Fala {
  FalaDoSistema(this.idioma);

  /// `pt`, `en` ou `es`, lido a cada escuta: a pessoa pode trocar o idioma do
  /// app sem fechá-lo.
  final String Function() idioma;

  final SpeechToText _stt = SpeechToText();
  void Function(FalhaDaFala)? _aoFalhar;
  void Function(String texto, bool fim)? _aoOuvir;

  /// O texto até agora, e se a frase já foi fechada para quem ouve.
  String _ultimo = '';
  bool _fechou = true;

  /// Alguns segundos de silêncio também enviam (ver o desenho). O Android
  /// impõe a própria pausa, de 1 a 3 s, e o pacote usa a menor das duas.
  static const _pausa = Duration(seconds: 3);

  /// Um pedido é uma frase; meio minuto é folga.
  static const _maximo = Duration(seconds: 30);

  @override
  Future<FalhaDaFala?> preparar() async {
    if (_stt.isAvailable) return null;
    final ok = await _stt.initialize(
      onError: (erro) => _aoFalhar?.call(_traduzir(erro.errorMsg)),
      // Nem toda parada traz um resultado marcado como final (o silêncio, em
      // alguns aparelhos, só muda o estado). Sem isto o painel ficaria
      // "ouvindo" para sempre com a frase já dita.
      onStatus: (estado) {
        if (estado == SpeechToText.doneStatus) _fechar(_ultimo);
      },
    );
    if (ok) return null;
    // O pacote devolve `false` tanto para "recusou" quanto para "não existe";
    // a permissão é a diferença que a pessoa consegue resolver.
    return await _stt.hasPermission
        ? FalhaDaFala.indisponivel
        : FalhaDaFala.semPermissao;
  }

  @override
  Future<void> ouvir({
    required void Function(String texto, bool fim) aoOuvir,
    required void Function(FalhaDaFala falha) aoFalhar,
  }) async {
    _aoFalhar = aoFalhar;
    _aoOuvir = aoOuvir;
    _ultimo = '';
    _fechou = false;
    await _stt.listen(
      onResult: (r) {
        if (r.finalResult) {
          _fechar(r.recognizedWords);
        } else if (!_fechou) {
          _ultimo = r.recognizedWords;
          aoOuvir(_ultimo, false);
        }
      },
      listenOptions: SpeechListenOptions(
        localeId: localeDaFala(idioma(), PlatformDispatcher.instance.locale),
        listenMode: ListenMode.dictation,
        partialResults: true,
        // Vírgula, ponto, interrogação e exclamação pela pausa e pela
        // entonação, no que a pessoa dita para a IA digitar. Só existe no
        // iPhone (iOS 16+); no Android, o reconhecimento do Google costuma
        // pontuar sozinho. Os pedidos de comando não sofrem com isso: as
        // regras do computador ignoram a pontuação.
        autoPunctuation: true,
        cancelOnError: true,
        pauseFor: _pausa,
        listenFor: _maximo,
      ),
    );
  }

  @override
  Future<void> parar() => _stt.stop();

  @override
  Future<void> cancelar() {
    _fechou = true;
    return _stt.cancel();
  }

  /// Entrega a frase fechada uma vez só, venha ela do resultado final ou do
  /// fim da escuta.
  void _fechar(String texto) {
    if (_fechou) return;
    _fechou = true;
    _ultimo = texto;
    _aoOuvir?.call(texto, true);
  }

  static FalhaDaFala _traduzir(String erro) => switch (erro) {
        'error_no_match' || 'error_speech_timeout' => FalhaDaFala.naoOuviu,
        'error_permission' =>
          FalhaDaFala.semPermissao,
        _ => FalhaDaFala.outra,
      };
}

/// O idioma do reconhecimento: o do app, com o país do celular quando os dois
/// falam a mesma língua ("es_MX" entende melhor um mexicano do que "es_ES").
/// Em português é sempre o do Brasil, que é o que a IA conhece.
String localeDaFala(String idioma, Locale doCelular) {
  final pais = doCelular.countryCode ?? '';
  if (idioma != 'pt' && doCelular.languageCode == idioma && pais.isNotEmpty) {
    return '${idioma}_$pais';
  }
  return switch (idioma) { 'en' => 'en_US', 'es' => 'es_ES', _ => 'pt_BR' };
}
