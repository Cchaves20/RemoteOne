//! As versões fixas do que a IA por voz baixa. Nunca "a última": só o que está
//! aqui, conferido pelo SHA-256. Para atualizar, rodar o workflow
//! `.github/workflows/voz-versoes.yml` e copiar os valores que ele imprime.

use super::baixar::Arquivo;

/// llama.cpp b13418, Vulkan x64 para Windows. Roda na placa de vídeo quando
/// há uma dedicada (ver `servidor::escolher_dispositivo`) e, sem ela, no
/// processador: o zip traz também uma DLL por família de processador
/// (`ggml-cpu-*.dll`), e o `llama-server.exe` escolhe a melhor.
pub const SERVIDOR: Arquivo = Arquivo {
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13418/llama-b13418-bin-win-vulkan-x64.zip",
    tamanho: 30_913_214,
    sha256: "a11727d76da7202156f9f06b46a06b043d09c6071465c590301c45f25cb8ea0a",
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
