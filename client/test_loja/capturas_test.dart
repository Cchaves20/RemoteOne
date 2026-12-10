// Capturas das telas do app para as lojas, com dados de exemplo.
//
// Não roda com o `flutter test` de sempre (fica fora de `test/`). Para gerar:
//
//   flutter test test_loja/capturas_test.dart
//
// As imagens saem em `build/capturas/`, sem moldura nem frase: a montagem
// final é do `scripts/montar-imagens-da-loja.py`.
import 'dart:convert';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:deskside_client/l10n/strings.dart';
import 'package:deskside_client/models/device.dart';
import 'package:deskside_client/screens/automations_screen.dart';
import 'package:deskside_client/screens/devices_screen.dart';
import 'package:deskside_client/screens/files_screen.dart';
import 'package:deskside_client/screens/profiles_screen.dart';
import 'package:deskside_client/services/api_client.dart';
import 'package:deskside_client/services/app_state.dart';
import 'package:deskside_client/services/token_store.dart';
import 'package:deskside_client/theme.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// As fontes de verdade: sem isto o teste desenha tudo com a Ahem (quadrados).
Future<void> _carregarFontes() async {
  // O executável do teste mora em <sdk>/bin/cache/artifacts/engine/<plataforma>/.
  var dir = File(Platform.resolvedExecutable).parent;
  while (!Directory('${dir.path}/artifacts/material_fonts').existsSync()) {
    dir = dir.parent;
  }
  final material = '${dir.path}/artifacts/material_fonts';

  Future<void> carregar(String familia, List<String> arquivos) async {
    final loader = FontLoader(familia);
    for (final a in arquivos) {
      final bytes = File(a).readAsBytesSync();
      loader.addFont(Future.value(ByteData.sublistView(bytes)));
    }
    await loader.load();
  }

  await carregar('Roboto', [
    for (final p in ['Regular', 'Medium', 'Bold', 'Light'])
      '$material/Roboto-$p.ttf',
  ]);
  await carregar('MaterialIcons', ['$material/MaterialIcons-Regular.otf']);
  await carregar('SpaceGrotesk', [
    'assets/fonts/SpaceGrotesk-600.ttf',
    'assets/fonts/SpaceGrotesk-700.ttf',
  ]);
  await carregar('JetBrainsMono', [
    'assets/fonts/JetBrainsMono-400.ttf',
    'assets/fonts/JetBrainsMono-500.ttf',
  ]);
}

final _naoAtendidos = <String>{};

/// O servidor de mentira: uma conta paga, quatro computadores e o que as
/// telas pedem.
Future<http.Response> _servidor(http.Request req) async {
  http.Response json(Object corpo) => http.Response(
        jsonEncode(corpo),
        200,
        headers: {'content-type': 'application/json; charset=utf-8'},
      );
  final caminho = req.url.path.replaceFirst('/api/v1', '');
  switch (caminho) {
    case '/auth/me':
      return json({
        'id': 1,
        'email': 'ana@example.com',
        'first_name': 'Ana',
        'last_name': 'Souza',
        'plano': 'pago',
      });
    case '/devices':
      return json(_computadores);
    case '/automations':
      return json({'automations': _automacoes});
    case '/profiles':
      return json({'profiles': [], 'order': []});
    case '/widget':
      return json({});
  }
  if (caminho.endsWith('/foreground')) {
    return json({
      'app': {'exe': 'excel.exe', 'name': 'Excel'},
    });
  }
  if (caminho.endsWith('/presentation')) {
    return json({'on': false, 'auto': true});
  }
  if (caminho.endsWith('/files')) {
    return json(_pasta);
  }
  _naoAtendidos.add('${req.method} $caminho');
  return http.Response('{}', 404);
}

