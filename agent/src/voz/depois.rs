//! "**Amanhã às oito** abre o Chrome": separa o quando do que fazer.
//!
//! Quem lê o dia e a hora é este arquivo, e não o modelo. Ele é pequeno e
//! errava as duas coisas ("às nove" virou 21:00, "amanhã" virou "todo dia"), e
//! aqui um erro desliga o computador na hora errada. O modelo recebe só o
//! resto da frase ("abre o Chrome"), que é o que ele entende bem.
//!
//! O app sempre mostra o dia e a hora antes de marcar.

use super::acoes::Acao;
use super::regras::{self, normalizar, Agendar};

/// O relógio do computador: ver `agenda::agora_local`.
pub type Agora = (u32, u8, u16);

/// O que a frase pede para depois.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Depois {
    /// A frase sem o dia e a hora.
    pub resto: String,
    /// `AAAAMMDD`.
    pub dia: u32,
    /// "08:00".
    pub hora: String,
}

impl Depois {
    /// O pedido, com o dia e a hora na frente: `criar_automacao` com uma data
    /// no lugar dos dias (ver `automacao::montar`).
    ///
    /// `None` quando a hora era do próprio pedido ("que horas começa o jogo de
    /// amanhã às quatro"): aí a frase vai inteira ao modelo.
    pub fn marcar(&self, acoes: Vec<Acao>) -> Option<Vec<Acao>> {
        let mut acoes: Vec<Acao> = acoes
            .into_iter()
            .filter(|a| !matches!(a, Acao::CriarAutomacao { .. }))
            .collect();
        if acoes.is_empty()
            || acoes.iter().any(|a| {
                matches!(
                    a,
                    Acao::Pesquisar { .. } | Acao::Informar { .. } | Acao::LerEClicar { .. }
                )
            })
        {
            return None;
        }
        // O aviso (ou a recusa) é o mesmo agora ou depois.
        if acoes
            .iter()
            .any(|a| matches!(a, Acao::NaoConsigo { .. } | Acao::Recusar { .. }))
        {
            return Some(acoes);
        }
        let mut letras = self.resto.chars();
        let nome = letras
            .next()
            .map(|c| c.to_uppercase().collect::<String>() + letras.as_str())
            .unwrap_or_default();
        acoes.insert(
            0,
            Acao::CriarAutomacao {
                nome,
                hora: self.hora.clone(),
                dias: format!(
                    "{:04}-{:02}-{:02}",
                    self.dia / 10_000,
                    self.dia / 100 % 100,
                    self.dia % 100
                ),
            },
        );
        Some(acoes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leitura {
    Quando(Depois),
    /// "Hoje às oito da manhã", dito ao meio-dia.
    JaPassou,
}

const DIA: i32 = 24 * 60;

struct Palavra {
    texto: String,
    /// Sem acento nem pontuação.
    n: String,
    /// Em que palavra da frase estava: "meia-noite" são duas daqui.
    de: usize,
    usada: bool,
}

struct Frase {
    p: Vec<Palavra>,
    a: &'static Agendar,
}

#[derive(Debug, Clone)]
struct Hora {
    minutos: i32,
    periodo: Option<String>,
    /// Meio-dia, 20h, "8:00 da noite": não há duas leituras.
    certa: bool,
    /// Tem algo além do número ("8h", "oito da noite").
    clara: bool,
    fim: usize,
}

impl Frase {
    fn nova(frase: &str) -> Frase {
        let mut p = Vec::new();
        for (de, palavra) in frase.split_whitespace().enumerate() {
            for texto in palavra.split('-').filter(|x| !x.is_empty()) {
                let limpo = texto
                    .to_lowercase()
                    .trim_matches(|c: char| !c.is_alphanumeric())
                    .replace(['.', '\'', '’'], "");
                let n = if limpo.starts_with(|c: char| c.is_ascii_digit()) {
                    limpo
                } else {
                    normalizar(&limpo).replace(' ', "")
                };
                p.push(Palavra {
                    texto: texto.to_string(),
                    n,
                    de,
                    usada: false,
                });
            }
        }
        Frase {
            p,
            a: regras::agendar(),
        }
    }

    fn n(&self, i: usize) -> &str {
        self.p
            .get(i)
            .filter(|p| !p.usada)
            .map_or("", |p| p.n.as_str())
    }

    /// `expressao` está em `i`? Devolve onde ela termina.
    fn casa(&self, i: usize, expressao: &str) -> Option<usize> {
        let mut fim = i;
        for e in expressao.split(' ') {
            if self.n(fim) != e {
                return None;
            }
            fim += 1;
        }
        Some(fim)
    }

    /// A mais longa das expressões que está em `i`.
    fn maior<'a>(
        &self,
        i: usize,
        expressoes: impl Iterator<Item = &'a String>,
    ) -> Option<(&'a String, usize)> {
        expressoes
            .filter_map(|e| self.casa(i, e).map(|fim| (e, fim)))
            .max_by_key(|(_, fim)| *fim)
    }

    /// "8", "oito", "vinte e duas", "thirty five".
    fn numero(&self, i: usize) -> Option<(i32, usize)> {
        let n = self.n(i);
        if !n.is_empty() && n.len() <= 2 && n.chars().all(|c| c.is_ascii_digit()) {
            return Some((n.parse().ok()?, i + 1));
        }
        let v = *self.a.numeros.get(n)?;
        if v >= 20 && v % 10 == 0 {
            let j = i + 1 + usize::from(self.a.liga.contains(self.n(i + 1)));
            if let Some(u) = self.a.numeros.get(self.n(j)) {
                if (1..=9).contains(u) && !self.a.artigos.contains(self.n(j)) {
                    return Some((v + u, j + 1));
                }
            }
        }
        Some((v, i + 1))
    }

    fn sufixo(&self, i: usize) -> Option<usize> {
        self.maior(i, self.a.sufixos.iter()).map(|(_, fim)| fim)
    }

    fn periodo(&self, i: usize) -> Option<(String, usize)> {
        let (e, fim) = self.maior(i, self.a.periodos.keys())?;
        Some((self.a.periodos[e].clone(), fim))
    }

    /// Os minutos depois da hora: "e meia", "e quinze", "trinta".
    fn minutos(&self, i: usize) -> Option<(i32, usize)> {
        let ligada = self.a.liga.contains(self.n(i));
        let j = i + usize::from(ligada);
        if ligada && self.a.meia.contains(self.n(j)) {
            return Some((30, j + 1));
        }
        let (v, mut fim) = self.numero(j)?;
        if v > 59 || (!ligada && v < 10) || self.a.artigos.contains(self.n(j)) {
            return None;
        }
        if self.n(fim).starts_with("minut") {
            fim += 1;
        }
        Some((v, fim))
    }

    /// Uma hora do dia que começa em `i`, já sem o "às".
    fn hora(&self, i: usize) -> Option<Hora> {
        if let Some((minutos, fim)) = self.a.pontuais.iter().find_map(|(e, m)| {
            let (h, fim) = self.numero(self.casa(i, e)?)?;
            Some((h * 60 + m, fim))
        }) {
            return self.com_periodo(minutos, true, fim);
        }
        if let Some((marco, mut fim)) = self.maior(i, self.a.marcos.keys()) {
            let mut minutos = self.a.marcos[marco];
            if let Some((m, f)) = self
                .minutos(fim)
                .filter(|_| self.a.liga.contains(self.n(fim)))
            {
                minutos += m;
                fim = f;
            }
            return Some(Hora {
                minutos,
                periodo: None,
                certa: true,
                clara: true,
                fim,
            });
        }
        let n = self.n(i);
        if n.starts_with(|c: char| c.is_ascii_digit()) {
            return self.hora_escrita(n, i);
        }
        if self.a.artigos.contains(n) {
            return None;
        }
        let (h, fim) = self.numero(i)?;
        self.depois_da_hora(h, fim, false)
    }

    /// "8", "8:30", "8h", "8h30", "8pm", "8:30pm".
    fn hora_escrita(&self, n: &str, i: usize) -> Option<Hora> {
        let (n, periodo) = ["am", "pm"]
            .iter()
            .find_map(|p| n.strip_suffix(p).map(|x| (x, Some(p.to_string()))))
            .unwrap_or((n, None));
        let n = n.strip_suffix("min").unwrap_or(n);
        let (h, m) = n.split_once([':', 'h']).unwrap_or((n, ""));
        let com_h = n.contains('h');
        let h: i32 = h.parse().ok()?;
        if !m.is_empty() || periodo.is_some() {
            let m: i32 = if m.is_empty() { 0 } else { m.parse().ok()? };
            if m > 59 {
                return None;
            }
            let mut hora = self.com_periodo(h * 60 + m, true, i + 1)?;
            hora.periodo = periodo.or(hora.periodo);
            return Some(hora);
        }
        if n.contains(':') {
            return None;
        }
        self.depois_da_hora(h, i + 1, com_h)
    }

    fn depois_da_hora(&self, h: i32, fim: usize, com_h: bool) -> Option<Hora> {
        if h > 23 {
            return None;
        }
        let com_sufixo = self.sufixo(fim);
        let mut fim = com_sufixo.unwrap_or(fim);
        let mut minutos = h * 60;
        if let Some((m, f)) = self.minutos(fim) {
            minutos += m;
            fim = self.sufixo(f).unwrap_or(f);
        }
        self.com_periodo(minutos, com_h || com_sufixo.is_some(), fim)
    }

    fn com_periodo(&self, minutos: i32, clara: bool, fim: usize) -> Option<Hora> {
        if !(0..DIA).contains(&minutos) {
            return None;
        }
        let (periodo, fim) = match self.periodo(fim) {
            Some((p, f)) => (Some(p), f),
            None => (None, fim),
        };
        Some(Hora {
            minutos,
            certa: !(60..13 * 60).contains(&minutos),
            clara: clara || periodo.is_some(),
            periodo,
            fim,
        })
    }

    /// "Em **dez minutos**", "daqui a **uma hora e meia**": em minutos.
    fn duracao(&self, i: usize) -> Option<(i32, usize)> {
        let unidade = |j: usize| -> Option<i32> {
            let n = self.n(j);
            if !self.a.unidades.contains(n) || n.starts_with("se") {
                return None;
            }
            Some(if n.starts_with('h') { 60 } else { 1 })
        };
        let sem_artigo = |j: usize| j + usize::from(self.a.artigos.contains(self.n(j)));
        let meia_em = |j: usize| -> Option<usize> {
            let j = sem_artigo(j + usize::from(self.a.liga.contains(self.n(j))));
            self.a.meia.contains(self.n(j)).then_some(j + 1)
        };
        // "Meia hora", "half an hour".
        if self.a.meia.contains(self.n(i)) {
            let j = sem_artigo(i + 1);
            return (unidade(j)? == 60).then_some((30, j + 1));
        }
        let (v, mut fim) = match self.n(i) {
            n if n.len() > 2 && n.chars().all(|c| c.is_ascii_digit()) => {
                (n.parse().ok().filter(|v| *v <= 999)?, i + 1)
            }
            _ => self.numero(i)?,
        };
        // "Two **and a half** hours".
        let mut meia = 0;
        if let Some(j) = meia_em(fim).filter(|&j| unidade(j) == Some(60)) {
            (meia, fim) = (30, j);
        }
        let u = unidade(fim)?;
        fim += 1;
        let mut total = v * u + meia;
        if u == 60 {
            if let Some(j) = meia_em(fim).filter(|_| self.a.liga.contains(self.n(fim))) {
                return Some((total + 30, j));
            }
            // "Uma hora e quinze minutos".
            if self.a.liga.contains(self.n(fim)) {
                if let Some((m, j)) = self.numero(fim + 1) {
                    if unidade(j) == Some(1) {
                        total += m;
                        fim = j + 1;
                    }
                }
            }
        }
        Some((total, fim))
    }

    fn usar(&mut self, de: usize, ate: usize) {
        for p in &mut self.p[de..ate] {
            p.usada = true;
        }
    }

    /// Onde começa e termina um dia ("hoje", "depois de amanhã").
    fn um_dia(&self) -> Option<(usize, usize, u32, Option<String>)> {
        // "Por la mañana" e "de la mañana" não são amanhã.
        let mut de_periodo = vec![false; self.p.len()];
        for i in 0..self.p.len() {
            if let Some((_, fim)) = self.periodo(i) {
                de_periodo[i..fim].fill(true);
            }
        }
        (0..self.p.len()).find_map(|i| {
            let (e, fim) = self.maior(i, self.a.dias.keys())?;
            // "Abre a agenda **de amanhã**" não marca nada.
            let do_nome = i > 0 && matches!(self.n(i - 1), "de" | "do" | "da" | "del" | "of");
            if do_nome || de_periodo[i] {
                return None;
            }
            let (frente, periodo) = &self.a.dias[e];
            let periodo = (!periodo.is_empty()).then(|| periodo.clone());
            Some((i, fim, *frente, periodo))
        })
    }

    /// O dia da semana **encostado** na hora: em "abre a segunda aba às oito",
    /// segunda não é um dia.
    fn dia_da_semana_ao_lado(&mut self) -> Option<u8> {
        let usada = |s: &Self, i: usize| s.p.get(i).is_some_and(|p| p.usada);
        for i in 0..self.p.len() {
            let Some(d) = regras::dia_da_semana(self.n(i)) else {
                continue;
            };
            let mut fim = i + 1;
            while regras::acompanha_o_dia(self.n(fim)) {
                fim += 1;
            }
            let mut de = i;
            while de > 0 && self.a.antes_do_dia.contains(self.n(de - 1)) {
                de -= 1;
            }
            if usada(self, fim) || (de > 0 && usada(self, de - 1)) {
                self.usar(de, fim);
                return Some(d);
            }
        }
        None
    }

    /// O período encostado no que já foi lido.
    fn periodo_ao_lado(&mut self, periodo: &mut Option<String>) {
        for i in 0..self.p.len() {
            let Some((p, fim)) = self.periodo(i) else {
                continue;
            };
            let antes = i > 0 && self.p[i - 1].usada;
            if antes || self.p.get(fim).is_some_and(|p| p.usada) {
                self.usar(i, fim);
                periodo.get_or_insert(p);
            }
        }
    }

    /// O que sobrou, com a pontuação e os hífens de antes.
    fn resto(&self) -> String {
        let mut livres: Vec<&Palavra> = self.p.iter().filter(|p| !p.usada).collect();
        let sobra = |p: &Palavra| p.n.is_empty() || self.a.sobras.contains(&p.n);
        while livres.first().is_some_and(|p| sobra(p)) {
            livres.remove(0);
        }
        while livres.last().is_some_and(|p| sobra(p)) {
            livres.pop();
        }
        let mut saida = String::new();
        let mut de = None;
        for p in livres {
            if let Some(de) = de {
                saida.push(if de == p.de { '-' } else { ' ' });
            }
            saida.push_str(&p.texto);
            de = Some(p.de);
        }
        saida
            .trim_matches(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | ';' | ':'))
            .to_string()
    }
}

/// A hora em 24 h, pelo período. O segundo valor: ainda há duas leituras
/// ("às oito" pode ser 8:00 ou 20:00).
fn em_24h(h: &Hora, periodo: Option<&str>) -> (i32, bool) {
    let m = h.minutos;
    let doze = (12 * 60..13 * 60).contains(&m);
    match periodo {
        _ if h.certa => (m, false),
        Some("am") => (if doze { m - 12 * 60 } else { m }, false),
        Some("pm") => (if doze { m } else { m + 12 * 60 }, false),
        // "Doze da noite" é meia-noite, e "uma da noite", madrugada.
        Some(_) if doze => (m - 12 * 60, false),
        Some(_) => (if m < 5 * 60 { m } else { m + 12 * 60 }, false),
        None => (m, true),
    }
}

/// `AAAAMMDD` mais alguns dias.
pub(super) fn somar_dias(dia: u32, quantos: u32) -> u32 {
    let (mut a, mut m, mut d) = (dia / 10_000, dia / 100 % 100, dia % 100);
    for _ in 0..quantos {
        let bissexto = (a % 4 == 0 && a % 100 != 0) || a % 400 == 0;
        let no_mes = match m {
            2 if bissexto => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        d += 1;
        if d > no_mes {
            (d, m) = (1, m + 1);
        }
        if m > 12 {
            (m, a) = (1, a + 1);
        }
    }
    a * 10_000 + m * 100 + d
}

/// Separa o dia e a hora do resto. `None` quando a frase não pede para depois,
/// ou quando não deu para ler: aí valem as regras de sempre.
pub fn separar(frase: &str, (hoje, semana, agora): Agora) -> Option<Leitura> {
    let n = normalizar(frase);
    if regras::se_repete(&n) {
        return None;
    }
    let mut f = Frase::nova(frase);
    // "Escreve reunião amanhã às oito": a hora é do texto.
    if f.a.escrita.contains(f.n(0)) {
        return None;
    }
    let agora = agora as i32;
    let pronto = |f: &Frase, frente: u32, minutos: i32| {
        let resto = f.resto();
        (!resto.is_empty()).then(|| {
            Leitura::Quando(Depois {
                resto,
                dia: somar_dias(hoje, frente),
                hora: format!("{:02}:{:02}", minutos / 60, minutos % 60),
            })
        })
    };

    // "Em dez minutos", "daqui a meia hora".
    let espera = (0..f.p.len()).find_map(|i| {
        let (_, fim) = f.maior(i, f.a.espera.iter())?;
        let (minutos, fim) = f.duracao(fim)?;
        Some((i, fim, minutos))
    });
    if let Some((de, ate, minutos)) = espera {
        f.usar(de, ate);
        let total = agora + minutos;
        return pronto(&f, (total / DIA) as u32, total % DIA);
    }

    let dia = f.um_dia();
    let achada = (0..f.p.len()).find_map(|i| {
        // O "às" com acento é sempre de hora; sem ele ("fecha as duas"), só com
        // um dia na frase ou algo que diga que é uma hora.
        let com_acento = f.a.antes.iter().find_map(|e| {
            let fim = i + e.split(' ').count();
            let falado = f.p.get(i..fim)?;
            (!falado.iter().any(|p| p.usada)
                && e.split(' ')
                    .zip(falado)
                    .all(|(e, p)| p.texto.to_lowercase() == e))
            .then_some(fim)
        });
        if let Some(h) = com_acento.and_then(|fim| f.hora(fim)) {
            return Some((i, h));
        }
        let sem_acento = f.a.antes.iter().find_map(|e| f.casa(i, &normalizar(e)));
        if let Some(h) = sem_acento.and_then(|fim| f.hora(fim)) {
            if dia.is_some() || h.clara {
                return Some((i, h));
            }
        }
        // "Ao meio-dia", "meia-noite e onze", "half past eight".
        let j = i + usize::from(f.a.antes_do_marco.contains(f.n(i)));
        let sozinha = f.maior(j, f.a.marcos.keys()).is_some()
            || f.a.pontuais.iter().any(|(e, _)| f.casa(j, e).is_some());
        // "Hoje 8 horas", "tomorrow 8 pm".
        let depois_do_dia = dia.as_ref().is_some_and(|(_, fim, ..)| *fim == i);
        if sozinha {
            return f.hora(j).map(|h| (i, h));
        }
        depois_do_dia.then(|| f.hora(i)).flatten().map(|h| (i, h))
    });
    let (de, hora) = achada?;
    f.usar(de, hora.fim);
    let mut periodo = hora.periodo.clone();
    let mut frente = None;
    if let Some((de, ate, dias, dele)) = dia {
        f.usar(de, ate);
        frente = Some(dias);
        periodo = periodo.or(dele);
    }
    // "Hoje **à noite** às onze", "sexta **de manhã** às oito".
    f.periodo_ao_lado(&mut periodo);
    let mut da_semana = None;
    if frente.is_none() {
        da_semana = f.dia_da_semana_ao_lado();
        f.periodo_ao_lado(&mut periodo);
    }

    let (mut minutos, duvida) = em_24h(&hora, periodo.as_deref());
    // Hoje, "às oito" é a próxima vez que o relógio marcar oito.
    let mais_tarde = duvida && minutos < 12 * 60 && minutos <= agora && minutos + 12 * 60 > agora;
    let frente = match (frente, da_semana) {
        (Some(0), _) => {
            if mais_tarde {
                minutos += 12 * 60;
            }
            if minutos >= agora {
                0
            } else if minutos < 60 {
                // "Hoje à meia-noite" é a que ainda vai chegar.
                1
            } else {
                return Some(Leitura::JaPassou);
            }
        }
        (Some(dias), _) => dias,
        (None, Some(d)) => match (d + 7 - semana) % 7 {
            0 if minutos <= agora => 7,
            faltam => faltam as u32,
        },
        (None, None) => {
            if mais_tarde {
                minutos += 12 * 60;
            }
            u32::from(minutos <= agora)
        }
    };
    pronto(&f, frente, minutos)
}

#[cfg(test)]
mod tests {
    use super::super::idioma::{self, Idioma};
    use super::*;

    /// Sexta, 25/12/2026, 10:00.
    const SEXTA: Agora = (20_261_225, 4, 600);

    fn le(frase: &str, agora: Agora) -> String {
        match separar(frase, agora) {
            None => "-".into(),
            Some(Leitura::JaPassou) => "passou".into(),
            Some(Leitura::Quando(d)) => format!("{} {} | {}", d.dia % 10_000, d.hora, d.resto),
        }
    }

    fn confere(casos: &[(&str, &str)]) {
        for (frase, certo) in casos {
            assert_eq!(le(frase, SEXTA), *certo, "{frase}");
        }
    }

    #[test]
    fn portugues() {
        confere(&[
            ("Amanhã às oito abre o Chrome", "1226 08:00 | abre o Chrome"),
            (
                "amanhã às 8 da noite abre o chrome",
                "1226 20:00 | abre o chrome",
            ),
            ("abre o chrome amanhã às 8h30", "1226 08:30 | abre o chrome"),
            (
                "abre o chrome amanhã às oito e meia",
                "1226 08:30 | abre o chrome",
            ),
            ("amanha as 8:05 abre o chrome", "1226 08:05 | abre o chrome"),
            (
                "depois de amanhã às sete e quinze da manhã, abre o word",
                "1227 07:15 | abre o word",
            ),
            // Hoje, às oito já é da noite; às onze, ainda é da manhã.
            (
                "hoje às oito fecha o spotify",
                "1225 20:00 | fecha o spotify",
            ),
            ("às onze fecha o spotify", "1225 11:00 | fecha o spotify"),
            ("fecha o spotify às 22h", "1225 22:00 | fecha o spotify"),
            (
                "fecha o spotify às nove da manhã",
                "1226 09:00 | fecha o spotify",
            ),
            ("hoje às nove da manhã fecha o spotify", "passou"),
            (
                "reinicia o pc hoje à noite às onze",
                "1225 23:00 | reinicia o pc",
            ),
            (
                "às vinte e duas e trinta e cinco desliga o pc",
                "1225 22:35 | desliga o pc",
            ),
            (
                "hoje à meia-noite desliga o pc",
                "1226 00:00 | desliga o pc",
            ),
            (
                "ao meio-dia abre o guarda-chuva",
                "1225 12:00 | abre o guarda-chuva",
            ),
            (
                "desliga o computador daqui a dez minutos",
                "1225 10:10 | desliga o computador",
            ),
            ("em 90 minutos desliga o pc", "1225 11:30 | desliga o pc"),
            (
                "daqui a uma hora e meia fecha o word",
                "1225 11:30 | fecha o word",
            ),
            ("em meia hora fecha o word", "1225 10:30 | fecha o word"),
            (
                "daqui a 2 horas e 15 minutos fecha o word",
                "1225 12:15 | fecha o word",
            ),
            ("daqui a 20 horas fecha o word", "1226 06:00 | fecha o word"),
            // Um dia da semana, sem "toda".
            (
                "na segunda-feira às oito abre o outlook",
                "1228 08:00 | abre o outlook",
            ),
            (
                "sexta às oito da manhã abre o outlook",
                "101 08:00 | abre o outlook",
            ),
            (
                "abre o outlook às seis da tarde de sexta",
                "1225 18:00 | abre o outlook",
            ),
        ]);
        // Meia-noite e onze, dito à meia-noite e dez (e às dez da noite).
        let frase = "Hoje meia-noite e 11 feche o Google Chrome";
        assert_eq!(
            le(frase, (20_261_226, 5, 10)),
            "1226 00:11 | feche o Google Chrome"
        );
        assert_eq!(
            le(frase, (20_261_231, 3, 1320)),
            "101 00:11 | feche o Google Chrome"
        );
    }

    #[test]
    fn o_que_nao_e_para_depois() {
        for f in [
            "abre o chrome",
            "todo dia às oito abre o chrome",
            "às sextas às cinco fecha o teams",
            "de segunda a sexta às oito abre o outlook",
            "escreve reunião amanhã às oito",
            "digita reunião às três da tarde",
            "pesquisa jogo do brasil hoje às quatro",
            "fecha as duas",
            "abre a agenda de amanhã",
            "volta dois minutos",
            "coloca o brilho em 50",
            "amanhã abre o chrome",
            "amanhã às oito",
            "abre a segunda aba",
        ] {
            assert_eq!(le(f, SEXTA), "-", "{f}");
        }
        // A segunda aba, e não segunda-feira.
        assert_eq!(
            le("abre a segunda aba às oito", SEXTA),
            "1225 20:00 | abre a segunda aba"
        );
    }

    #[test]
    fn ingles() {
        idioma::usar(Idioma::En);
        confere(&[
            ("open chrome tomorrow at eight", "1226 08:00 | open chrome"),
            ("tomorrow at 8 pm open chrome", "1226 20:00 | open chrome"),
            (
                "tomorrow at 8:30 PM, open chrome",
                "1226 20:30 | open chrome",
            ),
            ("close spotify at 8 p.m.", "1225 20:00 | close spotify"),
            (
                "restart the pc tonight at eleven",
                "1225 23:00 | restart the pc",
            ),
            ("open youtube in half an hour", "1225 10:30 | open youtube"),
            ("in an hour and a half open word", "1225 11:30 | open word"),
            (
                "in two and a half hours open word",
                "1225 12:30 | open word",
            ),
            (
                "shut down the computer in ten minutes",
                "1225 10:10 | shut down the computer",
            ),
            ("at half past eight close word", "1225 20:30 | close word"),
            ("at noon open spotify", "1225 12:00 | open spotify"),
            ("at eight thirty close word", "1225 20:30 | close word"),
            (
                "on monday at nine am open outlook",
                "1228 09:00 | open outlook",
            ),
            (
                "tomorrow morning at seven open word",
                "1226 07:00 | open word",
            ),
            ("close word at eight o'clock", "1225 20:00 | close word"),
            ("every day at eight open word", "-"),
            ("look at a video", "-"),
            ("type see you at eight", "-"),
        ]);
    }

    #[test]
    fn espanhol() {
        idioma::usar(Idioma::Es);
        confere(&[
            ("mañana a las ocho abre chrome", "1226 08:00 | abre chrome"),
            (
                "mañana por la mañana a las ocho abre chrome",
                "1226 08:00 | abre chrome",
            ),
            (
                "a las ocho de la mañana abre chrome",
                "1226 08:00 | abre chrome",
            ),
            (
                "reinicia el pc esta noche a las once",
                "1225 23:00 | reinicia el pc",
            ),
            (
                "a las ocho y media de la noche cierra spotify",
                "1225 20:30 | cierra spotify",
            ),
            ("abre youtube en diez minutos", "1225 10:10 | abre youtube"),
            (
                "apaga el ordenador dentro de media hora",
                "1225 10:30 | apaga el ordenador",
            ),
            ("al mediodía abre spotify", "1225 12:00 | abre spotify"),
            (
                "el viernes por la mañana a las ocho abre word",
                "101 08:00 | abre word",
            ),
            ("a la una abre word", "1225 13:00 | abre word"),
            ("todos los días a las ocho abre word", "-"),
            ("escribe nos vemos a las ocho", "-"),
        ]);
    }

    #[test]
    fn marca_so_o_que_se_faz_sozinho() {
        let d = Depois {
            resto: "fecha o chrome".into(),
            dia: 20_261_226,
            hora: "00:11".into(),
        };
        let fechar = Acao::FecharPrograma {
            nome: "chrome".into(),
        };
        let marcada = d.marcar(vec![fechar.clone()]).unwrap();
        assert_eq!(
            marcada,
            [
                Acao::CriarAutomacao {
                    nome: "Fecha o chrome".into(),
                    hora: "00:11".into(),
                    dias: "2026-12-26".into(),
                },
                fechar
            ]
        );
        assert_eq!(
            d.marcar(vec![Acao::LerEClicar {
                alvo: "reunião".into()
            }]),
            None
        );
        let nao = vec![Acao::NaoConsigo { motivo: "x".into() }];
        assert_eq!(d.marcar(nao.clone()), Some(nao));
    }

    /// As frases que medem o modelo dizem, em `resto` e `quando`, o que deve
    /// ser separado; nas outras, nada é.
    #[test]
    fn separa_as_frases_da_medida() {
        for (i, arquivos) in [
            (Idioma::Pt, ["frases.jsonl", "frases-validacao.jsonl"]),
            (Idioma::En, ["frases-en.jsonl", "frases-en-validacao.jsonl"]),
            (Idioma::Es, ["frases-es.jsonl", "frases-es-validacao.jsonl"]),
        ] {
            idioma::usar(i);
            for arquivo in arquivos {
                let caminho = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../scripts/ia-voz")
                    .join(arquivo);
                for linha in std::fs::read_to_string(caminho).unwrap().lines() {
                    let v: serde_json::Value = serde_json::from_str(linha).unwrap();
                    let frase = v["f"].as_str().unwrap();
                    let certo = match v["resto"].as_str() {
                        Some(r) => format!("{} | {r}", v["quando"].as_str().unwrap()),
                        None => "-".into(),
                    };
                    let lido = if regras::financeiro(frase) {
                        "-".into()
                    } else {
                        le(frase, SEXTA)
                    };
                    assert_eq!(lido, certo, "{arquivo}: {frase}");
                }
            }
        }
    }

    #[test]
    fn vira_o_mes_e_o_ano() {
        assert_eq!(somar_dias(20_261_231, 1), 20_270_101);
        assert_eq!(somar_dias(20_280_228, 1), 20_280_229);
        assert_eq!(somar_dias(20_270_228, 2), 20_270_302);
        assert_eq!(somar_dias(20_270_430, 1), 20_270_501);
    }
}
