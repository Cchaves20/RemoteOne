//! A agenda das automações: o que roda sozinho, e quando.
//!
//! O agendamento só tem sentido se funcionar **sem o celular por perto**. Por
//! isso a agenda vive aqui, no computador: o servidor a entrega uma vez (ao
//! conectar e a cada mudança) e o disparo não depende de mais ninguém — nem do
//! telefone ligado, nem do servidor de pé às dezoito horas.
//!
//! ## A decisão é uma função pura
//!
//! Ler o relógio e decidir são coisas separadas de propósito. `avaliar` recebe
//! "que dia é, que dia da semana é, que minuto do dia é" e devolve o que fazer;
//! quem lê o relógio é uma função de dez linhas, específica de plataforma. Sem
//! essa separação, testar "o que acontece às 17:55" exigiria esperar até as
//! 17:55.
//!
//! ## Uma vez só
//!
//! "Amanhã às oito abre o Chrome" tem um **dia**, e não dias da semana. Depois
//! de rodar (ou de a pessoa cancelar, ou de a hora se perder com a máquina
//! desligada), o agente manda um [`Recibo`] ao servidor, que a tira da conta.
//! O recibo fica em disco até a agenda chegar sem ela: a automação pode ser
//! justamente desligar o computador, e sem isso ela voltaria na próxima subida
//! como se nunca tivesse rodado.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::automacao::Passo;

/// Quanto tempo antes o computador avisa que uma automação vai rodar.
///
/// Cinco minutos é o que dá para salvar o que estava aberto e decidir. Menos
/// não dá tempo de reagir; mais e o aviso vira ruído, porque a pessoa esquece
/// que ele está lá.
pub const AVISO_MINUTOS: i32 = 5;

/// Atraso máximo com que uma automação ainda dispara.
///
/// Existe para o computador que estava desligado. Ligar a máquina às 19h e ver
/// o "fim de expediente" das 18h fechar tudo seria pior do que ele não ter
/// rodado: a pessoa acabou de sentar para trabalhar. Passou da hora com folga,
/// perdeu o dia.
pub const ATRASO_MAXIMO_MINUTOS: i32 = 2;

/// Uma automação agendada, como o servidor a entrega.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub nome: String,
    pub hora: u8,
    pub minuto: u8,
    /// Dias da semana em que roda, **segunda = 0**. Vazio = todos os dias.
    pub dias: Vec<u8>,
    /// O dia (`AAAAMMDD`) da que roda uma vez só. `None` = se repete.
    pub so_em: Option<u32>,
    pub passos: Vec<Passo>,
}

/// "2026-12-27T08:00" → (20261227, "08:00").
fn ler_once(texto: &str) -> Option<(u32, &str)> {
    let (data, hora) = texto.split_once('T')?;
    let mut partes = data.split('-');
    let mut numero = |digitos: usize| -> Option<u32> {
        let p = partes.next()?;
        (p.len() == digitos).then(|| p.parse().ok())?
    };
    let (ano, mes, dia) = (numero(4)?, numero(2)?, numero(2)?);
    ((1..=12).contains(&mes) && (1..=31).contains(&dia))
        .then_some((ano * 10_000 + mes * 100 + dia, hora))
}

impl Item {
    /// Converte o que o servidor mandou. `None` quando o horário não é "HH:MM".
    ///
    /// Descartar o item malformado é melhor que aceitar com um horário
    /// inventado: uma automação que não aparece na lista é um problema
    /// visível, e uma que dispara às 00:00 por causa de um `parse` falho é um
    /// problema que ninguém liga à causa.
    pub fn do_protocolo(item: &crate::protocol::AgendaItem) -> Option<Self> {
        // A de uma vez só vem com o horário vazio e o dia e a hora em `once`:
        // assim um agente que não conhece `once` a descarta, em vez de rodá-la
        // todo dia.
        let (so_em, hora_do_dia) = if item.once.is_empty() {
            (None, item.time.as_str())
        } else {
            let (dia, hora) = ler_once(&item.once)?;
            (Some(dia), hora)
        };
        let (h, m) = hora_do_dia.split_once(':')?;
        let hora: u8 = h.parse().ok()?;
        let minuto: u8 = m.parse().ok()?;
        if hora > 23 || minuto > 59 {
            return None;
        }
        Some(Self {
            id: item.id.clone(),
            nome: item.name.clone(),
            hora,
            minuto,
            dias: item.days.iter().copied().filter(|d| *d <= 6).collect(),
            so_em,
            passos: item.steps.clone(),
        })
    }