final _computadores = [
  {
    'device_id': 'pc1',
    'name': 'PC-Escritório',
    'os': 'windows',
    'hostname': 'escritorio',
    'online': true,
  },
  {
    'device_id': 'pc2',
    'name': 'Notebook',
    'os': 'windows',
    'hostname': 'NOTEBOOK',
    'online': true,
  },
  {
    'device_id': 'pc3',
    'name': 'MacBook',
    'os': 'macos',
    'hostname': 'macbook',
    'online': true,
  },
  {
    'device_id': 'pc4',
    'name': 'Servidor de casa',
    'os': 'linux',
    'hostname': 'servidor',
    'online': false,
  },
];

final _automacoes = [
  {
    'id': 'a1',
    'name': 'Fim do expediente',
    'icon': 'home',
    'device_id': 'pc1',
    'schedule_time': '18:00',
    'schedule_days': [0, 1, 2, 3, 4],
    'steps': [
      {'kind': 'save_all'},
      {'kind': 'close_all'},
      {'kind': 'media', 'action': 'mute'},
      {'kind': 'power', 'action': 'sleep'},
    ],
  },
  {
    'id': 'a2',
    'name': 'Começar o dia',
    'icon': 'work',
    'device_id': 'pc1',
    'steps': [
      {'kind': 'launch', 'id': r'C:\Apps\Outlook.lnk'},
      {'kind': 'launch', 'id': r'C:\Apps\Microsoft Teams.lnk'},
    ],
  },
  {
    'id': 'a3',
    'name': 'Apresentação',
    'icon': 'slideshow',
    'device_id': 'pc2',
    'steps': [
      {'kind': 'launch', 'id': r'C:\Apps\PowerPoint.lnk'},
    ],
  },
];

final _pasta = {
  'path': r'C:\Users\Ana\Documents',
  'parent': r'C:\Users\Ana',
  'entries': [
    {
      'name': 'Clientes',
      'path': r'C:\Users\Ana\Documents\Clientes',
      'is_dir': true
    },
    {
      'name': 'Contratos',
      'path': r'C:\Users\Ana\Documents\Contratos',
      'is_dir': true
    },
    {
      'name': 'Fotos da viagem',
      'path': r'C:\Users\Ana\Documents\Fotos da viagem',
      'is_dir': true
    },
    {
      'name': 'Orçamento 2027.xlsx',
      'path': r'C:\Users\Ana\Documents\Orçamento 2027.xlsx',
      'size': 48230
    },
    {
      'name': 'Proposta comercial.pdf',
      'path': r'C:\Users\Ana\Documents\Proposta comercial.pdf',
      'size': 1843200
    },
    {
      'name': 'Reunião de segunda.docx',
      'path': r'C:\Users\Ana\Documents\Reunião de segunda.docx',
      'size': 23110
    },
    {
      'name': 'Apresentação.pptx',
      'path': r'C:\Users\Ana\Documents\Apresentação.pptx',
      'size': 5242880
    },
    {
      'name': 'notas.txt',
      'path': r'C:\Users\Ana\Documents\notas.txt',
      'size': 1204
    },
  ],
  'total': 8,
};

Future<AppState> _estado() async {
  // Fora de `test/` o analisador não sabe que isto é teste.
  // ignore: invalid_use_of_visible_for_testing_member
  SharedPreferences.setMockInitialValues({'themeMode': 'dark'});
  final tokens = InMemoryTokenStore();
  await tokens.save('a', 'r');
  final state = AppState(ApiClient(
    baseUrl: 'https://deskside.com.br',
    tokenStore: tokens,
    httpClient: MockClient(_servidor),
  ));
  await state.loadPreferences();
  state.language = AppLanguage.ptBr;
  state.themeMode = ThemeMode.dark;
  await state.carregarSessaoGuardada();
  return state;
}

/// Um celular Android comum: 1080 × 2340 pixels, densidade 2,625.
const _celular = (largura: 1080.0, altura: 2340.0, densidade: 2.625);

/// Tablet de 10": 1600 × 2560, densidade 2.
const _tablet = (largura: 1600.0, altura: 2560.0, densidade: 2.0);

