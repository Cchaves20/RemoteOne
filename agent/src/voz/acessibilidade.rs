//! A janela da frente pela acessibilidade do sistema (o mesmo recurso dos
//! leitores de tela), para `ler_e_clicar`: aqui, a do Windows (UI Automation);
//! a do Mac está em `acessibilidade_mac.rs`.
//!
//! Lê os itens que se pode acionar (links, botões, abas, linhas de lista e
//! itens de menu) com nome, tipo e, nos links, o endereço; aciona o escolhido.
//! Quem escolhe é `clicar.rs`, que não depende do sistema.
//!
//! O que é lido fica no computador: nem os nomes nem os endereços vão para o
//! celular ou para o servidor, e o diário do agente só registra quantidades.

use super::clicar::Leitura;

/// O que foi lido, com o que é preciso para acionar cada item depois.
pub struct Janela {
    pub leitura: Leitura,
    #[cfg(windows)]
    elementos: Vec<windows::Win32::UI::Accessibility::IUIAutomationElement>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    elementos: Vec<sistema::Elemento>,
}

/// Quantos itens ler no máximo. Uma página comum tem algumas centenas; o
/// limite só protege contra páginas enormes, que fariam a leitura demorar.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
const MAXIMO_DE_ITENS: i32 = 600;

#[cfg(target_os = "macos")]
#[path = "acessibilidade_mac.rs"]
mod sistema;

#[cfg(target_os = "linux")]
#[path = "acessibilidade_linux.rs"]
mod sistema;
#[cfg(target_os = "linux")]
pub use sistema::ligar;
#[cfg(target_os = "macos")]
pub use sistema::{acordar_a_frente, exigir_permissao, janela_do_mac, NaJanela};

