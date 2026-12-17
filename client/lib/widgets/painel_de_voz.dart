/// O painel da IA por voz: ouvir, mandar, mostrar o resultado.
///
/// Abre embaixo da tela de controle, por cima da imagem do computador, e
/// começa a ouvir na hora — o toque no microfone da barra já foi o "começar".
/// Daqui: tocar no microfone grande envia; alguns segundos de silêncio também;
/// o "x" fecha sem mandar nada (ver `docs/ia-por-voz.md`, "Para o usuário").
///
/// As frases do resultado vêm prontas do computador. O painel só escolhe o
/// ícone e, quando o computador pede, mostra o botão de confirmar.
library;

import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../l10n/strings.dart';
import '../models/voz.dart';
import '../services/api_client.dart';
import '../services/fala.dart';
import '../theme.dart';
import 'plano.dart';

/// Abre o painel. [aoMudarEstado] recebe o estado da IA quando o computador
/// responde que ela não está pronta (o botão da barra se redesenha com ele).
Future<void> abrirPainelDeVoz(
  BuildContext context, {
  required ApiClient api,
  required Strings t,
  required String deviceId,
  required Fala fala,
  void Function(EstadoDaVoz estado)? aoMudarEstado,
}) async {
  // O painel devolve a frase do servidor quando o pedido esbarrou no plano.
  // O aviso do plano abre **depois** que ele fecha: um diálogo por cima de uma
  // folha que ainda está ouvindo seria duas conversas ao mesmo tempo.
  final limite = await showModalBottomSheet<String>(
    context: context,
    backgroundColor: const Color(0xFF14162C),
    shape: const RoundedRectangleBorder(
      borderRadius: BorderRadius.vertical(top: Radius.circular(20)),
    ),
    builder: (_) => PainelDeVoz(
      api: api,
      t: t,
      deviceId: deviceId,
      fala: fala,
      aoMudarEstado: aoMudarEstado,
    ),
  );
  if (limite != null && context.mounted) {
    await mostrarLimiteDePlano(context, t, limite);
  }
}

enum _Fase { preparando, ouvindo, enviando, resultado }

class PainelDeVoz extends StatefulWidget {
  const PainelDeVoz({
    super.key,
    required this.api,
    required this.t,
    required this.deviceId,
    required this.fala,
    this.aoMudarEstado,
  });

  final ApiClient api;
  final Strings t;
  final String deviceId;
  final Fala fala;
  final void Function(EstadoDaVoz estado)? aoMudarEstado;

  @override
  State<PainelDeVoz> createState() => _PainelDeVozState();
}

class _PainelDeVozState extends State<PainelDeVoz> {
  _Fase _fase = _Fase.preparando;
  String _texto = '';

  /// O que o computador respondeu, ou uma falha daqui (microfone, rede) no
  /// mesmo formato — o desenho do resultado é um só.
  ResultadoDeVoz? _resultado;

  Strings get t => widget.t;

  @override
  void initState() {
    super.initState();
    _comecar();
  }

  @override
  void dispose() {
    if (_fase == _Fase.ouvindo || _fase == _Fase.preparando) {
      widget.fala.cancelar();
    }
    super.dispose();
  }

  Future<void> _comecar() async {
    setState(() {
      _fase = _Fase.preparando;
      _texto = '';
      _resultado = null;
    });
    final falha = await widget.fala.preparar();
    if (!mounted) return;
    if (falha != null) {
      _mostrarFalha(falha);
      return;
    }
    setState(() => _fase = _Fase.ouvindo);
    await widget.fala.ouvir(
      aoOuvir: (texto, fim) {
        if (!mounted || _fase != _Fase.ouvindo) return;
        setState(() => _texto = texto);
        if (fim) _enviar();
      },
      aoFalhar: (falha) {
        if (!mounted || _fase != _Fase.ouvindo) return;
        // "Não ouvi" com texto já na tela é o silêncio do fim: manda o que
        // tem. Sem texto, o próprio envio diz que não ouviu.
        if (falha == FalhaDaFala.naoOuviu) {
          _enviar();
        } else {
          _mostrarFalha(falha);
        }
      },
    );
  }

  void _mostrarFalha(FalhaDaFala falha) {
    setState(() {
      _fase = _Fase.resultado;
      _resultado = ResultadoDeVoz(
        desfecho: 'erro',
        mensagem: switch (falha) {
          FalhaDaFala.semPermissao => t.vozSemPermissao,
          FalhaDaFala.indisponivel => t.vozSemReconhecimento,
          FalhaDaFala.naoOuviu => t.vozNaoOuvi,
          FalhaDaFala.outra => t.vozFalhaDaFala,
        },
      );
    });
  }

  /// O toque no microfone grande: fecha a frase. O texto chega com `fim` e
  /// é ele que envia — mandar daqui perderia as últimas palavras, que o
  /// sistema ainda está reconhecendo.
  Future<void> _pararDeOuvir() async {
    if (_fase != _Fase.ouvindo) return;
    await widget.fala.parar();
  }