    fn minuto_do_dia(&self) -> i32 {
        self.hora as i32 * 60 + self.minuto as i32
    }

    fn roda_hoje(&self, dia: u32, semana: u8) -> bool {
        match self.so_em {
            Some(so_em) => so_em == dia,
            None => self.dias.is_empty() || self.dias.contains(&semana),
        }
    }

    /// O dia e a hora da única vez, como o servidor os escreveu.
    fn once(&self) -> Option<String> {
        self.so_em.map(|d| {
            format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}",
                d / 10_000,
                d / 100 % 100,
                d % 100,
                self.hora,
                self.minuto
            )
        })
    }
}

/// Como terminou uma automação de uma vez só.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fim {
    Done,
    Cancelled,
    /// O computador não estava ligado (ou acordado) na hora.
    Missed,
}

/// O que o servidor precisa saber de uma automação de uma vez só. O `once` vai
/// junto porque a pessoa pode tê-la remarcado enquanto o recibo esperava rede.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Recibo {
    pub id: String,
    pub once: String,
    pub result: Fim,
}

/// O que o agente deve fazer agora.
#[derive(Debug, Clone, PartialEq)]
pub enum Evento {
    /// Falta pouco: mostrar o aviso com a opção de cancelar.
    Avisar {
        id: String,
        nome: String,
        faltam: i32,
    },
    /// Chegou a hora.
    Disparar {
        id: String,
        nome: String,
        passos: Vec<Passo>,
    },
}

/// O que já aconteceu com uma automação **hoje**.
///
/// Por dia, e não desde sempre: o `dia` guardado é o que faz a automação voltar
/// a valer amanhã sem ninguém limpar nada. Sem ele, cancelar uma vez cancelaria
/// para sempre — e "hoje eu não quero" viraria "nunca mais".
#[derive(Debug, Clone, Default)]
struct Marca {
    dia: u32,
    avisado: bool,
    disparado: bool,
    cancelado: bool,
}

#[derive(Debug, Default)]
pub struct Agenda {
    itens: Vec<Item>,
    marcas: HashMap<String, Marca>,
    recibos: Vec<Recibo>,
    /// Onde os recibos ficam. `None` nos testes: só na memória.
    arquivo: Option<PathBuf>,
}

/// A agenda vista pelas duas partes que a usam.
///
/// Compartilhada porque ela **não pode viver dentro da conexão**. O laço de
/// rede morre e renasce a cada Wi-Fi que troca de rede e a cada suspensão do
/// notebook; uma agenda que morresse junto perderia as dezoito horas por causa
/// de um socket - exatamente o contrário do que este recurso promete.
pub type Compartilhada = std::sync::Arc<std::sync::Mutex<Agenda>>;

impl Agenda {
    /// Troca a agenda inteira pela que o servidor mandou.
    ///
    /// Inteira, e não incremental, porque é assim que ela chega — e porque
    /// lista inteira não dessincroniza. O que some leva a marca junto: uma
    /// automação apagada não pode deixar para trás um "já disparou hoje" que
    /// confundiria outra criada depois com o mesmo identificador.
    pub fn substituir(&mut self, itens: Vec<Item>) {
        let velhos = std::mem::take(&mut self.itens);
        self.marcas.retain(|id, _| {
            let quando = |lista: &[Item]| {
                lista
                    .iter()
                    .find(|i| &i.id == id)
                    .map(|i| (i.so_em, i.hora, i.minuto))
            };
            // Remarcada para outra hora, ela volta a valer hoje.
            quando(&itens).is_some() && quando(&itens) == quando(&velhos)
        });
        let antes = self.recibos.len();
        self.recibos.retain(|r| {
            itens
                .iter()
                .any(|i| i.id == r.id && i.once().as_deref() == Some(&r.once))
        });
        self.itens = itens;
        if self.recibos.len() != antes {
            self.guardar();
        }
    }

