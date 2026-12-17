//! As versões fixas do que a IA por voz baixa. Nunca "a última": só o que está
//! aqui, conferido pelo SHA-256. Para atualizar, rodar o workflow
//! `.github/workflows/voz-versoes.yml` e copiar os valores que ele imprime.

use super::baixar::Arquivo;

/// llama.cpp b13409, CPU x64 para Windows. O zip traz uma DLL por família de
/// processador (`ggml-cpu-*.dll`) e o `llama-server.exe` escolhe a melhor.
pub const SERVIDOR: Arquivo = Arquivo {
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13409/llama-b13409-bin-win-cpu-x64.zip",
    tamanho: 27_546_324,
    sha256: "ad24386308a83f5c28ecb31343afad4c801374958711b6633c139774f0dee8db",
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
