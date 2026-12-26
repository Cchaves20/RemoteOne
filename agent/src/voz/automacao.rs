//! "Todo dia às 18h, desliga o computador": uma automação montada pela voz.
//!
//! A IA só **propõe**. O agente troca cada ação do pedido pelo passo de
//! automação que faz a mesma coisa (ver `crate::automacao`), o app mostra o
//! resultado, e é a pessoa quem manda salvar na conta — pela mesma rota da tela
//! de automações, com as mesmas conferências do servidor. Nada aqui salva nem
//! executa.
//!
//! Só entra o que uma automação já sabe fazer: abrir e fechar programas, som,
//! brilho, atalhos, texto e energia. Pesquisar ou clicar numa página depende de
//! alguém olhando, e uma automação roda sozinha.

use serde::Serialize;

use super::acoes::{Acao, Atalho, ComandoEnergia};
use super::executar::{descrever, nome_para_fechar, procurar, Computador};
use super::idioma::{frase, t};
use super::regras::normalizar;
use crate::automacao::{Acao as Etapa, Passo};
use crate::input::InputAction;
use crate::protocol::PowerAction;

/// Quanto esperar um programa abrir antes do passo seguinte: o mesmo padrão
/// da tela de automações do app.
const DEPOIS_DE_ABRIR_MS: u32 = 1500;
/// O mesmo, depois de salvar o que estiver aberto.
const DEPOIS_DE_SALVAR_MS: u32 = 2000;

/// Uma automação pronta para salvar, com os nomes de campo que o servidor
/// espera (`AutomationIn`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proposta {
    pub name: String,
    pub steps: Vec<Passo>,
    /// "18:00", ou vazio: só roda quando a pessoa pedir.
    pub schedule_time: String,
    /// Segunda = 0. Vazio com horário = todos os dias.
    pub schedule_days: Vec<u8>,
    /// O dia ("2026-12-27") da que roda uma vez só. Vazio = se repete.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub schedule_date: String,
    /// A frase que o app mostra. Vai no resultado, e não aqui dentro.
    #[serde(skip)]
    pub mensagem: String,
}

/// Monta a proposta. A primeira ação é [`Acao::CriarAutomacao`]; as outras, o
/// que ela deve fazer. O erro é a frase para a pessoa.
pub fn montar(acoes: &[Acao], pc: &mut dyn Computador) -> Result<Proposta, String> {
    let [Acao::CriarAutomacao { nome, hora, dias }, fazer @ ..] = acoes else {
        return Err(super::executar::aviso().into());
    };
    if fazer.is_empty() {
        return Err(t(
            "Diga também o que a automação deve fazer.",
            "Also say what the automation should do.",
            "Di también qué debe hacer la automatización.",
        )
        .into());
    }
    let schedule_time = if hora.trim().is_empty() {
        String::new()
    } else {
        ler_hora(hora).ok_or_else(|| {
            t(
                "Não entendi o horário da automação. Fale de novo.",
                "I didn't understand the time of the automation. Speak again.",
                "No entendí la hora de la automatización. Habla de nuevo.",
            )
            .to_string()
        })?
    };
    let schedule_date = if e_data(dias) {
        dias.clone()
    } else {
        String::new()
    };
    let dias = if schedule_date.is_empty() { dias } else { "" };
    let schedule_days = ler_dias(dias).ok_or_else(|| {
        t(
            "Não entendi os dias da automação. Fale de novo.",
            "I didn't understand the days of the automation. Speak again.",
            "No entendí los días de la automatización. Habla de nuevo.",
        )
        .to_string()
    })?;
    if schedule_time.is_empty() && !dias.trim().is_empty() {
        return Err(t(
            "Diga também a hora em que a automação deve rodar.",
            "Also say what time the automation should run.",
            "Di también a qué hora debe ejecutarse la automatización.",
        )
        .into());
    }
    let mut steps = Vec::new();
    for acao in fazer {
        steps.push(passo(acao, pc)?);
    }
    let name: String = nome.trim().chars().take(60).collect();
    let name = if name.is_empty() {
        t("Automação", "Automation", "Automatización").to_string()
    } else {
        name
    };
    let faz: Vec<String> = fazer.iter().map(descrever).collect();
    let faz = faz.join(", ");
    let mensagem = if schedule_date.is_empty() {
        let quando = quando(&schedule_time, &schedule_days);
        frase!(
            "Criar a automação \"{name}\"{quando}? Passos: {faz}.",
            "Create the automation \"{name}\"{quando}? Steps: {faz}.",
            "¿Crear la automatización \"{name}\"{quando}? Pasos: {faz}."
        )
    } else {
        let dia = nome_do_dia(&schedule_date, crate::agenda::agora_local());
        frase!(
            "Marcar para {dia}, às {schedule_time}, uma vez só? Passos: {faz}.",
            "Schedule for {dia} at {schedule_time}, just once? Steps: {faz}.",
            "¿Programar para {dia}, a las {schedule_time}, una sola vez? Pasos: {faz}."
        )
    };
    Ok(Proposta {
        name,
        steps,
        schedule_time,
        schedule_days,
        schedule_date,
        mensagem,
    })
}