#[cfg(windows)]
mod sistema {
    use super::{Janela, MAXIMO_DE_ITENS};
    use crate::voz::clicar::{Item, Leitura, Tipo};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Variant::{VARIANT, VT_BSTR};
    use windows::Win32::UI::Accessibility::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
        MOUSEINPUT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowTextW, SetCursorPos,
    };

    /// Coordenadas em pixels de verdade nesta thread. Sem isso, numa tela com
    /// escala (150%, 200%: notebooks como o MateBook), o retângulo que a
    /// acessibilidade devolve e a posição que o mouse entende podem estar em
    /// escalas diferentes, e o clique cai longe do item.
    fn pixels_de_verdade() {
        use windows::Win32::UI::HiDpi::{
            SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        // SAFETY: só muda o modo de coordenadas desta thread.
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    }

    fn automacao() -> Result<IUIAutomation, String> {
        pixels_de_verdade();
        // SAFETY: inicia o COM nesta thread (repetir é inofensivo) e cria o
        // objeto do UI Automation, sem argumentos além do identificador.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("a acessibilidade do Windows não respondeu: {e}"))
        }
    }

    fn titulo(hwnd: HWND) -> String {
        let mut texto = [0u16; 512];
        // SAFETY: o buffer é local e o tamanho passado é o dele.
        let n = unsafe { GetWindowTextW(hwnd, &mut texto) };
        String::from_utf16_lossy(&texto[..n.max(0) as usize])
    }

    fn tipo(controle: UIA_CONTROLTYPE_ID) -> Option<Tipo> {
        // Comparações e não `match`: as constantes do Windows têm nome em
        // CamelCase, e num padrão o compilador reclama do nome.
        let tabela = [
            (UIA_HyperlinkControlTypeId, Tipo::Link),
            (UIA_ButtonControlTypeId, Tipo::Botao),
            (UIA_SplitButtonControlTypeId, Tipo::Botao),
            (UIA_TabItemControlTypeId, Tipo::Aba),
            (UIA_ListItemControlTypeId, Tipo::ItemDeLista),
            (UIA_DataItemControlTypeId, Tipo::ItemDeLista),
            (UIA_TreeItemControlTypeId, Tipo::ItemDeLista),
            (UIA_MenuItemControlTypeId, Tipo::ItemDeMenu),
            // Caixas de busca com sugestões (Google, YouTube) são "combo".
            (UIA_ComboBoxControlTypeId, Tipo::Campo),
            (UIA_EditControlTypeId, Tipo::Campo),
        ];
        tabela.iter().find(|(c, _)| *c == controle).map(|(_, t)| *t)
    }

    /// Parece endereço de site? (a barra do navegador mostra sem `https://`.)
    fn parece_endereco(texto: &str) -> bool {
        let t = texto.trim();
        !t.is_empty() && !t.contains(char::is_whitespace) && t.contains('.')
    }

    fn valor(e: &IUIAutomationElement) -> Option<String> {
        // SAFETY: lê uma propriedade já guardada pela leitura em bloco, e só
        // olha o texto quando o tipo dentro do VARIANT diz que é texto.
        // (Direto no VARIANT: a conversão pronta da biblioteca não existe na
        // compilação para ARM64.)
        unsafe {
            let v: VARIANT = e.GetCachedPropertyValue(UIA_ValueValuePropertyId).ok()?;
            let dentro = &v.Anonymous.Anonymous;
            if dentro.vt != VT_BSTR {
                return None;
            }
            let texto = dentro.Anonymous.bstrVal.to_string();
            (!texto.is_empty()).then_some(texto)
        }
    }

    pub fn ler() -> Result<Janela, String> {
        let uia = automacao()?;
        // SAFETY: chamadas ao UI Automation com objetos criados aqui; a
        // janela pode sumir no meio, e aí as chamadas devolvem erro.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_invalid() {
                return Err("nenhuma janela em primeiro plano".into());
            }
            let raiz = uia
                .ElementFromHandle(hwnd)
                .map_err(|e| format!("não li a janela: {e}"))?;

            // Uma leitura só, com tudo de que a escolha precisa: pedir item
            // por item custaria uma ida ao processo do navegador por campo.
            let pedido = uia.CreateCacheRequest().map_err(|e| e.to_string())?;
            for p in [
                UIA_NamePropertyId,
                UIA_ControlTypePropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_IsEnabledPropertyId,
                UIA_ValueValuePropertyId,
            ] {
                pedido.AddProperty(p).map_err(|e| e.to_string())?;
            }
            let mut condicao: Option<IUIAutomationCondition> = None;
            for controle in [
                UIA_HyperlinkControlTypeId,
                UIA_ButtonControlTypeId,
                UIA_SplitButtonControlTypeId,
                UIA_TabItemControlTypeId,
                UIA_ListItemControlTypeId,
                UIA_DataItemControlTypeId,
                UIA_TreeItemControlTypeId,
                UIA_MenuItemControlTypeId,
                UIA_ComboBoxControlTypeId,
                // A barra de endereço, para a trava de páginas de pagamento.
                UIA_EditControlTypeId,
            ] {
                let c = uia
                    .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(controle.0))
                    .map_err(|e| e.to_string())?;
                condicao = Some(match condicao {
                    None => c,
                    Some(antes) => uia
                        .CreateOrCondition(&antes, &c)
                        .map_err(|e| e.to_string())?,
                });
            }
            let condicao = condicao.expect("a lista de tipos não é vazia");
            let achados = raiz
                .FindAllBuildCache(TreeScope_Descendants, &condicao, &pedido)
                .map_err(|e| format!("não li os itens da janela: {e}"))?;

            let mut leitura = Leitura {
                titulo: titulo(hwnd),
                endereco: None,
                itens: Vec::new(),
            };
            let mut elementos = Vec::new();
            let total = achados.Length().unwrap_or(0).min(MAXIMO_DE_ITENS);
            for i in 0..total {
                let Ok(e) = achados.GetElement(i) else {
                    continue;
                };
                let Ok(controle) = e.CachedControlType() else {
                    continue;
                };
                // A primeira caixa de texto com cara de endereço é a barra do
                // navegador: serve à trava de páginas de pagamento, e não é
                // um campo onde a voz escreva.
                if controle == UIA_EditControlTypeId && leitura.endereco.is_none() {
                    if let Some(endereco) = valor(&e).filter(|v| parece_endereco(v)) {
                        leitura.endereco = Some(endereco);
                        continue;
                    }
                }
                let Some(tipo) = tipo(controle) else { continue };
                // Fora da tela, a pessoa também não vê: não conta.
                if e.CachedIsOffscreen().is_ok_and(|b| b.as_bool())
                    || !e.CachedIsEnabled().map_or(true, |b| b.as_bool())
                {
                    continue;
                }
                let nome = e.CachedName().map(|b| b.to_string()).unwrap_or_default();
                let endereco = if tipo == Tipo::Link { valor(&e) } else { None };
                if nome.trim().is_empty() && endereco.is_none() {
                    continue;
                }
                leitura.itens.push(Item {
                    nome: nome.trim().to_string(),
                    tipo,
                    endereco,
                });
                elementos.push(e);
            }
            Ok(Janela { leitura, elementos })
        }
    }

    pub fn acionar(janela: &Janela, i: usize) -> Result<(), String> {
        let e = janela
            .elementos
            .get(i)
            .ok_or_else(|| "o item sumiu da janela".to_string())?;
        // SAFETY: chamadas ao UI Automation sobre um elemento lido agora há
        // pouco; se ele sumiu, as chamadas devolvem erro.
        unsafe {
            let tipo = janela.leitura.itens.get(i).map(|it| it.tipo);
            // Um campo: "clicar" nele é pôr o cursor ali.
            if tipo == Some(Tipo::Campo) {
                e.SetFocus()
                    .map_err(|e| format!("não pus o cursor no campo: {e}"))?;
                return Ok(());
            }
            // O jeito de um leitor de tela: aciona sem mexer no mouse. Menos
            // em linha de lista: no Gmail, o "acionar" da linha só a
            // seleciona (testado no MateBook); o clique é o que abre o e-mail.
            if tipo != Some(Tipo::ItemDeLista) {
                if let Ok(p) =
                    e.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                {
                    if p.Invoke().is_ok() {
                        return Ok(());
                    }
                }
            }
            // Selecionar só abre o que é aba. Numa linha de lista da web (um
            // e-mail no Gmail), selecionar marca a linha e não a abre: ali,
            // vale o clique.
            if tipo == Some(Tipo::Aba) {
                if let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                    UIA_SelectionItemPatternId,
                ) {
                    if p.Select().is_ok() {
                        return Ok(());
                    }
                }
            }
            // O item não se deixa acionar assim (linhas do Gmail, por
            // exemplo): o mouse vai ao centro dele e clica.
            let r = e
                .CurrentBoundingRectangle()
                .map_err(|e| format!("não achei o item na tela: {e}"))?;
            if r.right <= r.left || r.bottom <= r.top {
                return Err("o item não está visível".into());
            }
            pixels_de_verdade();
            let (x, y) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
            // Só a posição no diário, nunca o nome do item.
            crate::diario(&format!(
                "IA por voz: clique do mouse em ({x}, {y}), item de {}x{}",
                r.right - r.left,
                r.bottom - r.top
            ));
            SetCursorPos(x, y).map_err(|e| format!("não movi o mouse: {e}"))?;
            let botao = |flags| INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            };
            let entradas = [botao(MOUSEEVENTF_LEFTDOWN), botao(MOUSEEVENTF_LEFTUP)];
            if SendInput(&entradas, std::mem::size_of::<INPUT>() as i32) != 2 {
                return Err("o clique não foi aceito".into());
            }
            Ok(())
        }
    }

    /// Ctrl+V com as teclas virtuais direto, sem converter "v" pelo layout
    /// da janela da frente (que, com um método de entrada como o chinês do
    /// MateBook, pode não dar a tecla V).
    pub fn colar() -> Result<(), String> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL,
        };
        let tecla = |vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        let v = VIRTUAL_KEY(0x56);
        let teclas = [
            tecla(VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
            tecla(v, KEYBD_EVENT_FLAGS(0)),
            tecla(v, KEYEVENTF_KEYUP),
            tecla(VK_CONTROL, KEYEVENTF_KEYUP),
        ];
        // SAFETY: entradas montadas aqui, com o tamanho certo.
        let enviadas = unsafe { SendInput(&teclas, std::mem::size_of::<INPUT>() as i32) };
        if enviadas as usize == teclas.len() {
            Ok(())
        } else {
            Err("o Ctrl+V não foi aceito".into())
        }
    }

    pub fn janela_da_frente() -> Option<(isize, String)> {
        // SAFETY: só pergunta qual é a janela da frente e lê o título dela.
        let hwnd = unsafe { GetForegroundWindow() };
        (!hwnd.is_invalid()).then(|| (hwnd.0 as isize, titulo(hwnd)))
    }

    pub fn focar(janela: &Janela, i: usize) -> Result<(), String> {
        let e = janela
            .elementos
            .get(i)
            .ok_or_else(|| "o campo sumiu da janela".to_string())?;
        // SAFETY: pede o foco para um elemento lido agora há pouco.
        unsafe { e.SetFocus() }.map_err(|e| format!("não pus o cursor no campo: {e}"))?;
        // O navegador move o cursor de forma assíncrona.
        std::thread::sleep(std::time::Duration::from_millis(150));
        Ok(())
    }

    pub fn campo_de_senha() -> bool {
        let Ok(uia) = automacao() else { return false };
        // SAFETY: lê o elemento com o foco e uma propriedade dele.
        unsafe {
            uia.GetFocusedElement()
                .and_then(|e| e.CurrentIsPassword())
                .is_ok_and(|b| b.as_bool())
        }
    }

    pub fn texto_em_foco() -> Option<String> {
        let uia = automacao().ok()?;
        // SAFETY: lê o elemento com o foco e o conteúdo dele.
        unsafe {
            let e = uia.GetFocusedElement().ok()?;
            let valor = e
                .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .and_then(|v| v.CurrentValue());
            if let Ok(v) = valor {
                return Some(v.to_string());
            }
            e.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                .and_then(|t| t.DocumentRange())
                .and_then(|r| r.GetText(super::MAXIMO_DE_TEXTO as i32 + 1))
                .ok()
                .map(|t| t.to_string())
        }
    }
}

