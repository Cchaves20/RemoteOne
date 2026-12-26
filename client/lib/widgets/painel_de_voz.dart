/// O painel da IA por voz: ouvir, mandar, mostrar o resultado.
///
/// Abre embaixo da tela de controle, por cima da imagem do computador, e
/// começa a ouvir na hora — o toque no microfone da barra já foi o "começar".
/// Daqui: tocar no microfone grande envia; alguns segundos de silêncio também;
/// o "x" fecha sem mandar nada (ver `docs/ia-por-voz.md`, "Para o usuário").
///
/// No modo ditado, cada frase fechada vai direto para o campo em foco no
/// computador, sem passar pela IA, e o painel volta a ouvir — até a pessoa
/// tocar no microfone de novo.
///
/// As frases do resultado vêm prontas do computador. O painel só escolhe o
/// ícone e, quando o computador pede, mostra o botão de confirmar.
library;

import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../l10n/strings.dart';
import '../models/automation.dart';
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
  String? programa,
  VoidCallback? aoCriarAutomacao,
}) async {
  // O painel devolve a frase do servidor quando o pedido esbarrou no plano.
  // O aviso do plano abre **depois** que ele fecha: um diálogo por cima de uma
  // folha que ainda está ouvindo seria duas conversas ao mesmo tempo.
  final limite = await showModalBottomSheet<String>(
    context: context,
    // Do tamanho do que mostra, e não de meia tela: com o celular deitado,
    // meia tela não cabe nem o microfone.
    isScrollControlled: true,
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
      programa: programa,
      aoCriarAutomacao: aoCriarAutomacao,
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
    this.programa,
    this.aoCriarAutomacao,
  });

  final ApiClient api;
  final Strings t;
  final String deviceId;
  final Fala fala;
  final void Function(EstadoDaVoz estado)? aoMudarEstado;

  /// O executável em primeiro plano no computador, quando se sabe: decide que
  /// exemplos mostrar.
  final String? programa;

  /// Chamado depois de salvar uma automação que a IA montou.
  final VoidCallback? aoCriarAutomacao;

  @override
  State<PainelDeVoz> createState() => _PainelDeVozState();
}

class _PainelDeVozState extends State<PainelDeVoz> {
  _Fase _fase = _Fase.preparando;
  String _texto = '';

  /// Modo ditado: o que se fala é escrito como está, frase por frase.
  bool _ditado = false;

  /// O que já foi mandado neste ditado (para a pessoa ver o texto crescer).
  String _escrito = '';
  int _frases = 0;
  bool _parandoDitado = false;

  /// As frases vão uma de cada vez, na ordem em que foram ditas.
  Future<void> _fila = Future.value();