/// "2026-12-27": no lugar dos dias, é a de uma vez só (ver `voz::depois`). O
/// modelo não consegue escrever isto: o esquema dele só aceita dias da semana.
pub fn e_data(dias: &str) -> bool {
    dias.len() == 10 && dias.split('-').count() == 3
}

/// "Hoje", "amanhã" ou "segunda, 28/12".
fn nome_do_dia(data: &str, agora: Option<(u32, u8, u16)>) -> String {
    let numero: u32 = data.replace('-', "").parse().unwrap_or_default();
    let faltam = agora.and_then(|(hoje, semana, _)| {
        (0..8)
            .find(|n| super::depois::somar_dias(hoje, *n) == numero)
            .map(|n| (n, (semana as u32 + n) % 7))
    });
    let (dia, mes) = (&data[8..], &data[5..7]);
    match faltam {
        Some((0, _)) => t("hoje", "today", "hoy").into(),
        Some((1, _)) => t("amanhã", "tomorrow", "mañana").into(),
        Some((_, semana)) => {
            let nome = nomes_dos_dias()[semana as usize];
            frase!(
                "{nome} ({dia}/{mes})",
                "{nome} ({mes}/{dia})",
                "{nome} ({dia}/{mes})"
            )
        }
        None => frase!("{dia}/{mes}", "{mes}/{dia}", "{dia}/{mes}"),
    }
}

/// O passo de automação que faz o mesmo que a ação falada.
fn passo(acao: &Acao, pc: &mut dyn Computador) -> Result<Passo, String> {
    let (etapa, wait_ms) = match acao {
        Acao::AbrirPrograma { nome } => {
            let lista = pc.instalados();
            let app = procurar(nome, &lista).ok_or_else(|| {
                frase!(
                    "Não achei o programa {nome} para pôr na automação.",
                    "I couldn't find the program {nome} to put in the automation.",
                    "No encontré el programa {nome} para ponerlo en la automatización."
                )
            })?;
            (
                Etapa::Launch {
                    id: app.id.clone(),
                    zone: None,
                },
                Some(DEPOIS_DE_ABRIR_MS),
            )
        }
        Acao::FecharPrograma { nome } if quer_dizer_tudo(nome) => (Etapa::CloseAll, None),
        Acao::FecharPrograma { nome } => (
            Etapa::Close {
                name: nome_para_fechar(nome, pc),
            },
            None,
        ),
        Acao::Midia { comando } => (
            Etapa::Media {
                action: comando.tecla(),
            },
            None,
        ),
        Acao::Volume { comando } => (
            Etapa::Media {
                action: comando.tecla(),
            },
            None,
        ),
        Acao::Brilho { comando, valor } => {
            let (level, delta) = comando.ajuste(*valor);
            (Etapa::Brightness { level, delta }, None)
        }
        Acao::Digitar { texto } => (
            Etapa::Input {
                action: InputAction::KeyText {
                    text: texto.clone(),
                },
            },
            None,
        ),
        // Sozinha, a automação não tem uma janela "da frente" que faça
        // sentido salvar: salva o que estiver aberto nos editores.
        Acao::Atalho {
            nome: Atalho::Salvar,
        } => (Etapa::SaveAll, Some(DEPOIS_DE_SALVAR_MS)),
        Acao::Atalho { nome } => (
            Etapa::Input {
                action: nome.teclas(),
            },
            None,
        ),
        Acao::Energia { comando } => (
            Etapa::Power {
                action: match comando {
                    ComandoEnergia::Desligar => PowerAction::Shutdown,
                    ComandoEnergia::Reiniciar => PowerAction::Restart,
                    ComandoEnergia::Suspender => PowerAction::Suspend,
                },
            },
            None,
        ),
        _ => return Err(t(
            "Uma automação ainda não consegue fazer isso. Ela abre e fecha programas, mexe no \
                 som e no brilho, aperta atalhos, escreve e desliga o computador.",
            "An automation can't do that yet. It opens and closes programs, changes sound and \
                 brightness, presses shortcuts, types and shuts down the computer.",
            "Una automatización todavía no puede hacer eso. Abre y cierra programas, cambia el \
                 sonido y el brillo, pulsa atajos, escribe y apaga el equipo.",
        )
        .into()),
    };
    Ok(Passo {
        acao: etapa,
        wait_ms,
    })
}

