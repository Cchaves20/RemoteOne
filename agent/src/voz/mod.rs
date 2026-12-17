//! IA por voz (fase 1): o celular manda o texto falado, um modelo pequeno
//! rodando no próprio computador escolhe as ações, e o agente executa.
//!
//! Desenho em `docs/ia-por-voz.md`. As instruções do modelo, os exemplos, o
//! esquema da resposta, a tabela de sites e as listas das regras fixas ficam em
//! `assets/voz/`, compartilhados com `scripts/ia-voz/comparar.py`, que mede o
//! modelo com exatamente o que vai para o usuário.

pub mod acoes;
pub mod regras;

/// As instruções do modelo.
pub const INSTRUCOES: &str = include_str!("../../assets/voz/instrucoes.txt");
/// Exemplos de pedido e resposta, mandados antes do pedido de verdade.
pub const EXEMPLOS: &str = include_str!("../../assets/voz/exemplos.json");
/// O esquema que o llama-server impõe à resposta.
pub const ESQUEMA: &str = include_str!("../../assets/voz/esquema.json");