    /// Uma agenda que lembra, entre uma execução e outra, do que já rodou.
    pub fn com_arquivo(arquivo: PathBuf) -> Self {
        let recibos = std::fs::read_to_string(&arquivo)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self {
            recibos,
            arquivo: Some(arquivo),
            ..Self::default()
        }
    }

    /// O que falta o servidor saber.
    pub fn recibos(&self) -> &[Recibo] {
        &self.recibos
    }

    fn terminou(&mut self, id: &str, result: Fim) {
        let Some(once) = self.itens.iter().find(|i| i.id == id).and_then(Item::once) else {
            return;
        };
        if self.recibos.iter().any(|r| r.id == id && r.once == once) {
            return;
        }
        self.recibos.push(Recibo {
            id: id.to_string(),
            once,
            result,
        });
        self.guardar();
    }

    fn guardar(&self) {
        let Some(arquivo) = &self.arquivo else {
            return;
        };
        let texto = serde_json::to_string(&self.recibos).unwrap_or_default();
        if let Err(e) = std::fs::write(arquivo, texto) {
            eprintln!("Agenda: não guardei o que já rodou: {e}");
        }
    }

    pub fn itens(&self) -> &[Item] {
        &self.itens
    }

    /// Cancela **o disparo de hoje**. Amanhã ela volta a valer.
    pub fn cancelar(&mut self, id: &str, dia: u32) {
        let marca = self.marcas.entry(id.to_string()).or_default();
        if marca.dia != dia {
            *marca = Marca {
                dia,
                ..Default::default()
            };
        }
        marca.cancelado = true;
        // A de uma vez só não tem amanhã.
        self.terminou(id, Fim::Cancelled);
    }

    /// O que fazer agora. `semana` com segunda = 0.
    pub fn avaliar(&mut self, dia: u32, semana: u8, minuto_do_dia: u16) -> Vec<Evento> {
        let agora = minuto_do_dia as i32;
        let mut eventos = Vec::new();
        let mut terminadas = Vec::new();

        for item in &self.itens {
            if let Some(once) = item.once() {
                if self
                    .recibos
                    .iter()
                    .any(|r| r.id == item.id && r.once == once)
                {
                    continue;
                }
                if item.so_em < Some(dia) {
                    terminadas.push((item.id.clone(), Fim::Missed));
                    continue;
                }
            }
            let marca = self.marcas.entry(item.id.clone()).or_default();
            // Virou o dia: tudo o que foi avisado, disparado ou cancelado
            // pertence a ontem.
            if marca.dia != dia {
                *marca = Marca {
                    dia,
                    ..Default::default()
                };
            }
            if !item.roda_hoje(dia, semana) || marca.cancelado || marca.disparado {
                continue;
            }

            let faltam = item.minuto_do_dia() - agora;

            // Aviso primeiro: com o relógio batendo a cada poucos segundos, o
            // mesmo ciclo nunca avisa e dispara junto - são minutos diferentes.
            if faltam > 0 && faltam <= AVISO_MINUTOS && !marca.avisado {
                marca.avisado = true;
                eventos.push(Evento::Avisar {
                    id: item.id.clone(),
                    nome: item.nome.clone(),
                    faltam,
                });
                continue;
            }

            // `faltam` negativo é atraso. A folga cobre o relógio que só bate
            // de dez em dez segundos; além dela, o computador estava desligado
            // e o dia passou.
            if (-ATRASO_MAXIMO_MINUTOS..=0).contains(&faltam) {
                marca.disparado = true;
                terminadas.push((item.id.clone(), Fim::Done));
                eventos.push(Evento::Disparar {
                    id: item.id.clone(),
                    nome: item.nome.clone(),
                    passos: item.passos.clone(),
                });
            } else if faltam < -ATRASO_MAXIMO_MINUTOS {
                // Perdeu o dia. Marcar evita que ela dispare se alguém mexer no
                // relógio para trás.
                marca.disparado = true;
                terminadas.push((item.id.clone(), Fim::Missed));
            }
        }
        // Só as de uma vez só deixam recibo (ver `terminou`), e antes de os
        // passos rodarem: um deles pode desligar o computador.
        for (id, fim) in terminadas {
            self.terminou(&id, fim);
        }
        eventos
    }
}

