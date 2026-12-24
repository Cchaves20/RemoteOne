//! Em qual tecla do teclado do Mac fica cada letra, para os atalhos.
//!
//! Um atalho aperta uma **tecla**, e qual delas dá "v" depende do teclado
//! escolhido nos Ajustes. Quem sabe é o serviço de texto do macOS, que só
//! aceita ser chamado na thread principal: num programa com janela, chamá-lo
//! de outra derruba o processo inteiro. O `enigo` o chama de onde estiver, e
//! foi assim que "escreve oi tudo bem" (⌘V) fechou o agente num MacBook.
//!
//! Por isso a pergunta vai pela fila da thread principal, e o `enigo` recebe a
//! tecla já resolvida.

use std::collections::HashMap;
use std::ffi::c_void;
use std::time::Duration;

/// Quanto esperar a thread principal. Sem janela (pelo Terminal) não há quem
/// responda, e vale o teclado americano.
const PRAZO: Duration = Duration::from_millis(500);

// O serviço de texto (TIS) e a tradução de tecla em letra.
#[link(name = "Carbon", kind = "framework")]
extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: *const c_void;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *const c_void;
    fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> *const c_void;
    fn TISGetInputSourceProperty(fonte: *const c_void, qual: *const c_void) -> *const c_void;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        teclado: *const u8,
        tecla: u16,
        acao: u16,
        modificadores: u32,
        tipo: u32,
        opcoes: u32,
        mortas: *mut u32,
        maximo: usize,
        quantos: *mut usize,
        saida: *mut u16,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDataGetBytePtr(dado: *const c_void) -> *const u8;
    fn CFRelease(objeto: *const c_void);
}

/// `kUCKeyActionDisplay` e `kUCKeyTranslateNoDeadKeysMask`.
const SO_MOSTRAR: u16 = 3;
const SEM_TECLAS_MORTAS: u32 = 1;
/// O shift, no formato que o `UCKeyTranslate` espera.
const SHIFT: u32 = 2;

type Teclado = HashMap<char, u16>;

/// O teclado em uso.
fn ler(_na_principal: objc2::MainThreadMarker) -> Option<Teclado> {
    // SAFETY: na thread principal, como o serviço exige; as duas fontes são
    // soltas aqui, e os dados do teclado só são usados antes disso.
    unsafe {
        let achar = |fonte: *const c_void| {
            if fonte.is_null() {
                return None;
            }
            let dado = TISGetInputSourceProperty(fonte, kTISPropertyUnicodeKeyLayoutData);
            let teclado = (!dado.is_null()).then(|| traduzir(CFDataGetBytePtr(dado)));
            CFRelease(fonte);
            // Num teclado sem letras latinas (russo, árabe) os atalhos valem
            // pelo teclado latino que o Mac guarda ao lado dele.
            teclado.filter(|t| t.contains_key(&'v'))
        };
        achar(TISCopyCurrentKeyboardLayoutInputSource())
            .or_else(|| achar(TISCopyCurrentASCIICapableKeyboardLayoutInputSource()))
    }
}

/// # Safety
/// `dados` tem de ser um `UCKeyboardLayout` vivo.
unsafe fn traduzir(dados: *const u8) -> Teclado {
    let tipo = u32::from(LMGetKbdType());
    let mut teclado = Teclado::new();
    // Sem shift primeiro: a letra que sai direto da tecla vence a que precisa
    // dele.
    for modificadores in [0, SHIFT] {
        for tecla in 0..128u16 {
            let (mut mortas, mut quantos, mut saida) = (0u32, 0usize, [0u16; 4]);
            let r = UCKeyTranslate(
                dados,
                tecla,
                SO_MOSTRAR,
                modificadores,
                tipo,
                SEM_TECLAS_MORTAS,
                &mut mortas,
                saida.len(),
                &mut quantos,
                saida.as_mut_ptr(),
            );
            if r != 0 || quantos != 1 {
                continue;
            }
            if let Some(c) = char::from_u32(u32::from(saida[0])) {
                teclado.entry(c).or_insert(tecla);
            }
        }
    }
    teclado
}

/// O teclado em uso, de qualquer thread.
fn atual() -> Option<Teclado> {
    if let Some(aqui) = objc2::MainThreadMarker::new() {
        return ler(aqui);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    dispatch2::DispatchQueue::main().exec_async(move || {
        let _ = tx.send(objc2::MainThreadMarker::new().and_then(ler));
    });
    rx.recv_timeout(PRAZO).ok().flatten()
}

/// As teclas do teclado americano (e do brasileiro, nas letras e números).
fn americano(c: char) -> Option<u16> {
    const TECLAS: &str = "asdfhgzxcv\0bqweryt123465=97-80]ou[ip\0lj'k;\\,/nm.";
    TECLAS
        .chars()
        .position(|t| t == c && t != '\0')
        .map(|i| i as u16)
}

/// A tecla que dá este caractere.
pub fn tecla(c: char) -> Option<u16> {
    let c = c.to_lowercase().next().unwrap_or(c);
    match atual() {
        Some(teclado) => teclado.get(&c).copied(),
        None => americano(c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn o_teclado_americano_bate_com_os_codigos_da_apple() {
        for (c, codigo) in [
            ('a', 0),
            ('v', 9),
            ('b', 11),
            ('t', 17),
            ('0', 29),
            ('p', 35),
            ('l', 37),
            ('k', 40),
            ('m', 46),
            ('.', 47),
        ] {
            assert_eq!(americano(c), Some(codigo), "{c}");
        }
        assert_eq!(americano('é'), None);
    }
}
