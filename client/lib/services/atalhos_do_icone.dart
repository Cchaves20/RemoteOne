/// Os atalhos que aparecem ao segurar o ícone do Deskside.
///
/// "Falar com o computador" (a IA por voz, quando algum computador a aceita)
/// e automações, até quatro itens no total. Tocou e roda. É o atalho mais curto que existe para
/// o recurso: sem abrir a lista, sem escolher nada — e, no iPhone e no
/// Android, sem configurar coisa nenhuma no sistema.
///
/// ## Quais automações
///
/// As escolhidas na tela de widgets (Configurações › Widgets), na ordem dos
/// toques. Sem escolha, as quatro primeiras da lista da conta. Quem decide é
/// `AppState.automacoesDoIcone`.
///
/// ## Como o toque chega à automação
///
/// O sistema avisa o app com o `type` do atalho (`automacao:<id>`). O app
/// guarda o pedido em `AppState.atalhoPendente`, e quem o executa é a tela de
/// computadores, porque é ela que tem onde mostrar a pergunta "em qual
/// computador?" e o resultado. Guardar em vez de executar na hora resolve os
/// dois casos difíceis: o app abrindo do zero (a sessão ainda nem voltou) e o
/// app com bloqueio ligado (a automação espera o desbloqueio).
library;

import 'package:quick_actions/quick_actions.dart';

import '../models/automation.dart';

/// Quantos atalhos o ícone mostra. Os dois sistemas mostram quatro com folga;
/// mais que isso o iPhone corta sem avisar.
const maxAtalhosDoIcone = 4;

const _prefixoAutomacao = 'automacao:';

/// O atalho da IA por voz. `voz:` sozinho é "escolha o computador"; o do
/// widget vem com ele (`voz:<id>`).
const atalhoDeVoz = 'voz:';

/// Os itens do menu do ícone para estas automações. [voz] é o título do item
/// da IA por voz, quando ele cabe; vem primeiro e ocupa uma das quatro vagas.
List<ShortcutItem> itensDoIcone(List<Automation> automacoes, {String? voz}) => [
      if (voz != null) ShortcutItem(type: atalhoDeVoz, localizedTitle: voz),
      for (final a in automacoes
          .where((a) => a.id.isNotEmpty)
          .take(maxAtalhosDoIcone - (voz == null ? 0 : 1)))
        ShortcutItem(type: '$_prefixoAutomacao${a.id}', localizedTitle: a.name),
    ];

/// O computador que um atalho de voz pede: `''` para "escolha", `null` se o
/// atalho não for de voz.
String? computadorDoAtalhoDeVoz(String tipo) =>
    tipo.startsWith(atalhoDeVoz) ? tipo.substring(atalhoDeVoz.length) : null;

/// A automação que um atalho pede, ou `null` se não for de automação.
String? automacaoDoAtalho(String tipo) {
  if (!tipo.startsWith(_prefixoAutomacao)) return null;
  final id = tipo.substring(_prefixoAutomacao.length);
  return id.isEmpty ? null : id;
}

/// Fala com o sistema. Separado das funções acima para elas serem testáveis
/// sem plugin nenhum.
class AtalhosDoIcone {
  AtalhosDoIcone([QuickActions? sistema]) : _sistema = sistema ?? const QuickActions();

  final QuickActions _sistema;

  /// O que foi publicado por último, para não reescrever o menu do sistema a
  /// cada `notifyListeners` do app — e são muitos.
  String? _publicado;

  Future<void> iniciar(void Function(String tipo) aoTocar) =>
      _sistema.initialize(aoTocar);

  /// Publica os atalhos destas automações, se mudaram desde a última vez.
  /// Lista vazia (saiu da conta) limpa o menu.
  Future<void> sincronizar(List<Automation> automacoes, {String? voz}) async {
    final itens = itensDoIcone(automacoes, voz: voz);
    final assinatura =
        itens.map((i) => '${i.type}\u0000${i.localizedTitle}').join('\u0001');
    if (assinatura == _publicado) return;
    _publicado = assinatura;
    try {
      if (itens.isEmpty) {
        await _sistema.clearShortcutItems();
      } else {
        await _sistema.setShortcutItems(itens);
      }
    } catch (_) {
      // Atalho do ícone é conveniência: falhar aqui não pode derrubar nada.
      _publicado = null;
    }
  }
}
