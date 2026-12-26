//! As versões fixas do que a IA por voz baixa. Nunca "a última": só o que está
//! aqui, conferido pelo SHA-256. Para atualizar, rodar o workflow
//! `.github/workflows/voz-versoes.yml` e copiar os valores que ele imprime.

use super::baixar::Arquivo;

/// llama.cpp b13418, Vulkan x64 para Windows. Roda na placa de vídeo quando
/// há uma dedicada (ver `servidor::escolher_dispositivo`) e, sem ela, no
/// processador: o zip traz também uma DLL por família de processador
/// (`ggml-cpu-*.dll`), e o `llama-server.exe` escolhe a melhor.
#[cfg(all(not(target_arch = "aarch64"), not(target_os = "linux")))]
pub const SERVIDOR: Arquivo = Arquivo {
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13418/llama-b13418-bin-win-vulkan-x64.zip",
    tamanho: 30_913_214,
    sha256: "a11727d76da7202156f9f06b46a06b043d09c6071465c590301c45f25cb8ea0a",
};

/// llama.cpp b13418 para Windows ARM64 (Snapdragon), só processador. A
/// mesma compilação do x64. Há também Vulkan e OpenCL (Adreno) para ARM64;
/// ficam para quando houver como medir a placa de um Snapdragon.
#[cfg(all(
    target_arch = "aarch64",
    not(any(target_os = "macos", target_os = "linux"))
))]
pub const SERVIDOR: Arquivo = Arquivo {
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13418/llama-b13418-bin-win-cpu-arm64.zip",
    tamanho: 15_429_236,
    sha256: "9ecd19f1a734625b3832ba5cb5b553c2de76adb89897604b3de33c16d7254290",
};

/// llama.cpp b13418 para Mac com chip Apple, com a placa do chip (Metal). A
/// mesma compilação do Windows. Exige macOS 13.3 (ver `compat.rs`); para Mac
/// com Intel não há versão aqui: sem o Metal do chip, cada pedido demoraria.
#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
pub const SERVIDOR: Arquivo = Arquivo {
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13418/llama-b13418-bin-macos-arm64.tar.gz",
    tamanho: 17_756_043,
    sha256: "b6e79526234c31dc9f464cc192ef40458c392471823652b1ad437bde417f2b8f",
};

/// llama.cpp b13418 para Linux, com Vulkan: na placa de vídeo quando há uma
/// dedicada e, sem ela, no processador, como no Windows. Exige glibc 2.34 (ver
/// `compat.rs`): Ubuntu 22.04, Debian 12, Fedora 35 em diante.
#[cfg(all(target_os = "linux", not(target_arch = "aarch64")))]
pub const SERVIDOR: Arquivo = Arquivo {
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13418/llama-b13418-bin-ubuntu-vulkan-x64.tar.gz",
    tamanho: 29_248_369,
    sha256: "07d460140ef88c75309d2052c8bf76c85bad5260976e8b1610e94fd4e31cc7f5",
};
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
pub const SERVIDOR: Arquivo = Arquivo {
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13418/llama-b13418-bin-ubuntu-vulkan-arm64.tar.gz",
    tamanho: 24_616_188,
    sha256: "e3bd32a5bc79d0a83a261792cb663adf41f9b91f7b144ad6a9789ec96753d89b",
};

/// Qwen3 4B Instruct 2507, Q4_K_M (Apache 2.0), numa revisão fixa do repositório.
pub const MODELO: Arquivo = Arquivo {
    url: "https://huggingface.co/unsloth/Qwen3-4B-Instruct-2507-GGUF/resolve/a06e946bb6b655725eafa393f4a9745d460374c9/Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
    tamanho: 2_497_281_120,
    sha256: "3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597",
};

/// Muda quando qualquer um dos dois muda: é o que diz se o que está na pasta é
/// a versão atual.
pub fn versao() -> String {
    format!("{}+{}", &SERVIDOR.sha256[..12], &MODELO.sha256[..12])
}
