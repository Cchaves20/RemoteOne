/// O microfone da barra de cima da tela de controle (IA por voz).
///
/// O estado mora em [VozDoComputador], e não no botão: a barra de cima some
/// sozinha depois de alguns segundos e leva o botão junto. Guardado no botão,
/// o estado seria perguntado de novo ao computador a cada vez que a pessoa
/// puxa a barra — e o acompanhamento do download pararia junto com ela.
library;

import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../l10n/strings.dart';
import '../models/device.dart';
import '../models/voz.dart';
import '../services/api_client.dart';
import '../services/fala.dart';
import '../theme.dart';
import 'painel_de_voz.dart';
import 'plano.dart';

/// Se o botão existe para este computador: Windows, Mac ou Linux, com o app
/// num idioma que a IA entende (ver [idiomaDaVoz]). Um Mac com Intel mostra o
/// botão apagado, com o motivo, que é o agente quem diz.
bool vozCabe(Device device, Strings t) =>
    const {'windows', 'macos', 'linux'}.contains(device.os.toLowerCase()) &&
    idiomaDaVoz(t) != null;

/// Com qual computador falar quando o pedido vem de fora da tela de controle
/// (atalho do ícone, microfone do widget): o [pedido], se aceita voz; senão o
/// usado por [ultimo]; senão o primeiro online; senão o primeiro que aceita.
Device? computadorParaVoz(List<Device> devices, Strings t,
    {String pedido = '', String? ultimo}) {
  final aceitam = devices.where((d) => vozCabe(d, t)).toList();
  return aceitam.where((d) => d.deviceId == pedido).firstOrNull ??
      aceitam.where((d) => d.deviceId == ultimo).firstOrNull ??
      aceitam.where((d) => d.online).firstOrNull ??
      aceitam.firstOrNull;
}

/// A IA por voz de um computador, enquanto a tela de controle está aberta.
class VozDoComputador extends ChangeNotifier {
  VozDoComputador({
    required this.api,
    required this.deviceId,
    required this.ehPago,
    this.idioma = 'pt',
    this.intervalo = const Duration(seconds: 3),
    this.esperaParaTentarDeNovo = const Duration(seconds: 10),
  });

  final ApiClient api;
  final String deviceId;

  /// Se a conta tem o plano pago, lido na hora (o plano pode mudar com a tela
  /// aberta). Só decide se vale **preparar** o modelo de antemão: quem cobra
  /// é o servidor.
  final bool Function() ehPago;

  /// O idioma do app (ver [idiomaDaVoz]).
  final String idioma;

  /// De quanto em quanto tempo perguntar enquanto baixa.
  final Duration intervalo;

  /// Quanto esperar para perguntar de novo quando o computador não respondeu.
  final Duration esperaParaTentarDeNovo;

  /// `null` enquanto não se sabe, ou quando o agente não conhece a voz (é
  /// anterior a ela) — e então o botão não aparece.
  EstadoDaVoz? estado;

  Timer? _acompanhamento;
  bool _fechado = false;

  /// Pergunta o estado ao computador. Não lança: sem resposta, sem botão.
  ///
  /// Sem resposta, pergunta de novo algumas vezes antes de desistir: um
  /// computador ocupado (subindo o modelo, um agente reiniciando) não pode
  /// sumir com o botão até a pessoa fechar e abrir a tela.
  Future<void> carregar({int tentativas = 3}) async {
    try {
      mudar(await api.estadoDaVoz(deviceId));
      if (estado?.pronta == true && ehPago()) _preparar();
    } catch (_) {
      // Agente antigo, computador desligado, rede: a tela continua igual.
      if (tentativas > 1 && !_fechado && estado == null) {
        _acompanhamento?.cancel();
        _acompanhamento =
            Timer(esperaParaTentarDeNovo, () => carregar(tentativas: tentativas - 1));
      }
    }
  }

  /// Carrega o modelo no computador antes do primeiro pedido. Sem espera e
  /// sem aviso: se falhar, o pedido carrega na hora, só mais devagar.
  void _preparar() {
    api.prepararVoz(deviceId).catchError((_) {});
  }

  void mudar(EstadoDaVoz novo) {
    if (_fechado) return;
    // Um agente que não sabe o idioma do app entenderia tudo errado: sem
    // botão até ele se atualizar.
    if (!novo.idiomas.contains(idioma)) return;
    final terminouDeBaixar = estado?.baixando == true && novo.pronta;
    estado = novo;
    _acompanhamento?.cancel();
    if (novo.baixando) {
      _acompanhamento = Timer(intervalo, _acompanhar);
    }
    if (terminouDeBaixar && ehPago()) _preparar();
    notifyListeners();
  }

  Future<void> _acompanhar() async {
    try {
      mudar(await api.estadoDaVoz(deviceId));
    } catch (_) {
      // Uma pergunta perdida não para o acompanhamento.
      if (!_fechado && estado?.baixando == true) {
        _acompanhamento = Timer(intervalo, _acompanhar);
      }
    }
  }

  @override
  void dispose() {
    _fechado = true;
    _acompanhamento?.cancel();
    super.dispose();
  }
}

/// O botão em si. Desenha o estado; o toque decide o que fazer com ele.
class BotaoDeVoz extends StatelessWidget {
  const BotaoDeVoz({
    super.key,
    required this.voz,
    required this.t,
    required this.fala,
    this.contextoDaTela,
    this.aoFecharPainel,
    this.programa,
    this.aoCriarAutomacao,
  });

  final VozDoComputador voz;
  final Strings t;