  /// A escuta recomeça logo depois de fechar uma frase; o sistema precisa
  /// de um instante para encerrar a anterior.
  static const _entreFrases = Duration(milliseconds: 300);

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
      _escrito = '';
      _frases = 0;
      _parandoDitado = false;
    });
    final falha = await widget.fala.preparar();
    if (!mounted) return;
    if (falha != null) {
      _mostrarFalha(falha);
      return;
    }
    setState(() => _fase = _Fase.ouvindo);
    await _ouvir();
  }

  Future<void> _ouvir() => widget.fala.ouvir(
        aoOuvir: (texto, fim) {
          if (!mounted || _fase != _Fase.ouvindo) return;
          setState(() => _texto = texto);
          if (fim) _ditado ? _ditarFrase() : _enviar();
        },
        aoFalhar: (falha) {
          if (!mounted || _fase != _Fase.ouvindo) return;
          // "Não ouvi" com texto já na tela é o silêncio do fim: manda o que
          // tem. Sem texto, o próprio envio diz que não ouviu. No ditado, o
          // silêncio só quer dizer que a pessoa está pensando.
          if (falha == FalhaDaFala.naoOuviu) {
            _ditado ? _ditarFrase() : _enviar();
          } else {
            _mostrarFalha(falha);
          }
        },
      );

  /// Uma frase do ditado fechou: entra na fila e a escuta recomeça.
  void _ditarFrase() {
    final frase = _texto.trim();
    if (frase.isNotEmpty) {
      // O espaço da frente separa esta da anterior, lá no computador.
      final texto = _frases == 0 ? frase : ' $frase';
      setState(() {
        _frases++;
        _escrito += texto;
        _texto = '';
      });
      _fila = _fila.then((_) => _mandarFrase(texto));
    }
    if (_parandoDitado) {
      _fila.then((_) => _encerrarDitado());
      return;
    }
    Future.delayed(_entreFrases, () {
      if (mounted && _fase == _Fase.ouvindo && _ditado && !_parandoDitado) {
        _ouvir();
      }
    });
  }

  Future<void> _mandarFrase(String texto) async {
    if (!mounted || _fase == _Fase.resultado) return;
    ResultadoDeVoz r;
    try {
      r = await widget.api
          .pedidoDeVoz(widget.deviceId, texto: texto, ditado: true);
    } catch (e) {
      if (!mounted) return;
      if (ehLimiteDePlano(e)) {
        widget.fala.cancelar();
        Navigator.of(context).pop(e.toString());
        return;
      }
      r = ResultadoDeVoz(
        desfecho: 'erro',
        mensagem: e is ApiException ? e.message : t.vozFalhaDaFala,
      );
    }
    if (!mounted || r.desfecho == 'feito') return;
    // Recusa, aviso ou erro: o ditado para e mostra o porquê.
    final estado = r.voz;
    if (estado != null) widget.aoMudarEstado?.call(estado);
    if (_fase == _Fase.ouvindo) widget.fala.cancelar();
    setState(() {
      _fase = _Fase.resultado;
      _texto = _escrito;
      _resultado = r;
    });
  }

  /// O toque no microfone durante o ditado: fecha a última frase e encerra.
  Future<void> _pararDitado() async {
    if (_fase != _Fase.ouvindo || _parandoDitado) return;
    _parandoDitado = true;
    if (_texto.trim().isEmpty) {
      await widget.fala.cancelar();
      _fila.then((_) => _encerrarDitado());
      return;
    }
    await widget.fala.parar();
  }

  void _encerrarDitado() {
    if (!mounted || _fase == _Fase.resultado) return;
    setState(() {
      _fase = _Fase.resultado;
      _texto = _escrito;
      _resultado = _frases == 0
          ? ResultadoDeVoz(desfecho: 'erro', mensagem: t.vozNaoOuvi)
          : ResultadoDeVoz(desfecho: 'feito', mensagem: t.vozDitadoFim);
    });
  }

  /// Liga ou desliga o ditado. No meio de um ditado, desligar encerra.
  void _trocarModo() {
    if (_ditado && _frases > 0 && _fase == _Fase.ouvindo) {
      _pararDitado();
      setState(() => _ditado = false);
      return;
    }
    setState(() => _ditado = !_ditado);
    if (_fase == _Fase.resultado) _comecar();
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

  /// Tocar num exemplo faz o mesmo que falar aquela frase.
  Future<void> _usarExemplo(String frase) async {
    if (_fase != _Fase.ouvindo) return;
    setState(() => _texto = frase);
    await widget.fala.cancelar();
    await _enviar();
  }

  /// Salva na conta a automação que a IA montou, pela mesma rota da tela de
  /// automações, presa a este computador (o horário é o dele).
  Future<void> _criarAutomacao(Automation proposta) async {
    setState(() => _fase = _Fase.enviando);
    ResultadoDeVoz resultado;
    try {
      await widget.api
          .createAutomation(proposta.copyWith(deviceId: widget.deviceId));
      widget.aoCriarAutomacao?.call();
      resultado = ResultadoDeVoz(
          desfecho: 'feito', mensagem: t.vozAutomacaoCriada(proposta.name));
    } catch (e) {
      if (!mounted) return;
      if (ehLimiteDePlano(e)) {
        Navigator.of(context).pop(e.toString());
        return;
      }
      resultado = ResultadoDeVoz(
        desfecho: 'erro',
        mensagem: e is ApiException ? e.message : t.vozAutomacaoFalhou,
      );
    }
    if (!mounted) return;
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
                TextButton.icon(
                  key: const Key('voz-ditado'),
                  onPressed: _fase == _Fase.enviando ? null : _trocarModo,
                  style: TextButton.styleFrom(
                    foregroundColor: _ditado ? auroraCyan : Colors.white70,
                  ),
                  icon: Icon(_ditado ? Icons.keyboard : Icons.keyboard_outlined,
                      size: 20),
                  label: Text(t.vozDitado),
                ),
                IconButton(
                  key: const Key('voz-fechar'),
                  tooltip: t.cancel,
                  icon: const Icon(Icons.close, color: Colors.white70),
                  onPressed: () => Navigator.of(context).pop(),
                ),
              ],
            ),
            Flexible(
              child: SingleChildScrollView(
                padding: const EdgeInsets.only(right: 10),
                child: switch (_fase) {
                  _Fase.preparando || _Fase.ouvindo => _ouvindo(),
                  _Fase.enviando => _enviando(),
                  _Fase.resultado => _mostrarResultado(_resultado!),
                },
              ),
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
          child: _ditado
              ? _textoDoDitado()
              : Text(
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
          label: _ditado ? t.vozToqueParaParar : t.vozToqueParaEnviar,
          child: InkResponse(
            key: const Key('voz-enviar'),
            onTap: ouvindo ? (_ditado ? _pararDitado : _pararDeOuvir) : null,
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
        Text(_ditado ? t.vozToqueParaParar : t.vozToqueParaEnviar,
            style: const TextStyle(color: Colors.white54, fontSize: 13)),
        if (!_ditado && _texto.isEmpty) _exemplos(),
      ],
    );
  }

  /// O que dá para pedir agora. Some assim que a pessoa começa a falar.
  Widget _exemplos() {
    return Padding(
      padding: const EdgeInsets.only(top: 14),
      child: Column(
        children: [
          Text(t.vozExperimente,
              style: const TextStyle(color: Colors.white38, fontSize: 12)),
          // Lado a lado quando cabem (celular deitado), um por linha senão.
          Wrap(
            alignment: WrapAlignment.center,
            children: [
              for (final frase in t.vozExemplos(widget.programa))
                TextButton(
                  key: Key('voz-exemplo-$frase'),
                  onPressed: () => _usarExemplo(frase),
                  style: TextButton.styleFrom(
                    foregroundColor: Colors.white70,
                    minimumSize: const Size(0, 36),
                  ),
                  child: Text('"$frase"', textAlign: TextAlign.center),
                ),
            ],
          ),
        ],
      ),
    );
  }

  /// O que já foi escrito, apagado, e a frase de agora, acesa.
  Widget _textoDoDitado() {
    if (_escrito.isEmpty && _texto.isEmpty) {
      return Text(t.vozDitadoExplica,
          key: const Key('voz-texto'),
          textAlign: TextAlign.center,
          style: const TextStyle(color: Colors.white54, fontSize: 16));
    }
    return Text.rich(
      TextSpan(children: [
        TextSpan(
            text: _escrito, style: const TextStyle(color: Colors.white54)),
        if (_texto.isNotEmpty)
          TextSpan(text: _escrito.isEmpty ? _texto : ' $_texto'),
      ]),
      key: const Key('voz-texto'),
      textAlign: TextAlign.center,
      maxLines: 6,
      overflow: TextOverflow.fade,
      style: const TextStyle(color: Colors.white, fontSize: 18),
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
      'automacao' => (Icons.event_repeat, Colors.white),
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
          children: r.automacao != null
              ? [
                  TextButton(
                    onPressed: () => Navigator.of(context).pop(),
                    child: Text(t.cancel),
                  ),
                  const SizedBox(width: 8),
                  FilledButton(
                    key: const Key('voz-criar-automacao'),
                    onPressed: () => _criarAutomacao(r.automacao!),
                    child: Text(t.vozCriarAutomacao),
                  ),
                ]
              : r.pedeConfirmacao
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
