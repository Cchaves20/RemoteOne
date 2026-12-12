// A data de nascimento do cadastro: o teclado numérico do Android não tem
// barra, e o campo pedia "DD/MM/AAAA". Agora só se digitam os números.
import 'package:deskside_client/l10n/strings.dart';
import 'package:deskside_client/models/data_de_nascimento.dart';
import 'package:deskside_client/screens/signup_screen.dart';
import 'package:deskside_client/services/api_client.dart';
import 'package:deskside_client/services/app_state.dart';
import 'package:deskside_client/services/token_store.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart';

TextEditingValue _digitar(TextEditingValue antes, String novo) =>
    MascaraDeData().formatEditUpdate(antes, TextEditingValue(text: novo));

void main() {
  group('as barras entram sozinhas', () {
    test('uma tecla de cada vez, como no teclado', () {
      var v = TextEditingValue.empty;
      final vistos = <String>[];
      for (final c in '23022006'.split('')) {
        v = _digitar(v, v.text + c);
        vistos.add(v.text);
      }
      expect(vistos, [
        '2',
        '23',
        '23/0',
        '23/02',
        '23/02/2',
        '23/02/20',
        '23/02/200',
        '23/02/2006',
      ]);
      expect(v.selection.baseOffset, v.text.length, reason: 'cursor no fim');
    });

    test('colar com ou sem barras dá no mesmo, e o excesso fica de fora', () {
      expect(_digitar(TextEditingValue.empty, '23022006').text, '23/02/2006');
      expect(_digitar(TextEditingValue.empty, '23/02/2006').text, '23/02/2006');
      expect(_digitar(TextEditingValue.empty, '23.02.2006').text, '23/02/2006');
      expect(_digitar(TextEditingValue.empty, '230220061').text, '23/02/2006');
    });

    test('apagar volta pelo mesmo caminho, sem barra sobrando', () {
      // Com a barra só entre números, apagar o último número de "23/0" deixa
      // "23" — e não "23/", que apagaria e voltaria a aparecer.
      var v = const TextEditingValue(text: '23/0');
      v = _digitar(v, '23/');
      expect(v.text, '23');
    });
  });

  group('a data lida', () {
    final hoje = DateTime(2026, 12, 12);

    test('uma data completa e possível', () {
      expect(
          lerDataDeNascimento('23/02/2006', hoje: hoje), DateTime(2006, 2, 23));
    });

    test('incompleta não é data', () {
      expect(lerDataDeNascimento('23/02/200', hoje: hoje), isNull);
      expect(lerDataDeNascimento('', hoje: hoje), isNull);
    });

    test('dia que não existe é recusado, e não vira o mês seguinte', () {
      expect(lerDataDeNascimento('31/02/2006', hoje: hoje), isNull);
      expect(lerDataDeNascimento('00/01/2006', hoje: hoje), isNull);
      expect(lerDataDeNascimento('10/13/2006', hoje: hoje), isNull);
      expect(
          lerDataDeNascimento('29/02/2004', hoje: hoje), DateTime(2004, 2, 29));
      expect(lerDataDeNascimento('29/02/2005', hoje: hoje), isNull);
    });

    test('nem futuro nem mais de 120 anos', () {
      expect(lerDataDeNascimento('12/12/2026', hoje: hoje),
          DateTime(2026, 12, 12));
      expect(lerDataDeNascimento('13/12/2026', hoje: hoje), isNull);
      expect(lerDataDeNascimento('12/12/1906', hoje: hoje),
          DateTime(1906, 12, 12));
      expect(lerDataDeNascimento('11/12/1906', hoje: hoje), isNull);
    });
  });

  group('na tela de cadastro', () {
    Future<void> abrir(WidgetTester tester) async {
      final state = AppState(ApiClient(
        baseUrl: 'http://teste',
        tokenStore: InMemoryTokenStore(),
        httpClient: MockClient((_) async => http.Response('{}', 404)),
      ))
        ..language = AppLanguage.ptBr;
      await tester.pumpWidget(MaterialApp(home: SignupScreen(state: state)));
    }

    Finder campo() => find.widgetWithText(TextField, 'Data de nascimento');

    testWidgets('digitar só os números mostra a data com barras',
        (tester) async {
      await abrir(tester);
      await tester.enterText(campo(), '23022006');
      await tester.pump();
      expect(find.text('23/02/2006'), findsOneWidget);
      expect(find.text('Data inválida'), findsNothing);
      final f = tester.widget<TextField>(campo());
      expect(f.keyboardType, TextInputType.number);
    });

    testWidgets('data impossível avisa, mas só depois de completa',
        (tester) async {
      await abrir(tester);
      await tester.enterText(campo(), '3102');
      await tester.pump();
      expect(find.text('Data inválida'), findsNothing);
      await tester.enterText(campo(), '31022006');
      await tester.pump();
      expect(find.text('Data inválida'), findsOneWidget);
    });
  });
}