Future<void> _capturar(
  WidgetTester tester,
  String nome,
  Widget tela, {
  ({double largura, double altura, double densidade}) aparelho = _celular,
  Future<void> Function(WidgetTester)? antes,
}) async {
  tester.view.physicalSize = Size(aparelho.largura, aparelho.altura);
  tester.view.devicePixelRatio = aparelho.densidade;
  final chave = GlobalKey();
  await tester.pumpWidget(RepaintBoundary(
    key: chave,
    child: MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: buildTheme(Brightness.dark),
      darkTheme: buildTheme(Brightness.dark),
      themeMode: ThemeMode.dark,
      home: tela,
    ),
  ));
  // As telas pedem os dados ao abrir: dá tempo de o servidor de mentira
  // responder e de as animações de entrada terminarem.
  for (var i = 0; i < 20; i++) {
    await tester
        .runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
    await tester.pump(const Duration(milliseconds: 100));
  }
  if (antes != null) await antes(tester);
  final limite =
      chave.currentContext!.findRenderObject()! as RenderRepaintBoundary;
  final imagem = await tester
      .runAsync(() => limite.toImage(pixelRatio: aparelho.densidade));
  final png = await tester
      .runAsync(() => imagem!.toByteData(format: ui.ImageByteFormat.png));
  final saida = File('build/capturas/$nome.png')..createSync(recursive: true);
  saida.writeAsBytesSync(png!.buffer.asUint8List());
}

void main() {
  setUpAll(_carregarFontes);
  tearDownAll(() {
    if (_naoAtendidos.isNotEmpty) {
      // ignore: avoid_print
      print('Pedidos sem resposta: $_naoAtendidos');
    }
  });

  for (final (sufixo, aparelho) in [('', _celular), ('-tablet', _tablet)]) {
    testWidgets('computadores$sufixo', (tester) async {
      final state = (await tester.runAsync(_estado))!;
      await _capturar(
          tester,
          'computadores$sufixo',
          aparelho: aparelho,
          DevicesScreen(state: state));
    });

    testWidgets('menu do computador$sufixo', (tester) async {
      final state = (await tester.runAsync(_estado))!;
      await _capturar(
          tester,
          'menu$sufixo',
          aparelho: aparelho,
          DevicesScreen(state: state), antes: (t) async {
        await t.longPress(find.text('Notebook'));
        for (var i = 0; i < 10; i++) {
          await t.runAsync(
              () => Future<void>.delayed(const Duration(milliseconds: 20)));
          await t.pump(const Duration(milliseconds: 100));
        }
      });
    });

    testWidgets('automações$sufixo', (tester) async {
      final state = (await tester.runAsync(_estado))!;
      await _capturar(
          tester,
          'automacoes$sufixo',
          aparelho: aparelho,
          ProfilesScreen(state: state), antes: (t) async {
        // Os perfis vêm primeiro na tela; a imagem é das automações.
        await t.drag(find.byType(Scrollable).first,
            Offset(0, aparelho == _tablet ? -420 : -560));
        await t.pump(const Duration(seconds: 1));
      });
    });

    testWidgets('horário marcado$sufixo', (tester) async {
      final state = (await tester.runAsync(_estado))!;
      await tester.runAsync(state.refreshDevices);
      final a = (await tester.runAsync(state.api.automations))!.first;
      await _capturar(
          tester,
          'horario$sufixo',
          aparelho: aparelho,
          AutomationEditorScreen(state: state, automation: a),
          antes: (t) async {
        // O nome e o ícone vêm primeiro; a imagem é do horário e dos passos.
        await t.drag(find.byType(Scrollable).first,
            Offset(0, aparelho == _tablet ? -420 : -640));
        await t.pump(const Duration(seconds: 1));
      });
    });

    testWidgets('arquivos$sufixo', (tester) async {
      final state = (await tester.runAsync(_estado))!;
      final pc = Device.fromJson(_computadores.first);
      await _capturar(
          tester,
          'arquivos$sufixo',
          aparelho: aparelho,
          FilesScreen(state: state, device: pc));
    });
  }
}