/// O relógio local: `(dia, dia da semana com segunda = 0, minuto do dia)`.
///
/// **Local, e não UTC.** "18:00" é dezoito horas onde a máquina está; um agente
/// que decidisse em UTC fecharia tudo às 15h no Brasil.
///
/// O `dia` é `AAAAMMDD`: não serve para conta nenhuma, só para saber que virou
/// o dia — e para isso um número que muda à meia-noite basta.
#[cfg(windows)]
pub fn agora_local() -> Option<(u32, u8, u16)> {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        ano: u16,
        mes: u16,
        dia_da_semana: u16,
        dia: u16,
        hora: u16,
        minuto: u16,
        segundo: u16,
        milissegundos: u16,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(saida: *mut SystemTime);
    }

    let mut t = SystemTime::default();
    unsafe { GetLocalTime(&mut t) };
    // O Windows conta o domingo como 0; aqui a semana começa na segunda, que é
    // como o app apresenta os dias.
    let semana = ((t.dia_da_semana + 6) % 7) as u8;
    let dia = t.ano as u32 * 10_000 + t.mes as u32 * 100 + t.dia as u32;
    Some((dia, semana, t.hora * 60 + t.minuto))
}

/// No Mac (e no Linux), pelo `localtime_r` da biblioteca C, que já sabe o fuso
/// e o horário de verão do sistema.
///
/// O `struct tm` começa igual nos dois: nove inteiros, nesta ordem. Os campos
/// que vêm depois (`tm_gmtoff`, `tm_zone`) só precisam caber, e por isso o
/// espaço de sobra no fim.
#[cfg(unix)]
pub fn agora_local() -> Option<(u32, u8, u16)> {
    use std::os::raw::{c_int, c_long};

    #[repr(C)]
    struct Tm {
        segundo: c_int,
        minuto: c_int,
        hora: c_int,
        dia: c_int,
        mes: c_int,
        ano: c_int,
        dia_da_semana: c_int,
        dia_do_ano: c_int,
        horario_de_verao: c_int,
        _resto: [c_long; 4],
    }

    extern "C" {
        fn time(saida: *mut c_long) -> c_long;
        fn localtime_r(agora: *const c_long, saida: *mut Tm) -> *mut Tm;
    }

    let mut t: Tm = unsafe { std::mem::zeroed() };
    let agora = unsafe { time(std::ptr::null_mut()) };
    if unsafe { localtime_r(&agora, &mut t) }.is_null() {
        return None;
    }
    // O `struct tm` conta o ano desde 1900 e o mês a partir de zero.
    Some(do_relogio(
        (t.ano + 1900) as u32,
        (t.mes + 1) as u32,
        t.dia as u32,
        t.dia_da_semana as u16,
        t.hora as u16,
        t.minuto as u16,
    ))
}

#[cfg(not(any(windows, unix)))]
pub fn agora_local() -> Option<(u32, u8, u16)> {
    None
}

