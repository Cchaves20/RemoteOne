// A automação que roda uma vez só ("amanhã às oito abre o Chrome"): na lista,
// ela diz o dia; no editor, dá para mudar o dia ou fazê-la se repetir.
import 'dart:convert';

import 'package:deskside_client/models/automation.dart';
import 'package:deskside_client/screens/automations_screen.dart';
import 'package:deskside_client/screens/profiles_screen.dart';
import 'package:deskside_client/services/api_client.dart';
import 'package:deskside_client/services/app_state.dart';
import 'package:deskside_client/services/token_store.dart';
import 'package:deskside_client/theme.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart';
import 'package:shared_preferences/shared_preferences.dart';

String _data(DateTime d) => d.toIso8601String().substring(0, 10);

Map<String, dynamic> _unica(String id, DateTime dia, {bool perdida = false}) => {
      'id': id,
      'name': id,
      'steps': [
        {'kind': 'close', 'name': 'chrome'}
      ],
      'device_id': 'pc1',
      'schedule_time': '08:00',
      'schedule_date': _data(dia),
      'schedule_missed': perdida,
    };

void main() {
  late List<http.Request> pedidos;
  late AppState state;

  void preparar(WidgetTester tester, List<Map<String, dynamic>> lista) {
    SharedPreferences.setMockInitialValues({});
    tester.view.physicalSize = const Size(1170, 2532);
    tester.view.devicePixelRatio = 3;
    addTearDown(tester.view.reset);
    pedidos = [];
    state = AppState(ApiClient(
      baseUrl: 'http://teste',
      tokenStore: InMemoryTokenStore(),
      httpClient: MockClient((req) async {
        pedidos.add(req);
        final corpo = req.method == 'PUT'
            ? {...jsonDecode(req.body) as Map, 'id': 'x'}
            : req.url.path.endsWith('/automations')
                ? {'automations': lista}
                : {};
        return http.Response(jsonEncode(corpo), 200,
            headers: {'content-type': 'application/json; charset=utf-8'});
      }),
    ));
  }

  testWidgets('na lista, diz o dia e se ela se perdeu', (tester) async {
    final hoje = DateTime.now();
    final amanha = DateTime(hoje.year, hoje.month, hoje.day + 1);
    final ontem = DateTime(hoje.year, hoje.month, hoje.day - 1);
    preparar(tester, [
      _unica('a', amanha),
      _unica('b', ontem, perdida: true),
      _unica('c', ontem),
    ]);
    await state.loadAutomations();
    await tester.pumpWidget(MaterialApp(
      theme: buildTheme(Brightness.dark),
      home: ProfilesScreen(state: state),
    ));
    await tester.pumpAndSettle();
    final t = state.t;
    expect(find.textContaining(t.automationOnce(t.amanha, '08:00')),
        findsOneWidget);
    expect(find.textContaining(t.automationOnceMissed), findsOneWidget);
    final esperando = find.textContaining(t.automationOnceWaiting);
    await tester.scrollUntilVisible(esperando, 200,
        scrollable: find.byType(Scrollable).first);
    expect(esperando, findsOneWidget);
  });

  testWidgets('no editor, guarda o dia ou passa a repetir', (tester) async {
    final hoje = DateTime.now();
    final amanha = DateTime(hoje.year, hoje.month, hoje.day + 1);
    preparar(tester, []);
    final t = state.t;
    Future<Map<String, dynamic>> salvar({bool repetir = false}) async {
      await tester.pumpWidget(MaterialApp(
        theme: buildTheme(Brightness.dark),
        home: Builder(
          builder: (context) => TextButton(
            onPressed: () => Navigator.of(context).push(MaterialPageRoute<void>(
              builder: (_) => AutomationEditorScreen(
                state: state,
                automation: Automation.fromJson(_unica('x', amanha)),
              ),
            )),
            child: const Text('abrir'),
          ),
        ),
      ));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      final texto = find.text(t.automationOnce(t.amanha, '08:00'));
      await tester.scrollUntilVisible(texto, 200,
          scrollable: find.byType(Scrollable).first);
      // Dias da semana e um dia só não valem juntos.
      expect(find.byType(FilterChip), findsNothing);
      if (repetir) {
        await tester.tap(find.text(t.automationOnceRepeat));
        await tester.pumpAndSettle();
        expect(find.byType(FilterChip), findsWidgets);
      }
      await tester.tap(find.text(t.save).first);
      await tester.pumpAndSettle();
      return jsonDecode(pedidos.lastWhere((r) => r.method == 'PUT').body)
          as Map<String, dynamic>;
    }

    expect((await salvar())['schedule_date'], _data(amanha));
    expect((await salvar(repetir: true))['schedule_date'], '');
  });
}
