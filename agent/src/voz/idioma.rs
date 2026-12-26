//! O idioma de um pedido de voz: português, inglês ou espanhol.
//!
//! Quem diz é o app, em cada mensagem (o idioma em que ele está). Um pedido é
//! atendido inteiro numa thread só, e por isso o idioma fica guardado por
//! thread: [`usar`] no começo do atendimento, e daí em diante as frases, as
//! regras e as instruções do modelo saem naquele idioma sem passar de função
//! em função.

use std::cell::Cell;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Idioma {
    /// O de sempre: é o que vale para um app que não diz o idioma.
    #[default]
    Pt,
    En,
    Es,
}

/// Os que a IA entende, com o código que o app usa.
pub const TODOS: [(Idioma, &str); 3] = [(Idioma::Pt, "pt"), (Idioma::En, "en"), (Idioma::Es, "es")];

impl Idioma {
    /// Pelo código do app. Um código desconhecido vale português.
    pub fn do_codigo(codigo: &str) -> Idioma {
        TODOS
            .iter()
            .find(|(_, c)| *c == codigo)
            .map(|(i, _)| *i)
            .unwrap_or_default()
    }

    pub fn codigo(self) -> &'static str {
        TODOS
            .iter()
            .find(|(i, _)| *i == self)
            .map_or("pt", |(_, c)| c)
    }
}

thread_local! {
    static ATUAL: Cell<Idioma> = const { Cell::new(Idioma::Pt) };
}

/// O idioma do pedido que esta thread está atendendo.
pub fn atual() -> Idioma {
    ATUAL.with(Cell::get)
}

pub fn usar(idioma: Idioma) {
    ATUAL.with(|a| a.set(idioma));
}

/// O texto no idioma do pedido.
pub fn t<T>(pt: T, en: T, es: T) -> T {
    match atual() {
        Idioma::Pt => pt,
        Idioma::En => en,
        Idioma::Es => es,
    }
}

/// Como o [`t`], para frases com valores: `frase!("{n} GB", "{n} GB", "{n} GB")`.
macro_rules! frase {
    ($pt:literal, $en:literal, $es:literal $(,)?) => {
        match $crate::voz::idioma::atual() {
            $crate::voz::idioma::Idioma::Pt => format!($pt),
            $crate::voz::idioma::Idioma::En => format!($en),
            $crate::voz::idioma::Idioma::Es => format!($es),
        }
    };
}
pub(crate) use frase;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cada_thread_tem_o_seu() {
        usar(Idioma::do_codigo("en"));
        let n = 3;
        assert_eq!(frase!("{n} itens", "{n} items", "{n} elementos"), "3 items");
        let outra = std::thread::spawn(|| t("oi", "hi", "hola")).join().unwrap();
        assert_eq!(outra, "oi");
        usar(Idioma::do_codigo("klingon"));
        assert_eq!(atual(), Idioma::Pt);
    }

    #[test]
    fn codigos_ida_e_volta() {
        for (i, c) in TODOS {
            assert_eq!(Idioma::do_codigo(c), i);
            assert_eq!(i.codigo(), c);
        }
    }
}