  /// O contexto da tela de controle. Os diálogos e o painel abrem a partir
  /// dele, e não do botão: a barra some sozinha alguns segundos depois do
  /// toque, e um aviso que chegasse depois disso não teria onde abrir.
  final BuildContext? contextoDaTela;

  /// Chamado quando o painel de voz fecha (a tela devolve o som do
  /// computador à saída de música; ver `VideoSession.prepararSaidaDeSom`).
  final VoidCallback? aoFecharPainel;

  /// O executável em primeiro plano no computador, para os exemplos do painel.
  final String? programa;

  /// Chamado quando a pessoa salva uma automação criada por voz.
  final VoidCallback? aoCriarAutomacao;

  /// Criada no primeiro uso: é ela que pede o microfone ao sistema.
  final Fala Function() fala;

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: voz,
      builder: (context, _) {
        final estado = voz.estado;
        if (estado == null) return const SizedBox.shrink();
        // Incompatível: apagado, mas tocável — o toque diz o motivo.
        final cor = estado.incompativel ? Colors.white38 : Colors.white;
        final icone = Icon(
          estado.incompativel ? Icons.mic_off_outlined : Icons.mic_none,
          color: cor,
          size: 22,
        );
        return IconButton(
          key: const Key('voz-botao'),
          tooltip: t.vozTitulo,
          visualDensity: VisualDensity.compact,
          icon: estado.baixando
              ? Stack(
                  alignment: Alignment.center,
                  children: [
                    SizedBox(
                      width: 26,
                      height: 26,
                      child: CircularProgressIndicator(
                        value: estado.progresso,
                        strokeWidth: 2,
                        color: auroraCyan,
                      ),
                    ),
                    Icon(Icons.mic_none, color: cor, size: 16),
                  ],
                )
              : icone,
          onPressed: () => _tocar(contextoDaTela ?? context, estado),
        );
      },
    );
  }

  Future<void> _tocar(BuildContext context, EstadoDaVoz estado) async {
    if (estado.incompativel) {
      return _avisar(context, estado.aviso ?? '',
          tentarDeNovo: estado.tentarDeNovo ? voz.carregar : null);
    }
    if (estado.baixando) {
      ScaffoldMessenger.of(context).showSnackBar(SnackBar(
          content: Text(t.vozBaixando((estado.progresso * 100).floor()))));
      return;
    }
    if (estado.precisaBaixar) {
      if (estado.estado == 'falhou') {
        return _avisar(context, estado.aviso ?? '',
            tentarDeNovo: () => _ativar(context));
      }
      return _perguntarSeBaixa(context);
    }
    // Pronta. Sem plano pago, o servidor recusa antes de a pessoa falar: é ele
    // quem tem a regra e a frase, e o preparar é a pergunta mais barata.
    if (!voz.ehPago()) {
      try {
        await voz.api.prepararVoz(voz.deviceId);
      } catch (e) {
        if (ehLimiteDePlano(e) && context.mounted) {
          await mostrarLimiteDePlano(context, t, e.toString());
          return;
        }
      }
    }
    if (!context.mounted) return;
    await abrirPainelDeVoz(
      context,
      api: voz.api,
      t: t,
      deviceId: voz.deviceId,
      fala: fala(),
      aoMudarEstado: voz.mudar,
      programa: programa,
      aoCriarAutomacao: aoCriarAutomacao,
    );
    aoFecharPainel?.call();
  }

  Future<void> _ativar(BuildContext context) async {
    try {
      voz.mudar(await voz.api.ativarVoz(voz.deviceId));
      final estado = voz.estado;
      if (estado != null && estado.baixando && context.mounted) {
        ScaffoldMessenger.of(context).showSnackBar(SnackBar(
            content: Text(t.vozBaixando((estado.progresso * 100).floor()))));
      }
    } catch (e) {
      if (!context.mounted) return;
      if (ehLimiteDePlano(e)) {
        await mostrarLimiteDePlano(context, t, e.toString());
      } else {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(e.toString())));
      }
    }
  }

  Future<void> _perguntarSeBaixa(BuildContext context) async {
    final baixar = await showDialog<bool>(
      context: context,
      builder: (dialogo) => AlertDialog(
        icon: const Icon(Icons.mic_none),
        title: Text(t.vozBaixarTitulo),
        content: Text(t.vozBaixarTexto),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(dialogo).pop(false),
            child: Text(t.cancel),
          ),
          FilledButton(
            key: const Key('voz-baixar'),
            onPressed: () => Navigator.of(dialogo).pop(true),
            child: Text(t.vozBaixar),
          ),
        ],
      ),
    );
    if (baixar == true && context.mounted) await _ativar(context);
  }

  /// O motivo de a IA não funcionar neste computador, sempre com a frase de
  /// que o controle remoto segue normal (ver "Compatibilidade" no desenho).
  Future<void> _avisar(BuildContext context, String aviso,
      {Future<void> Function()? tentarDeNovo}) {
    return showDialog<void>(
      context: context,
      builder: (dialogo) => AlertDialog(
        icon: const Icon(Icons.mic_off_outlined),
        title: Text(t.vozTitulo),
        content: Text('$aviso ${t.vozContinua}', key: const Key('voz-aviso')),
        actions: [
          if (tentarDeNovo != null)
            TextButton(
              onPressed: () {
                Navigator.of(dialogo).pop();
                tentarDeNovo();
              },
              child: Text(t.retry),
            ),
          FilledButton(
            onPressed: () => Navigator.of(dialogo).pop(),
            child: Text(t.planoEntendi),
          ),
        ],
      ),
    );
  }
}
