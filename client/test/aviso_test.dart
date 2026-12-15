// O botão dos avisos ("Controlar" no computador offline, "Desfazer"...).
//
// Ele saía na cor padrão do Material, um azul-escuro que no modo escuro quase
// sumia no fundo do aviso. O contraste mínimo é o do WCAG para texto: 4,5:1.
import 'package:deskside_client/theme.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

double _contraste(Color a, Color b) {
  final la = a.computeLuminance();
  final lb = b.computeLuminance();
  final (claro, escuro) = la > lb ? (la, lb) : (lb, la);
  return (claro + 0.05) / (escuro + 0.05);
}

void main() {
  for (final brilho in Brightness.values) {
    test('o botão do aviso se lê no tema ${brilho.name}', () {
      final aviso = buildTheme(brilho).snackBarTheme;
      expect(aviso.actionTextColor, isNotNull);
      expect(
        _contraste(aviso.actionTextColor!, aviso.backgroundColor!),
        greaterThanOrEqualTo(4.5),
      );
    });

    testWidgets('e é essa a cor que o botão usa, no tema ${brilho.name}',
        (tester) async {
      await tester.pumpWidget(MaterialApp(
        theme: buildTheme(brilho),
        home: Scaffold(
          body: Builder(
            builder: (context) => TextButton(
              onPressed: () => ScaffoldMessenger.of(context).showSnackBar(
                SnackBar(
                  content: const Text('PC-Caio está offline.'),
                  action: SnackBarAction(label: 'Controlar', onPressed: () {}),
                ),
              ),
              child: const Text('abrir'),
            ),
          ),
        ),
      ));
      await tester.tap(find.text('abrir'));
      await tester.pumpAndSettle();
      final texto = tester.widget<Text>(find.text('Controlar'));
      final estilo = DefaultTextStyle.of(tester.element(find.text('Controlar')))
          .style
          .merge(texto.style);
      final botao = tester.widget<TextButton>(find.ancestor(
        of: find.text('Controlar'),
        matching: find.byType(TextButton),
      ));
      final cor = botao.style?.foregroundColor?.resolve({}) ?? estilo.color;
      expect(cor, auroraCyan);
    });
  }
}