/// Lê a janela da frente.
pub fn ler() -> Result<Janela, String> {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        sistema::ler()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        Err("ler a janela não existe neste sistema".into())
    }
}

/// Aciona o item `i` de uma leitura.
pub fn acionar(janela: &Janela, i: usize) -> Result<(), String> {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        sistema::acionar(janela, i)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (janela, i);
        Err("acionar itens não existe neste sistema".into())
    }
}

/// Põe o cursor no item `i` de uma leitura (um campo de texto).
pub fn focar(janela: &Janela, i: usize) -> Result<(), String> {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        sistema::focar(janela, i)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (janela, i);
        Err("focar campos não existe neste sistema".into())
    }
}

/// Aperta Ctrl+V na janela da frente. Fora do Windows, quem cola é o injetor de
/// teclas (ver `Real::teclas`).
pub fn colar() -> Result<(), String> {
    #[cfg(windows)]
    {
        sistema::colar()
    }
    #[cfg(not(windows))]
    {
        Err("colar só existe no Windows".into())
    }
}

/// A janela da frente: o identificador e o título.
pub fn janela_da_frente() -> Option<(isize, String)> {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        sistema::janela_da_frente()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

/// O campo com o foco é de senha? (a IA não digita nele.)
pub fn campo_de_senha() -> bool {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        sistema::campo_de_senha()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        false
    }
}

/// Mais que isto, o campo não é lido: conferir um livro inteiro custaria mais
/// do que vale.
const MAXIMO_DE_TEXTO: usize = 20_000;

/// O texto do campo com o foco, para conferir se o que foi colado chegou.
/// `None` quando o programa não informa, ou quando é texto demais.
pub fn texto_em_foco() -> Option<String> {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        sistema::texto_em_foco().filter(|t| t.chars().count() <= MAXIMO_DE_TEXTO)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        None
    }
}
