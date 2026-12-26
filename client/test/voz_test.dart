import 'dart:convert';

import 'package:deskside_client/l10n/strings.dart';
import 'package:deskside_client/models/device.dart';
import 'package:deskside_client/models/voz.dart';
import 'package:deskside_client/services/api_client.dart';
import 'package:deskside_client/services/fala.dart';
import 'package:deskside_client/services/token_store.dart';
import 'package:deskside_client/widgets/botao_de_voz.dart';
import 'package:deskside_client/widgets/painel_de_voz.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart';

const t = Strings(AppLanguage.ptBr);

/// Uma fala de mentira: o teste diz o que foi "falado" e quando.
class FalaFalsa implements Fala {
  FalaFalsa({this.falhaAoPreparar});

  final FalhaDaFala? falhaAoPreparar;
  void Function(String, bool)? _aoOuvir;
  void Function(FalhaDaFala)? _aoFalhar;
  String _ultimo = '';
  bool cancelou = false;

  @override
  Future<FalhaDaFala?> preparar() async => falhaAoPreparar;

  @override
  Future<void> ouvir({
    required void Function(String texto, bool fim) aoOuvir,
    required void Function(FalhaDaFala falha) aoFalhar,
  }) async {
    _aoOuvir = aoOuvir;
    _aoFalhar = aoFalhar;
  }

  void dizer(String texto) {
    _ultimo = texto;
    _aoOuvir?.call(texto, false);
  }

  void falhar(FalhaDaFala falha) => _aoFalhar?.call(falha);

  @override
  Future<void> parar() async => _aoOuvir?.call(_ultimo, true);

  @override
  Future<void> cancelar() async => cancelou = true;
}

ApiClient api(Future<http.Response> Function(http.Request) responder) =>
    ApiClient(
      baseUrl: 'http://test',
      tokenStore: InMemoryTokenStore(),
      httpClient: MockClient(responder),
    );

http.Response json(Object corpo, [int status = 200]) =>
    http.Response(jsonEncode(corpo), status,
        headers: {'content-type': 'application/json; charset=utf-8'});

/// Uma tela com um botão que abre o painel, como a de controle faz.
Widget telaComPainel(ApiClient api, Fala fala,
        {void Function(EstadoDaVoz)? aoMudarEstado}) =>
    MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () => abrirPainelDeVoz(context,
                api: api,
                t: t,
                deviceId: 'pc1',
                fala: fala,
                aoMudarEstado: aoMudarEstado),
            child: const Text('abrir'),
          ),
        ),
      ),
    );

