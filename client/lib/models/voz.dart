/// A IA por voz num computador (ver `docs/ia-por-voz.md`).
///
/// Quem decide tudo é o agente: se a IA cabe naquele computador, se já foi
/// baixada, o que entendeu do pedido. O app só desenha o que ele manda, e as
/// frases vêm prontas de lá — o app não tem uma segunda cópia dos avisos para
/// ficar diferente da primeira.
library;

import '../l10n/strings.dart';
import 'automation.dart';

/// O código do idioma do app para a IA por voz, ou `null` nos que ela não
/// entende (chinês e francês): aí o microfone não aparece.
String? idiomaDaVoz(Strings t) => switch (t.lang) {
      AppLanguage.ptBr => 'pt',
      AppLanguage.en => 'en',
      AppLanguage.es => 'es',
      _ => null,
    };

/// Como a IA está naquele computador. O agente manda `estado` e os campos do
/// caso (`agent/src/voz/mod.rs`, `Estado`).
class EstadoDaVoz {
  const EstadoDaVoz({
    required this.estado,
    this.aviso,
    this.tentarDeNovo = false,
    this.feito = 0,
    this.total = 0,
    this.idiomas = const ['pt'],
  });

  /// `incompativel`, `nao_instalada`, `baixando`, `pronta` ou `falhou`.
  final String estado;

  /// Com `incompativel` ou `falhou`: a frase do motivo.
  final String? aviso;

  /// Com `incompativel`: se a pessoa pode resolver (espaço em disco).
  final bool tentarDeNovo;

  /// Com `baixando`: bytes baixados e o total.
  final int feito;
  final int total;

  /// Os idiomas que o Deskside daquele computador entende. As versões
  /// anteriores não dizem: só sabiam português.
  final List<String> idiomas;

  bool get incompativel => estado == 'incompativel';
  bool get pronta => estado == 'pronta';
  bool get baixando => estado == 'baixando';

  /// Ainda não baixada, ou o download caiu: tocar no botão (re)começa.
  bool get precisaBaixar => estado == 'nao_instalada' || estado == 'falhou';

  /// De 0 a 1, para a barra do download.
  double get progresso => total <= 0 ? 0 : (feito / total).clamp(0, 1);

  factory EstadoDaVoz.fromJson(Map<String, dynamic> json) => EstadoDaVoz(
        estado: json['estado'] as String? ?? '',
        aviso: json['aviso'] as String?,
        tentarDeNovo: json['tentar_de_novo'] as bool? ?? false,
        feito: (json['feito'] as num?)?.toInt() ?? 0,
        total: (json['total'] as num?)?.toInt() ?? 0,
        idiomas: (json['idiomas'] as List?)?.whereType<String>().toList() ??
            const ['pt'],
      );
}

/// O que o computador respondeu a um pedido falado.
class ResultadoDeVoz {
  const ResultadoDeVoz({
    required this.desfecho,
    required this.mensagem,
    this.confirmacao,
    this.voz,
    this.automacao,
  });

  /// `feito`, `confirmar`, `aviso`, `recusado`, `erro`, `nao_pronta` ou
  /// `automacao`.
  final String desfecho;

  /// A frase para a pessoa, já pronta.
  final String mensagem;

  /// Com `confirmar`: o código que executa exatamente o que foi mostrado.
  final String? confirmacao;

  /// Com `nao_pronta`: como a IA está naquele computador.
  final EstadoDaVoz? voz;

  /// Com `automacao`: a que a IA montou. Ainda não foi salva.
  final Automation? automacao;

  bool get pedeConfirmacao => desfecho == 'confirmar' && confirmacao != null;

  factory ResultadoDeVoz.fromJson(Map<String, dynamic> json) => ResultadoDeVoz(
        desfecho: json['desfecho'] as String? ?? 'erro',
        mensagem: json['mensagem'] as String? ?? '',
        confirmacao: json['confirmacao'] as String?,
        voz: json['voz'] is Map<String, dynamic>
            ? EstadoDaVoz.fromJson(json['voz'] as Map<String, dynamic>)
            : null,
        automacao: json['automacao'] is Map<String, dynamic>
            ? Automation.fromJson(json['automacao'] as Map<String, dynamic>)
            : null,
      );
}