  Future<void> _enviar({String? confirmar}) async {
    if (confirmar == null) {
      if (_fase != _Fase.ouvindo) return;
      if (_texto.trim().isEmpty) {
        _mostrarFalha(FalhaDaFala.naoOuviu);
        return;
      }
    }
    setState(() => _fase = _Fase.enviando);
    ResultadoDeVoz resultado;
    try {
      resultado = await widget.api.pedidoDeVoz(
        widget.deviceId,
        texto: confirmar == null ? _texto.trim() : '',
        confirmar: confirmar,
      );
    } catch (e) {
      if (!mounted) return;
      if (ehLimiteDePlano(e)) {
        Navigator.of(context).pop(e.toString());
        return;
      }
      resultado = ResultadoDeVoz(
        desfecho: 'erro',
        mensagem: e is ApiException ? e.message : t.vozFalhaDaFala,
      );
    }
    if (!mounted) return;
    final estado = resultado.voz;
    if (estado != null) widget.aoMudarEstado?.call(estado);
    setState(() {
      _fase = _Fase.resultado;
      _resultado = resultado;
    });
  }

  @override
  Widget build(BuildContext context) {
    return SafeArea(
      child: Padding(
        padding: const EdgeInsets.fromLTRB(18, 8, 8, 18),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                Expanded(
                  child: Text(
                    t.vozTitulo,
                    style: const TextStyle(
                      fontFamily: fonteDosTitulos,
                      color: Colors.white,
                      fontWeight: FontWeight.w600,
                      fontSize: 17,
                    ),
                  ),
                ),
                IconButton(
                  key: const Key('voz-fechar'),
                  tooltip: t.cancel,
                  icon: const Icon(Icons.close, color: Colors.white70),
                  onPressed: () => Navigator.of(context).pop(),
                ),
              ],
            ),
            Padding(
              padding: const EdgeInsets.only(right: 10),
              child: switch (_fase) {
                _Fase.preparando || _Fase.ouvindo => _ouvindo(),
                _Fase.enviando => _enviando(),
                _Fase.resultado => _mostrarResultado(_resultado!),
              },
            ),
          ],
        ),
      ),
    );
  }

  Widget _ouvindo() {
    final ouvindo = _fase == _Fase.ouvindo;
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        const SizedBox(height: 8),
        // O texto aparece enquanto a pessoa fala: é como ela confere que o
        // celular entendeu antes de mandar.
        ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 48),
          child: Text(
            _texto.isEmpty ? t.vozPodeFalar : _texto,
            key: const Key('voz-texto'),
            textAlign: TextAlign.center,
            style: TextStyle(
              color: _texto.isEmpty ? Colors.white54 : Colors.white,
              fontSize: 18,
            ),
          ),
        ),
        const SizedBox(height: 16),
        Semantics(
          button: true,
          label: t.vozToqueParaEnviar,
          child: InkResponse(
            key: const Key('voz-enviar'),
            onTap: ouvindo ? _pararDeOuvir : null,
            radius: 44,
            child: Container(
              width: 76,
              height: 76,
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                gradient: ouvindo ? auroraGradient : null,
                color: ouvindo ? null : Colors.white12,
              ),
              child: const Icon(Icons.mic, color: Colors.white, size: 36),
            ),
          ),
        ),
        const SizedBox(height: 10),
        Text(t.vozToqueParaEnviar,
            style: const TextStyle(color: Colors.white54, fontSize: 13)),
      ],
    );
  }

  Widget _enviando() {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 24),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text('"$_texto"',
              textAlign: TextAlign.center,
              style: const TextStyle(color: Colors.white70, fontSize: 16)),
          const SizedBox(height: 18),
          const SizedBox(
            width: 28,
            height: 28,
            child: CircularProgressIndicator(strokeWidth: 3, color: auroraCyan),
          ),
          const SizedBox(height: 12),
          Text(t.vozEnviando, style: const TextStyle(color: Colors.white54)),
        ],
      ),
    );
  }

  Widget _mostrarResultado(ResultadoDeVoz r) {
    final (icone, cor) = switch (r.desfecho) {
      'feito' => (Icons.check_circle_outline, auroraCyan),
      'confirmar' => (Icons.help_outline, Colors.white),
      'recusado' => (Icons.shield_outlined, const Color(0xFFFFC857)),
      'aviso' || 'nao_pronta' => (Icons.info_outline, const Color(0xFFFFC857)),
      _ => (Icons.error_outline, const Color(0xFFFF8A80)),
    };
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (_texto.isNotEmpty) ...[
          Text('"$_texto"',
              style: const TextStyle(color: Colors.white54, fontSize: 14)),
          const SizedBox(height: 10),
        ],
        Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Icon(icone, color: cor),
            const SizedBox(width: 10),
            Expanded(
              child: Text(
                r.mensagem,
                key: const Key('voz-resultado'),
                style: const TextStyle(color: Colors.white, fontSize: 16),
              ),
            ),
          ],
        ),
        const SizedBox(height: 16),
        Row(
          mainAxisAlignment: MainAxisAlignment.end,
          children: r.pedeConfirmacao
              ? [
                  TextButton(
                    onPressed: () => Navigator.of(context).pop(),
                    child: Text(t.cancel),
                  ),
                  const SizedBox(width: 8),
                  FilledButton(
                    key: const Key('voz-confirmar'),
                    onPressed: () => _enviar(confirmar: r.confirmacao),
                    child: Text(t.vozConfirmar),
                  ),
                ]
              : [
                  TextButton.icon(
                    key: const Key('voz-de-novo'),
                    onPressed: _comecar,
                    icon: const Icon(Icons.mic_none),
                    label: Text(t.vozFalarDeNovo),
                  ),
                ],
        ),
      ],
    );
  }
}
