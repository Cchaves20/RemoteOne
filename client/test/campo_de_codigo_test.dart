// Depois de parear, o app do iPhone ficava com a tela preta: o campo do
// código avisava "completo" de novo quando a seleção mudava ou o foco saía, e
// esse segundo aviso fechava a lista de computadores.
import 'package:deskside_client/theme.dart';
import 'package:deskside_client/widgets/campo_de_codigo.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

void main() {
  testWidgets('avisa uma vez por código completo', (tester) async {
    final controller = TextEditingController();
    final avisos = <String>[];
    await tester.pumpWidget(MaterialApp(
      theme: buildTheme(Brightness.dark),
      home: Scaffold(
        body: CampoDeCodigo(controller: controller, onCompleto: avisos.add),
      ),
    ));

    controller.text = 'ABC23XYZK';
    await tester.pump();
    expect(avisos, ['ABC23XYZK']);

    // O teclado do iPhone mexe na seleção; o foco sai ao fechar a folha.
    controller.selection = const TextSelection.collapsed(offset: 3);
    await tester.pump();
    FocusManager.instance.primaryFocus?.unfocus();
    await tester.pump();
    expect(avisos, ['ABC23XYZK'], reason: 'o mesmo código não avisa de novo');

    // Apagou e digitou de novo: aí sim é um aviso novo.
    controller.text = 'ABC23XYZ';
    await tester.pump();
    controller.text = 'ABC23XYZQ';
    await tester.pump();
    expect(avisos, ['ABC23XYZK', 'ABC23XYZQ']);
  });
}
