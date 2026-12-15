import 'package:flutter/services.dart';

/// A data de nascimento digitada, como `DD/MM/AAAA`.
///
/// Era um calendário com campo de texto, e o teclado numérico do Android não
/// tem barra: quem tentava digitar via "formato inválido" sem ter como
/// escrever no formato pedido. Aqui só se digitam os números, e as barras
/// entram sozinhas.

/// Põe as barras entre os números: `23022006` → `23/02/2006`.
///
/// A barra só aparece quando já há um número depois dela. Com a barra no fim
/// (`23/`), apagar o último número deixaria a barra, e apagar a barra a
/// recolocaria — um campo que não deixa voltar.
String comBarras(String digitos) {
  final b = StringBuffer();
  for (var i = 0; i < digitos.length; i++) {
    if (i == 2 || i == 4) b.write('/');
    b.write(digitos[i]);
  }
  return b.toString();
}

/// A máscara do campo: só números, no máximo oito, com as barras.
class MascaraDeData extends TextInputFormatter {
  @override
  TextEditingValue formatEditUpdate(
    TextEditingValue anterior,
    TextEditingValue novo,
  ) {
    var digitos = novo.text.replaceAll(RegExp(r'\D'), '');
    if (digitos.length > 8) digitos = digitos.substring(0, 8);
    final texto = comBarras(digitos);
    return TextEditingValue(
      text: texto,
      selection: TextSelection.collapsed(offset: texto.length),
    );
  }
}

/// A data, se o texto for uma data completa e possível; `null` se não.
///
/// "Possível" é existir no calendário (31/02 não existe), não estar no futuro
/// e não ser de mais de 120 anos atrás — os mesmos limites que o calendário
/// usava.
DateTime? lerDataDeNascimento(String texto, {required DateTime hoje}) {
  final m = RegExp(r'^(\d{2})/(\d{2})/(\d{4})$').firstMatch(texto);
  if (m == null) return null;
  final dia = int.parse(m.group(1)!);
  final mes = int.parse(m.group(2)!);
  final ano = int.parse(m.group(3)!);
  final data = DateTime(ano, mes, dia);
  // O DateTime não recusa 31/02: vira 03/03. Se não voltou igual, não existe.
  if (data.day != dia || data.month != mes || data.year != ano) return null;
  final hojeSemHora = DateTime(hoje.year, hoje.month, hoje.day);
  if (data.isAfter(hojeSemHora)) return null;
  final limite = DateTime(hoje.year - 120, hoje.month, hoje.day);
  if (data.isBefore(limite)) return null;
  return data;
}