/// "Fecha tudo", "fecha todos os programas".
fn quer_dizer_tudo(nome: &str) -> bool {
    let n = normalizar(nome);
    let primeira = n.split(' ').next().unwrap_or_default();
    matches!(
        primeira,
        "tudo" | "todos" | "todas" | "all" | "everything" | "todo"
    )
}

/// "18:00", "8:5", "18h30", "18h", "18" → "18:00".
fn ler_hora(texto: &str) -> Option<String> {
    let t = texto.trim().to_lowercase().replace('h', ":");
    let (hora, minuto) = t.split_once(':').unwrap_or((&t, ""));
    let numero = |s: &str| -> Option<u32> {
        let s = s.trim();
        if s.is_empty() {
            Some(0)
        } else {
            s.parse().ok()
        }
    };
    let hora = hora.trim().parse::<u32>().ok()?;
    let minuto = numero(minuto)?;
    (hora <= 23 && minuto <= 59).then(|| format!("{hora:02}:{minuto:02}"))
}

/// Os dias, pelo que o modelo escreve ("todos", "uteis", "segunda,quarta") —
/// e pelos nomes nos outros idiomas, se ele escapar. Vazio = todos os dias.
fn ler_dias(texto: &str) -> Option<Vec<u8>> {
    let n = normalizar(&texto.replace('_', " "));
    let mut dias = Vec::new();
    for palavra in n.split(' ') {
        let destes: &[u8] = match palavra {
            "" | "e" | "y" | "and" | "de" | "a" | "feira" | "dias" | "days" => &[],
            "todos" | "all" | "every" | "todo" => return Some(Vec::new()),
            "uteis" | "util" | "weekdays" | "laborables" => &[0, 1, 2, 3, 4],
            "fim" | "semana" | "fin" => &[5, 6],
            "weekend" | "weekends" => &[5, 6],
            "segunda" | "monday" | "lunes" => &[0],
            "terca" | "tuesday" | "martes" => &[1],
            "quarta" | "wednesday" | "miercoles" => &[2],
            "quinta" | "thursday" | "jueves" => &[3],
            "sexta" | "friday" | "viernes" => &[4],
            "sabado" | "saturday" => &[5],
            "domingo" | "sunday" => &[6],
            _ => return None,
        };
        dias.extend_from_slice(destes);
    }
    dias.sort_unstable();
    dias.dedup();
    if dias.len() == 7 {
        dias.clear();
    }
    Some(dias)
}

fn nomes_dos_dias() -> [&'static str; 7] {
    t(
        [
            "segunda", "terça", "quarta", "quinta", "sexta", "sábado", "domingo",
        ],
        [
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
            "Sunday",
        ],
        [
            "lunes",
            "martes",
            "miércoles",
            "jueves",
            "viernes",
            "sábado",
            "domingo",
        ],
    )
}

/// " (todo dia às 18:00)", " (segunda e quarta às 08:00)" ou nada.
fn quando(hora: &str, dias: &[u8]) -> String {
    if hora.is_empty() {
        return String::new();
    }
    let nomes = nomes_dos_dias();
    let dias = match dias {
        [] => t("todo dia", "every day", "todos los días").to_string(),
        [0, 1, 2, 3, 4] => t(
            "de segunda a sexta",
            "Monday to Friday",
            "de lunes a viernes",
        )
        .to_string(),
        outros => outros
            .iter()
            .filter_map(|d| nomes.get(*d as usize))
            .copied()
            .collect::<Vec<_>>()
            .join(", "),
    };
    frase!(
        " ({dias}, {hora})",
        " ({dias}, {hora})",
        " ({dias}, {hora})"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horas() {
        for (t, certo) in [
            ("18:00", "18:00"),
            ("8:5", "08:05"),
            ("18h", "18:00"),
            ("18h30", "18:30"),
            ("7", "07:00"),
        ] {
            assert_eq!(ler_hora(t).as_deref(), Some(certo), "{t}");
        }
        for t in ["25:00", "18:70", "seis", "-1:00"] {
            assert_eq!(ler_hora(t), None, "{t}");
        }
    }

    #[test]
    fn dias_da_semana() {
        assert_eq!(ler_dias("todos"), Some(vec![]));
        assert_eq!(ler_dias(""), Some(vec![]));
        assert_eq!(ler_dias("uteis"), Some(vec![0, 1, 2, 3, 4]));
        assert_eq!(ler_dias("fim_de_semana"), Some(vec![5, 6]));
        assert_eq!(ler_dias("segunda,quarta"), Some(vec![0, 2]));
        assert_eq!(ler_dias("Terça-feira e sábado"), Some(vec![1, 5]));
        assert_eq!(ler_dias("monday,friday"), Some(vec![0, 4]));
        assert_eq!(ler_dias("dia 15"), None);
    }
}