void main() {
  group('modelos', () {
    test('estado baixando, com o progresso', () {
      final e = EstadoDaVoz.fromJson(
          {'estado': 'baixando', 'feito': 250, 'total': 1000});
      expect(e.baixando, isTrue);
      expect(e.progresso, 0.25);
      expect(e.precisaBaixar, isFalse);
    });

    test('estado incompatível traz o aviso e se dá para tentar de novo', () {
      final e = EstadoDaVoz.fromJson({
        'estado': 'incompativel',
        'motivo': 'espaco',
        'aviso': 'Falta espaço.',
        'tentar_de_novo': true,
      });
      expect(e.incompativel, isTrue);
      expect(e.aviso, 'Falta espaço.');
      expect(e.tentarDeNovo, isTrue);
    });

    test('download que falhou pede para baixar de novo', () {
      expect(EstadoDaVoz.fromJson({'estado': 'falhou', 'aviso': 'x'}).precisaBaixar,
          isTrue);
      expect(EstadoDaVoz.fromJson({'estado': 'nao_instalada'}).precisaBaixar,
          isTrue);
    });

    test('resultado que pede confirmação, e o que não está pronto', () {
      final r = ResultadoDeVoz.fromJson({
        'desfecho': 'confirmar',
        'mensagem': 'Confirmar: Fechando chrome?',
        'confirmacao': 'abc',
      });
      expect(r.pedeConfirmacao, isTrue);
      final n = ResultadoDeVoz.fromJson({
        'desfecho': 'nao_pronta',
        'mensagem': 'Baixando a IA por voz (10%).',
        'voz': {'estado': 'baixando', 'feito': 1, 'total': 10},
      });
      expect(n.voz?.baixando, isTrue);
    });
  });

  test('o botão existe nos três sistemas e nos três idiomas da IA', () {
    const windows = Device(deviceId: 'a', name: 'PC', os: 'windows', hostname: 'h');
    const mac = Device(deviceId: 'b', name: 'Mac', os: 'macos', hostname: 'h');
    expect(vozCabe(windows, t), isTrue);
    const linux = Device(deviceId: 'c', name: 'Linux', os: 'linux', hostname: 'h');
    expect(vozCabe(mac, t), isTrue);
    expect(vozCabe(linux, t), isTrue);
    expect(vozCabe(windows, const Strings(AppLanguage.en)), isTrue);
    expect(vozCabe(windows, const Strings(AppLanguage.es)), isTrue);
    expect(vozCabe(windows, const Strings(AppLanguage.fr)), isFalse);
    expect(vozCabe(windows, const Strings(AppLanguage.zh)), isFalse);
    const outro = Device(deviceId: 'd', name: 'X', os: 'freebsd', hostname: 'h');
    expect(vozCabe(outro, t), isFalse);
  });

  test('em outro idioma, só com um agente que diga que o entende', () {
    VozDoComputador voz(String idioma) => VozDoComputador(
        api: api((_) async => json({})),
        deviceId: 'pc1',
        ehPago: () => false,
        idioma: idioma);
    final antigo = EstadoDaVoz.fromJson({'estado': 'pronta'});
    final novo = EstadoDaVoz.fromJson({
      'estado': 'pronta',
      'idiomas': ['pt', 'en', 'es'],
    });
    expect((voz('en')..mudar(antigo)).estado, isNull);
    expect((voz('en')..mudar(novo)).estado?.pronta, isTrue);
    expect((voz('pt')..mudar(antigo)).estado?.pronta, isTrue);
  });

  test('a fala é ouvida no idioma do app e no país do celular', () {
    expect(localeDaFala('pt', const Locale('pt', 'PT')), 'pt_BR');
    expect(localeDaFala('es', const Locale('es', 'MX')), 'es_MX');
    expect(localeDaFala('es', const Locale('pt', 'BR')), 'es_ES');
    expect(localeDaFala('en', const Locale('en')), 'en_US');
  });

  test('os exemplos acompanham o programa e existem nos três idiomas', () {
    expect(t.vozExemplos('chrome.exe'), contains('desce a página'));
    expect(t.vozExemplos('spotify'), contains('próxima música'));
    expect(t.vozExemplos(null), contains('quanto de bateria tem?'));
    for (final lang in [AppLanguage.ptBr, AppLanguage.en, AppLanguage.es]) {
      for (final p in [null, 'safari', 'vlc.exe', 'winword.exe']) {
        expect(Strings(lang).vozExemplos(p), hasLength(3), reason: '$lang $p');
      }
    }
  });

  test('fora da tela de controle, escolhe um computador que aceite voz', () {
    const linux = Device(
        deviceId: 'lin', name: 'Outro', os: 'freebsd', hostname: 'h', online: true);
    const sala =
        Device(deviceId: 'sala', name: 'Sala', os: 'windows', hostname: 'h');
    const escritorio = Device(
        deviceId: 'esc',
        name: 'Escritório',
        os: 'windows',
        hostname: 'h',
        online: true);
    final todos = [linux, sala, escritorio];
    // O do widget, quando aceita voz.
    expect(computadorParaVoz(todos, t, pedido: 'sala')?.deviceId, 'sala');
    expect(computadorParaVoz(todos, t, pedido: 'lin')?.deviceId, 'esc');
    // O último usado, depois o primeiro online.
    expect(computadorParaVoz(todos, t, ultimo: 'sala')?.deviceId, 'sala');
    expect(computadorParaVoz(todos, t)?.deviceId, 'esc');
    expect(computadorParaVoz([sala], t)?.deviceId, 'sala');
    expect(computadorParaVoz([linux], t), isNull);
    expect(computadorParaVoz(todos, const Strings(AppLanguage.fr)), isNull);
  });

  test('o pedido manda o texto, e a confirmação manda só o código', () async {
    final corpos = <Map<String, dynamic>>[];
    final cliente = api((req) async {
      expect(req.url.path, '/api/v1/devices/pc1/voz');
      corpos.add(jsonDecode(req.body) as Map<String, dynamic>);
      return json({'desfecho': 'feito', 'mensagem': 'ok'});
    });
    await cliente.pedidoDeVoz('pc1', texto: 'abre o youtube');
    await cliente.pedidoDeVoz('pc1', confirmar: 'abc');
    await cliente.pedidoDeVoz('pc1', texto: ' oi', ditado: true);
    const sempre = {'idioma': 'pt', 'cria_automacao': true, 'agenda_uma_vez': true};
    expect(corpos[0], {'texto': 'abre o youtube', ...sempre});
    expect(corpos[1], {'texto': '', 'confirmar': 'abc', ...sempre});
    expect(corpos[2], {'texto': ' oi', 'ditado': true, ...sempre});
  });

  group('painel', () {
    testWidgets('fala, envia ao tocar e mostra o resultado', (tester) async {
      final fala = FalaFalsa();
      String? enviado;
      final cliente = api((req) async {
        enviado = (jsonDecode(req.body) as Map)['texto'] as String;
        return json({
          'desfecho': 'feito',
          'mensagem': "Pesquisando 'lofi' no YouTube.",
        });
      });
      await tester.pumpWidget(telaComPainel(cliente, fala));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();

      expect(find.text(t.vozPodeFalar), findsOneWidget);
      fala.dizer('procura lofi no youtube');
      await tester.pump();
      // O texto aparece enquanto a pessoa fala.
      expect(find.text('procura lofi no youtube'), findsOneWidget);

      await tester.tap(find.byKey(const Key('voz-enviar')));
      await tester.pumpAndSettle();
      expect(enviado, 'procura lofi no youtube');
      expect(find.text("Pesquisando 'lofi' no YouTube."), findsOneWidget);
    });

    testWidgets('confirmar manda o código e mostra o que foi feito',
        (tester) async {
      final fala = FalaFalsa();
      final corpos = <Map>[];
      final cliente = api((req) async {
        final corpo = jsonDecode(req.body) as Map;
        corpos.add(corpo);
        if (corpo['confirmar'] == null) {
          return json({
            'desfecho': 'confirmar',
            'mensagem': 'Confirmar: Fechando chrome?',
            'confirmacao': 'cod1',
          });
        }
        return json({'desfecho': 'feito', 'mensagem': 'Fechei o Chrome.'});
      });
      await tester.pumpWidget(telaComPainel(cliente, fala));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      fala.dizer('fecha o chrome');
      await tester.tap(find.byKey(const Key('voz-enviar')));
      await tester.pumpAndSettle();

      expect(find.text('Confirmar: Fechando chrome?'), findsOneWidget);
      await tester.tap(find.byKey(const Key('voz-confirmar')));
      await tester.pumpAndSettle();
      expect(corpos.last['confirmar'], 'cod1');
      expect(find.text('Fechei o Chrome.'), findsOneWidget);
    });

    testWidgets('tocar num exemplo manda a frase', (tester) async {
      final corpos = <Map<String, dynamic>>[];
      final fala = FalaFalsa();
      await tester.pumpWidget(telaComPainel(api((req) async {
        corpos.add(jsonDecode(req.body) as Map<String, dynamic>);
        return json({'desfecho': 'feito', 'mensagem': 'Bateria em 76%.'});
      }), fala));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('voz-exemplo-quanto de bateria tem?')));
      await tester.pumpAndSettle();
      expect(corpos.single['texto'], 'quanto de bateria tem?');
      expect(corpos.single['idioma'], 'pt');
      expect(fala.cancelou, isTrue);
      expect(find.text('Bateria em 76%.'), findsOneWidget);
    });

    testWidgets('cabe com o celular deitado', (tester) async {
      tester.view.physicalSize = const Size(720, 330);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      await tester.pumpWidget(
          telaComPainel(api((_) async => json({})), FalaFalsa()));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      final microfone = tester.getRect(find.byKey(const Key('voz-enviar')));
      expect(microfone.bottom, lessThan(330));
      expect(find.text(t.vozExperimente), findsOneWidget);
    });

    testWidgets('os exemplos somem quando a pessoa fala', (tester) async {
      final fala = FalaFalsa();
      await tester.pumpWidget(telaComPainel(api((_) async => json({})), fala));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      expect(find.text(t.vozExperimente), findsOneWidget);
      fala.dizer('abre');
      await tester.pump();
      expect(find.text(t.vozExperimente), findsNothing);
    });

    testWidgets('automação montada pela IA só é salva com o toque', (tester) async {
      final pedidos = <http.Request>[];
      final fala = FalaFalsa();
      await tester.pumpWidget(telaComPainel(api((req) async {
        pedidos.add(req);
        if (req.url.path.endsWith('/automations')) {
          return json({...jsonDecode(req.body) as Map, 'id': 'a1'}, 201);
        }
        return json({
          'desfecho': 'automacao',
          'mensagem': 'Criar a automação "desligar às 18h"?',
          'automacao': {
            'name': 'desligar às 18h',
            'steps': [
              {'kind': 'power', 'action': 'shutdown'}
            ],
            'schedule_time': '18:00',
            'schedule_date': '2026-12-27',
            'schedule_days': [0, 4],
          },
        });
      }), fala));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      fala.dizer('segunda e sexta às 18h desliga o computador');
      await tester.tap(find.byKey(const Key('voz-enviar')));
      await tester.pumpAndSettle();
      expect(jsonDecode(pedidos.single.body)['cria_automacao'], isTrue);

      await tester.tap(find.byKey(const Key('voz-criar-automacao')));
      await tester.pumpAndSettle();
      final salva = jsonDecode(pedidos.last.body) as Map<String, dynamic>;
      expect(pedidos.last.url.path, endsWith('/automations'));
      expect(salva['device_id'], 'pc1');
      expect(salva['schedule_time'], '18:00');
      // Sem a data, o servidor a rodaria todo dia.
      expect(salva['schedule_date'], '2026-12-27');
      expect(salva['schedule_days'], [0, 4]);
      expect(salva['steps'], [
        {'kind': 'power', 'action': 'shutdown'}
      ]);
      expect(find.text(t.vozAutomacaoCriada('desligar às 18h')), findsOneWidget);
    });

    testWidgets('silêncio sem palavra nenhuma não manda nada', (tester) async {
      final fala = FalaFalsa();
      var pedidos = 0;
      final cliente = api((req) async {
        pedidos++;
        return json({});
      });
      await tester.pumpWidget(telaComPainel(cliente, fala));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      fala.falhar(FalhaDaFala.naoOuviu);
      await tester.pumpAndSettle();
      expect(pedidos, 0);
      expect(find.text(t.vozNaoOuvi), findsOneWidget);
    });

    testWidgets('sem microfone, diz onde liberar', (tester) async {
      final fala = FalaFalsa(falhaAoPreparar: FalhaDaFala.semPermissao);
      await tester.pumpWidget(telaComPainel(api((_) async => json({})), fala));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      expect(find.text(t.vozSemPermissao), findsOneWidget);
    });

    testWidgets('o x fecha sem mandar nada', (tester) async {
      final fala = FalaFalsa();
      var pedidos = 0;
      final cliente = api((req) async {
        pedidos++;
        return json({});
      });
      await tester.pumpWidget(telaComPainel(cliente, fala));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      fala.dizer('abre o word');
      await tester.tap(find.byKey(const Key('voz-fechar')));
      await tester.pumpAndSettle();
      expect(pedidos, 0);
      expect(fala.cancelou, isTrue);
      expect(find.text(t.vozTitulo), findsNothing);
    });

    testWidgets('limite de plano fecha o painel e abre o aviso do plano',
        (tester) async {
      final fala = FalaFalsa();
      final cliente = api((_) async => json(
          {'detail': 'a IA por voz faz parte do Deskside pago'}, 402));
      await tester.pumpWidget(telaComPainel(cliente, fala));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      fala.dizer('aumenta o som');
      await tester.tap(find.byKey(const Key('voz-enviar')));
      await tester.pumpAndSettle();
      expect(find.byKey(const Key('voz-enviar')), findsNothing);
      expect(find.text(t.planoLimiteTitulo), findsOneWidget);
    });

    testWidgets('ditado manda frase por frase, com espaço, até parar',
        (tester) async {
      final fala = FalaFalsa();
      final corpos = <Map>[];
      final cliente = api((req) async {
        corpos.add(jsonDecode(req.body) as Map);
        return json({'desfecho': 'feito', 'mensagem': 'Digitei.'});
      });
      await tester.pumpWidget(telaComPainel(cliente, fala));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('voz-ditado')));
      await tester.pump();
      expect(find.text(t.vozDitadoExplica), findsOneWidget);

      // Primeira frase: fecha pelo silêncio e a escuta recomeça sozinha.
      fala.dizer('Oi, tudo bem?');
      fala.falhar(FalhaDaFala.naoOuviu);
      await tester.pump(const Duration(milliseconds: 400));
      // Silêncio sem palavra nenhuma não manda nada nem encerra.
      fala.falhar(FalhaDaFala.naoOuviu);
      await tester.pump(const Duration(milliseconds: 400));
      fala.dizer('Me chamo Caio.');
      await tester.tap(find.byKey(const Key('voz-enviar')));
      await tester.pumpAndSettle();

      expect(corpos, [
        {
          'texto': 'Oi, tudo bem?', 'ditado': true, 'idioma': 'pt',
          'cria_automacao': true, 'agenda_uma_vez': true, //
        },
        {
          'texto': ' Me chamo Caio.', 'ditado': true, 'idioma': 'pt',
          'cria_automacao': true, 'agenda_uma_vez': true, //
        },
      ]);
      expect(find.text(t.vozDitadoFim), findsOneWidget);
    });

    testWidgets('ditado recusado para e mostra o porquê', (tester) async {
      final fala = FalaFalsa();
      var pedidos = 0;
      final cliente = api((req) async {
        pedidos++;
        return json({'desfecho': 'recusado', 'mensagem': 'Número de cartão.'});
      });
      await tester.pumpWidget(telaComPainel(cliente, fala));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('voz-ditado')));
      await tester.pump();
      fala.dizer('4111 1111 1111 1111');
      fala.falhar(FalhaDaFala.naoOuviu);
      await tester.pump(const Duration(milliseconds: 400));
      await tester.pumpAndSettle();
      expect(pedidos, 1);
      expect(find.text('Número de cartão.'), findsOneWidget);
      expect(fala.cancelou, isTrue);
    });

    testWidgets('IA não pronta atualiza o estado do botão', (tester) async {
      final fala = FalaFalsa();
      EstadoDaVoz? novo;
      final cliente = api((_) async => json({
            'desfecho': 'nao_pronta',
            'mensagem': 'Baixando a IA por voz (40%).',
            'voz': {'estado': 'baixando', 'feito': 4, 'total': 10},
          }));
      await tester.pumpWidget(
          telaComPainel(cliente, fala, aoMudarEstado: (e) => novo = e));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      fala.dizer('abre o spotify');
      await tester.tap(find.byKey(const Key('voz-enviar')));
      await tester.pumpAndSettle();
      expect(novo?.baixando, isTrue);
      expect(find.text('Baixando a IA por voz (40%).'), findsOneWidget);
    });
  });

  group('botão', () {
    Widget tela(VozDoComputador voz) => MaterialApp(
          home: Scaffold(
            appBar: AppBar(actions: [
              BotaoDeVoz(voz: voz, t: t, fala: FalaFalsa.new),
            ]),
          ),
        );

    testWidgets('sem resposta do agente, não aparece', (tester) async {
      final voz = VozDoComputador(
          api: api((_) async => http.Response('', 504)),
          deviceId: 'pc1',
          ehPago: () => true);
      await voz.carregar(tentativas: 1);
      await tester.pumpWidget(tela(voz));
      expect(find.byKey(const Key('voz-botao')), findsNothing);
    });

    testWidgets('sem resposta na primeira vez, pergunta de novo', (tester) async {
      var perguntas = 0;
      final voz = VozDoComputador(
          api: api((_) async {
            perguntas++;
            return perguntas == 1
                ? http.Response('', 504)
                : json({
                    'voz': {'estado': 'pronta'}
                  });
          }),
          deviceId: 'pc1',
          ehPago: () => false,
          esperaParaTentarDeNovo: const Duration(milliseconds: 10));
      await voz.carregar();
      await tester.pumpWidget(tela(voz));
      expect(find.byKey(const Key('voz-botao')), findsNothing);
      await tester.pump(const Duration(milliseconds: 20));
      await tester.pump();
      expect(perguntas, 2);
      expect(find.byKey(const Key('voz-botao')), findsOneWidget);
      voz.dispose();
    });

    testWidgets('incompatível mostra o motivo e que o controle segue',
        (tester) async {
      final voz = VozDoComputador(
          api: api((_) async => json({
                'voz': {
                  'estado': 'incompativel',
                  'motivo': 'memoria',
                  'aviso': 'Este computador não tem memória suficiente.',
                  'tentar_de_novo': false,
                }
              })),
          deviceId: 'pc1',
          ehPago: () => true);
      await voz.carregar();
      await tester.pumpWidget(tela(voz));
      await tester.tap(find.byKey(const Key('voz-botao')));
      await tester.pumpAndSettle();
      final aviso = tester.widget<Text>(find.byKey(const Key('voz-aviso')));
      expect(aviso.data, contains('memória suficiente'));
      expect(aviso.data, endsWith(t.vozContinua));
    });

    testWidgets('não instalada: pergunta, baixa e acompanha até ficar pronta',
        (tester) async {
      var leituras = 0;
      var preparou = false;
      var ativou = false;
      final cliente = api((req) async {
        switch (req.url.path) {
          case '/api/v1/devices/pc1/voz/ativar':
            ativou = true;
            return json({
              'voz': {'estado': 'baixando', 'feito': 0, 'total': 100}
            });
          case '/api/v1/devices/pc1/voz/preparar':
            preparou = true;
            return http.Response('', 204);
          default:
            leituras++;
            return json({
              'voz': leituras == 1
                  ? {'estado': 'nao_instalada'}
                  : {'estado': 'pronta'}
            });
        }
      });
      final voz = VozDoComputador(
          api: cliente,
          deviceId: 'pc1',
          ehPago: () => true,
          intervalo: const Duration(milliseconds: 10));
      await voz.carregar();
      await tester.pumpWidget(tela(voz));

      await tester.tap(find.byKey(const Key('voz-botao')));
      await tester.pumpAndSettle();
      expect(find.text(t.vozBaixarTitulo), findsOneWidget);
      await tester.tap(find.byKey(const Key('voz-baixar')));
      await tester.pump();
      await tester.pump();
      expect(ativou, isTrue);
      expect(voz.estado?.baixando, isTrue);
      expect(find.text(t.vozBaixando(0)), findsOneWidget);

      // O acompanhamento pergunta de novo sozinho até o download acabar.
      await tester.pump(const Duration(milliseconds: 20));
      await tester.pump();
      expect(voz.estado?.pronta, isTrue);
      // E, pronta, já carrega o modelo para o primeiro pedido.
      expect(preparou, isTrue);
      voz.dispose();
    });
  });
}