/// Monta a resposta de [`agora_local`] a partir do relógio do sistema, com o
/// domingo valendo 0 (como no Windows e no `struct tm`).
#[cfg_attr(windows, allow(dead_code))]
fn do_relogio(
    ano: u32,
    mes: u32,
    dia: u32,
    domingo_zero: u16,
    hora: u16,
    minuto: u16,
) -> (u32, u8, u16) {
    // A semana do app começa na segunda.
    let semana = ((domingo_zero + 6) % 7) as u8;
    (ano * 10_000 + mes * 100 + dia, semana, hora * 60 + minuto)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn o_relogio_do_sistema_vira_dia_semana_e_minuto() {
        // Sexta, 9 de outubro de 2026, 18:05. Domingo é 0 no sistema; no app a
        // semana começa na segunda, então sexta é 4.
        assert_eq!(
            do_relogio(2026, 10, 9, 5, 18, 5),
            (20261009, 4, 18 * 60 + 5)
        );
        // O domingo vai para o fim da semana.
        assert_eq!(do_relogio(2026, 10, 11, 0, 0, 0).1, 6);
    }

    #[cfg(unix)]
    #[test]
    fn fora_do_windows_o_relogio_existe() {
        // Sem isto as automações agendadas nunca disparavam no Mac.
        let (dia, semana, minuto) = agora_local().expect("relógio local");
        assert!(dia > 20_200_000);
        assert!(semana < 7);
        assert!(minuto < 24 * 60);
    }

    fn item(id: &str, hora: u8, minuto: u8, dias: Vec<u8>) -> Item {
        Item {
            id: id.into(),
            nome: format!("automação {id}"),
            hora,
            minuto,
            dias,
            so_em: None,
            passos: Vec::new(),
        }
    }

    fn agenda(itens: Vec<Item>) -> Agenda {
        let mut a = Agenda::default();
        a.substituir(itens);
        a
    }

    const SEG: u8 = 0;
    const SAB: u8 = 5;
    const HOJE: u32 = 20_260_812;

    #[test]
    fn avisa_cinco_minutos_antes_e_uma_vez_so() {
        let mut a = agenda(vec![item("x", 18, 0, vec![])]);
        // 17:54 — ainda não.
        assert!(a.avaliar(HOJE, SEG, 17 * 60 + 54).is_empty());
        // 17:55 — avisa.
        let eventos = a.avaliar(HOJE, SEG, 17 * 60 + 55);
        assert!(matches!(eventos[..], [Evento::Avisar { faltam: 5, .. }]));
        // 17:56 — o relógio bate de novo e **não** avisa outra vez. Sem isto o
        // aviso reapareceria a cada poucos segundos por cinco minutos.
        assert!(a.avaliar(HOJE, SEG, 17 * 60 + 56).is_empty());
    }

    #[test]
    fn dispara_na_hora() {
        let mut a = agenda(vec![item("x", 18, 0, vec![])]);
        a.avaliar(HOJE, SEG, 17 * 60 + 55);
        let eventos = a.avaliar(HOJE, SEG, 18 * 60);
        assert!(matches!(eventos[..], [Evento::Disparar { .. }]));
        // E não dispara duas vezes no mesmo dia.
        assert!(a.avaliar(HOJE, SEG, 18 * 60).is_empty());
    }

    #[test]
    fn cancelar_vale_so_para_hoje() {
        // O ponto do recurso: "hoje eu não quero" não pode virar "nunca mais".
        let mut a = agenda(vec![item("x", 18, 0, vec![])]);
        a.avaliar(HOJE, SEG, 17 * 60 + 55);
        a.cancelar("x", HOJE);
        assert!(a.avaliar(HOJE, SEG, 18 * 60).is_empty());

        // Amanhã, mesma hora: roda.
        let amanha = HOJE + 1;
        let eventos = a.avaliar(amanha, SEG + 1, 18 * 60);
        assert!(matches!(eventos[..], [Evento::Disparar { .. }]));
    }

    #[test]
    fn computador_que_estava_desligado_nao_dispara_no_dia_seguinte() {
        // Ligar a máquina às 19h e ver o "fim de expediente" das 18h fechar
        // tudo seria pior do que ele não ter rodado: a pessoa acabou de sentar.
        let mut a = agenda(vec![item("x", 18, 0, vec![])]);
        assert!(a.avaliar(HOJE, SEG, 19 * 60).is_empty());
        // E continua não disparando quando o relógio bate de novo.
        assert!(a.avaliar(HOJE, SEG, 19 * 60 + 1).is_empty());
    }

    #[test]
    fn a_folga_cobre_o_relogio_que_bate_devagar() {
        // O laço olha a agenda a cada poucos segundos, não a cada minuto: o
        // instante exato das 18:00 pode simplesmente não ser observado.
        let mut a = agenda(vec![item("x", 18, 0, vec![])]);
        let eventos = a.avaliar(HOJE, SEG, 18 * 60 + 1);
        assert!(matches!(eventos[..], [Evento::Disparar { .. }]));
    }

    #[test]
    fn respeita_os_dias_da_semana() {
        let mut a = agenda(vec![item("x", 18, 0, vec![0, 1, 2, 3, 4])]);
        assert!(a.avaliar(HOJE, SAB, 18 * 60).is_empty());
        assert!(!a.avaliar(HOJE, SEG, 18 * 60).is_empty());
    }

    #[test]
    fn lista_vazia_de_dias_significa_todos() {
        let mut a = agenda(vec![item("x", 18, 0, vec![])]);
        assert!(!a.avaliar(HOJE, SAB, 18 * 60).is_empty());
    }

    #[test]
    fn trocar_a_agenda_esquece_quem_saiu() {
        // Uma automação apagada não pode deixar para trás um "já disparou hoje"
        // que confundiria outra criada depois com o mesmo identificador.
        let mut a = agenda(vec![item("x", 18, 0, vec![])]);
        a.avaliar(HOJE, SEG, 18 * 60);
        a.substituir(vec![item("y", 9, 0, vec![])]);
        assert_eq!(a.marcas.len(), 0);

        a.substituir(vec![item("x", 18, 0, vec![])]);
        let eventos = a.avaliar(HOJE, SEG, 18 * 60);
        assert!(matches!(eventos[..], [Evento::Disparar { .. }]));
    }

    #[test]
    fn horario_malformado_e_descartado() {
        // Aceitar com um horário inventado seria pior: uma automação que não
        // aparece na lista é um problema visível; uma que dispara às 00:00 por
        // causa de um `parse` falho é um problema que ninguém liga à causa.
        let bruto = |t: &str| crate::protocol::AgendaItem {
            id: "x".into(),
            name: "n".into(),
            time: t.into(),
            once: String::new(),
            days: vec![],
            steps: vec![],
        };
        assert!(Item::do_protocolo(&bruto("18:00")).is_some());
        assert!(Item::do_protocolo(&bruto("25:00")).is_none());
        assert!(Item::do_protocolo(&bruto("18h00")).is_none());
        assert!(Item::do_protocolo(&bruto("")).is_none());
        // Dia fora da semana some, e o resto do item continua valendo.
        let com_dia_ruim = crate::protocol::AgendaItem {
            days: vec![0, 9, 3],
            ..bruto("07:30")
        };
        assert_eq!(Item::do_protocolo(&com_dia_ruim).unwrap().dias, vec![0, 3]);
    }

    fn unica(id: &str, dia: u32, hora: u8, minuto: u8) -> Item {
        Item {
            so_em: Some(dia),
            ..item(id, hora, minuto, vec![])
        }
    }

    fn fins(a: &Agenda) -> Vec<(&str, &str, Fim)> {
        a.recibos()
            .iter()
            .map(|r| (r.id.as_str(), r.once.as_str(), r.result))
            .collect()
    }

    #[test]
    fn uma_vez_so_roda_no_dia_e_deixa_recibo() {
        let mut a = agenda(vec![unica("x", HOJE + 1, 8, 0)]);
        assert!(a.avaliar(HOJE, SEG, 8 * 60).is_empty());
        assert!(a.recibos().is_empty());
        let eventos = a.avaliar(HOJE + 1, SEG + 1, 8 * 60);
        assert!(matches!(eventos[..], [Evento::Disparar { .. }]));
        assert_eq!(fins(&a), [("x", "2026-08-13T08:00", Fim::Done)]);
        // Nem de novo hoje, nem amanhã, mesmo que o servidor ainda a mande.
        a.substituir(vec![unica("x", HOJE + 1, 8, 0)]);
        assert!(a.avaliar(HOJE + 1, SEG + 1, 8 * 60 + 1).is_empty());
        assert!(a.avaliar(HOJE + 2, SEG + 2, 8 * 60).is_empty());
        assert_eq!(a.recibos().len(), 1);
        // O servidor a tirou: o recibo não serve mais.
        a.substituir(vec![]);
        assert!(a.recibos().is_empty());
    }

    #[test]
    fn uma_vez_so_perdida_ou_cancelada() {
        // Ligou às 9h: a das 8h se perdeu, e não roda atrasada.
        let mut a = agenda(vec![
            unica("x", HOJE, 8, 0),
            unica("ontem", HOJE - 1, 20, 0),
        ]);
        assert!(a.avaliar(HOJE, SEG, 9 * 60).is_empty());
        assert_eq!(
            fins(&a),
            [
                ("x", "2026-08-12T08:00", Fim::Missed),
                ("ontem", "2026-08-11T20:00", Fim::Missed)
            ]
        );
        let mut a = agenda(vec![unica("x", HOJE, 8, 0)]);
        assert_eq!(a.avaliar(HOJE, SEG, 7 * 60 + 58).len(), 1);
        a.cancelar("x", HOJE);
        assert!(a.avaliar(HOJE, SEG, 8 * 60).is_empty());
        assert_eq!(fins(&a), [("x", "2026-08-12T08:00", Fim::Cancelled)]);
        // A que se repete não deixa recibo.
        let mut a = agenda(vec![item("y", 8, 0, vec![])]);
        a.avaliar(HOJE, SEG, 8 * 60);
        a.cancelar("y", HOJE);
        assert!(a.recibos().is_empty());
    }

    #[test]
    fn remarcada_volta_a_valer_no_mesmo_dia() {
        let mut a = agenda(vec![unica("x", HOJE, 8, 0)]);
        a.avaliar(HOJE, SEG, 9 * 60);
        a.substituir(vec![unica("x", HOJE, 20, 0)]);
        assert!(a.recibos().is_empty());
        let eventos = a.avaliar(HOJE, SEG, 20 * 60);
        assert!(matches!(eventos[..], [Evento::Disparar { .. }]));
    }

    #[test]
    fn o_recibo_sobrevive_ao_computador_desligar() {
        let arquivo =
            std::env::temp_dir().join(format!("deskside-agenda-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&arquivo);
        let mut a = Agenda::com_arquivo(arquivo.clone());
        a.substituir(vec![unica("x", HOJE, 23, 0)]);
        assert_eq!(a.avaliar(HOJE, SEG, 23 * 60).len(), 1);

        let mut b = Agenda::com_arquivo(arquivo.clone());
        assert_eq!(fins(&b), [("x", "2026-08-12T23:00", Fim::Done)]);
        b.substituir(vec![unica("x", HOJE, 23, 0)]);
        // Ligou dentro da folga: não desliga de novo.
        assert!(b.avaliar(HOJE, SEG, 23 * 60 + 1).is_empty());
        b.substituir(vec![]);
        assert!(Agenda::com_arquivo(arquivo.clone()).recibos().is_empty());
        let _ = std::fs::remove_file(&arquivo);
    }

    #[test]
    fn once_malformado_e_descartado() {
        let bruto = |once: &str| crate::protocol::AgendaItem {
            id: "x".into(),
            name: "n".into(),
            time: String::new(),
            once: once.into(),
            days: vec![],
            steps: vec![],
        };
        let i = Item::do_protocolo(&bruto("2026-12-27T08:05")).unwrap();
        assert_eq!((i.so_em, i.hora, i.minuto), (Some(20_261_227), 8, 5));
        assert_eq!(i.once().as_deref(), Some("2026-12-27T08:05"));
        for ruim in [
            "2026-12-27",
            "27-12-2026T08:00",
            "2026-13-01T08:00",
            "2026-12-27T25:00",
        ] {
            assert!(Item::do_protocolo(&bruto(ruim)).is_none(), "{ruim}");
        }
    }

    #[test]
    fn agenda_vazia_nao_faz_nada() {
        let mut a = Agenda::default();
        assert!(a.avaliar(HOJE, SEG, 18 * 60).is_empty());
    }
}
