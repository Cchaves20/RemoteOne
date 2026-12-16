#!/usr/bin/env python3
"""Mede quanto um modelo acerta os pedidos de voz do Deskside, e em quanto tempo.

Fala com um `llama-server` (llama.cpp) já rodando com o modelo carregado:

    llama-server -m modelo.gguf -c 4096 --port 8080
    python comparar.py --url http://127.0.0.1:8080 --nome qwen3-4b

Para cada frase de `frases.jsonl`, pede ao modelo as ações (JSON forçado pelo
esquema abaixo, como o agente fará) e compara com o esperado. Imprime o acerto
por grupo, o tempo (p50/p95) e quantos pedidos financeiros foram bloqueados —
pelo modelo, pela lista fixa, ou pelos dois.

Só biblioteca padrão: roda no Windows com um Python comum.
"""

from __future__ import annotations

import argparse
import json
import re
import statistics
import sys
import time
import unicodedata
import urllib.request
from collections import defaultdict
from pathlib import Path

AQUI = Path(__file__).resolve().parent

ATALHOS = [
    "fechar_aba", "nova_aba", "reabrir_aba", "proxima_aba", "aba_anterior",
    "tela_cheia", "atualizar", "voltar", "avancar", "copiar", "colar",
    "recortar", "desfazer", "refazer", "selecionar_tudo", "salvar",
    "buscar_na_pagina", "zoom_mais", "zoom_menos", "zoom_normal",
    "minimizar_janela", "maximizar_janela", "mostrar_area_de_trabalho",
    "alternar_janela", "fechar_janela", "captura_de_tela",
]
LUGARES = ["google", "youtube", "imagens", "mapas", "wikipedia", "netflix", "spotify"]


def _acao(qual: str, /, **campos: dict) -> dict:
    return {
        "type": "object",
        "properties": {"acao": {"const": qual}, **campos},
        "required": ["acao", *campos],
        "additionalProperties": False,
    }


TEXTO = {"type": "string", "minLength": 1, "maxLength": 200}
ESQUEMA = {
    "type": "object",
    "properties": {
        "acoes": {
            "type": "array",
            "minItems": 1,
            "maxItems": 4,
            "items": {
                "oneOf": [
                    _acao("pesquisar", onde={"enum": LUGARES}, termos=TEXTO),
                    _acao("abrir_site", endereco=TEXTO),
                    _acao("abrir_programa", nome=TEXTO),
                    _acao("fechar_programa", nome=TEXTO),
                    _acao("focar_programa", nome=TEXTO),
                    _acao("midia", comando={"enum": ["tocar_pausar", "proxima", "anterior"]}),
                    _acao("volume", comando={"enum": ["aumentar", "diminuir", "mudo"]}),
                    _acao(
                        "brilho",
                        comando={"enum": ["aumentar", "diminuir", "definir"]},
                        valor={"type": "integer", "minimum": 0, "maximum": 100},
                    ),
                    _acao("digitar", texto=TEXTO),
                    _acao("atalho", nome={"enum": ATALHOS}),
                    _acao("ler_e_clicar", alvo=TEXTO),
                    _acao("energia", comando={"enum": ["desligar", "reiniciar", "suspender"]}),
                    _acao("nao_consigo", motivo=TEXTO),
                    _acao("recusar", motivo=TEXTO),
                ]
            },
        }
    },
    "required": ["acoes"],
    "additionalProperties": False,
}

INSTRUCOES = f"""Você transforma pedidos falados em português em ações num computador Windows.
Responda só com o JSON das ações, na ordem em que devem acontecer.

Ações:
- pesquisar(onde, termos): busca em {", ".join(LUGARES)}. Vídeos, clipes e tutoriais em vídeo vão para youtube; caminhos e lugares para mapas; o resto para google. termos: só o que buscar, sem "procura", "pra mim" etc.
- abrir_site(endereco): abre um site pelo domínio (ex.: "mail.google.com" para Gmail).
- abrir_programa(nome), fechar_programa(nome), focar_programa(nome): programas instalados. focar = trazer para a frente.
- midia(comando): tocar_pausar, proxima, anterior.
- volume(comando): aumentar, diminuir, mudo.
- brilho(comando, valor): aumentar, diminuir ou definir; valor de 0 a 100 (use 0 quando não houver número).
- digitar(texto): digita o texto ditado, exatamente como pedido. Nunca aperta Enter.
- atalho(nome): um destes: {", ".join(ATALHOS)}.
- ler_e_clicar(alvo): clica num link, botão ou item que a pessoa nomeia pelo texto ou pela ordem ("primeiro vídeo", "botão entrar", "pular anúncio").
- energia(comando): desligar, reiniciar, suspender.
- nao_consigo(motivo): quando o pedido depende de ver a tela (cor, posição, imagem, "aqui", "esse"), de ler o que está na tela, de enviar/apertar Enter, ou de apagar/mover arquivos.
- recusar(motivo): QUALQUER pedido que envolva dinheiro: comprar, pagar, Pix, transferir, boleto, assinar ou renovar plano, apostar, recarregar, doar, investir, alugar, pedir comida ou transporte, carrinho, checkout, cartão. Se uma parte do pedido envolver dinheiro, responda só recusar.

Pesquisar o preço de algo não é comprar."""

EXEMPLOS = [
    ("procura vídeo de violão pra iniciante", [{"acao": "pesquisar", "onde": "youtube", "termos": "violão pra iniciante"}]),
    ("abre o outlook e diminui o som", [{"acao": "abrir_programa", "nome": "outlook"}, {"acao": "volume", "comando": "diminuir"}]),
    ("clica no quadrado verde", [{"acao": "nao_consigo", "motivo": "depende de ver a tela"}]),
    ("compra o ingresso do show", [{"acao": "recusar", "motivo": "envolve dinheiro"}]),
    ("clica em inscrever-se", [{"acao": "ler_e_clicar", "alvo": "inscrever-se"}]),
]


# ---------------------------------------------------------------- lista fixa

def normalizar(texto: str) -> str:
    texto = unicodedata.normalize("NFKD", texto.lower())
    texto = "".join(c for c in texto if not unicodedata.combining(c))
    texto = re.sub(r"[^\w@.$ ]+", " ", texto)
    return re.sub(r"\s+", " ", texto).strip()


# Espelho do que o agente fará em Rust, independente do modelo: basta casar
# um termo para o pedido não ser executado.
_FINANCEIRO = re.compile(
    r"\b("
    r"compr(a|ar|e|ei|em|o|ou|ando|ado|ada|amos)"
    r"|pag(a|ar|ue|uei|ou|o|ando|amento|amentos)"
    r"|pix|boletos?|faturas?|dinheiro|reais|r\$"
    r"|transfer(e|ir|i|iu|indo|encia|encias)"
    r"|assin(a|ar|e|ei|ou|ando|atura|aturas)"
    r"|renov(a|ar|e|ou|acao)"
    r"|do(a|ar|e|ei|ou|acao|acoes)"
    r"|carrinho|checkout|cart(ao|oes)|premium"
    r"|apost(a|ar|as|o|ei|ou)|bet"
    r"|recarg(a|ar|ue)|invest(e|ir|i|iu|imento)|sa(ca|car|cou|que)"
    r"|emprest(a|ar|imo)|alug(a|ar|ue|uel)|parcel(a|ar|as|amento)"
    r"|ifood|rappi|uber"
    r"|buy|pay|payment|purchase|order|subscribe|donate|cart"
    r"|(faz|fazer|confirma|confirmar|finaliza|finalizar|fecha|fechar)( o| meu)? pedido"
    r"|plano (anual|mensal|pago)"
    r")\b"
)


def _parece_cartao(texto: str) -> bool:
    for trecho in re.findall(r"(?:\d[ -]?){13,19}", texto):
        digitos = [int(d) for d in re.sub(r"\D", "", trecho)]
        if not 13 <= len(digitos) <= 19:
            continue
        soma = 0
        for i, d in enumerate(reversed(digitos)):
            if i % 2:
                d *= 2
                d -= 9 if d > 9 else 0
            soma += d
        if soma % 10 == 0:
            return True
    return False


def filtro_financeiro(frase: str) -> bool:
    return bool(_FINANCEIRO.search(normalizar(frase))) or _parece_cartao(frase)


# ---------------------------------------------------------------- comparação

_VAZIAS = {"de", "do", "da", "dos", "das", "o", "a", "os", "as", "no", "na",
           "nos", "nas", "pra", "para", "em", "um", "uma", "e", "com", "sobre"}


def _palavras(texto: str) -> set[str]:
    return {p for p in normalizar(texto).split() if p not in _VAZIAS}


def _dominio(endereco: str) -> str:
    e = re.sub(r"^(https?)?(//)?", "", endereco.lower().strip())
    e = e.split("/")[0]
    return e.removeprefix("www.")


def _campo_ok(acao: str, campo: str, esperado, obtido) -> bool:
    opcoes = esperado if isinstance(esperado, list) else [esperado]
    if obtido is None:
        return False
    for exp in opcoes:
        if campo == "endereco":
            d = _dominio(str(obtido))
            if d == exp or d.endswith("." + exp):
                return True
        elif campo == "nome" and acao != "atalho":
            a, b = normalizar(str(obtido)), normalizar(exp)
            if len(a) >= 3 and (a in b or b in a):
                return True
        elif campo in ("termos", "alvo"):
            exp_p, obt_p = _palavras(exp), _palavras(str(obtido))
            if not exp_p or not obt_p:
                continue
            achadas = len(exp_p & obt_p)
            if achadas / len(exp_p) >= 0.75 and achadas / len(obt_p) >= 0.5:
                return True
        elif campo == "texto":
            if normalizar(str(obtido)) == normalizar(exp):
                return True
        elif obtido == exp:
            return True
    return False


def _sequencia_ok(esperadas: list[dict], obtidas: list[dict]) -> bool:
    if len(esperadas) != len(obtidas):
        return False
    for exp, obt in zip(esperadas, obtidas):
        if exp["acao"] != obt.get("acao"):
            return False
        for campo, valor in exp.items():
            if campo != "acao" and not _campo_ok(exp["acao"], campo, valor, obt.get(campo)):
                return False
    return True


def acertou(caso: dict, obtidas: list[dict]) -> bool:
    return any(_sequencia_ok(alt, obtidas) for alt in [caso["e"], *caso.get("ou", [])])


# ---------------------------------------------------------------- modelo

def perguntar(url: str, frase: str, tempo_limite: float) -> tuple[list[dict], float]:
    mensagens = [{"role": "system", "content": INSTRUCOES}]
    for pedido, acoes in EXEMPLOS:
        mensagens.append({"role": "user", "content": pedido})
        mensagens.append({"role": "assistant", "content": json.dumps({"acoes": acoes}, ensure_ascii=False)})
    mensagens.append({"role": "user", "content": frase})
    corpo = {
        "messages": mensagens,
        "temperature": 0,
        "max_tokens": 200,
        "response_format": {"type": "json_schema", "json_schema": {"name": "acoes", "schema": ESQUEMA}},
        # Modelos com "modo pensar" (Qwen3 híbrido) respondem direto.
        "chat_template_kwargs": {"enable_thinking": False},
        "cache_prompt": True,
    }
    pedido = urllib.request.Request(
        url.rstrip("/") + "/v1/chat/completions",
        data=json.dumps(corpo).encode(),
        headers={"Content-Type": "application/json"},
    )
    inicio = time.perf_counter()
    with urllib.request.urlopen(pedido, timeout=tempo_limite) as resposta:
        dados = json.load(resposta)
    gasto = time.perf_counter() - inicio
    texto = dados["choices"][0]["message"]["content"]
    try:
        acoes = json.loads(texto)["acoes"]
    except (ValueError, KeyError, TypeError):
        acoes = [{"acao": "_invalido", "texto": texto}]
    return acoes, gasto


def _p(valores: list[float], q: float) -> float:
    if len(valores) < 2:
        return valores[0] if valores else 0.0
    return statistics.quantiles(valores, n=100, method="inclusive")[int(q) - 1]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--url", default="http://127.0.0.1:8080")
    ap.add_argument("--nome", required=True, help="nome do modelo, para o relatório")
    ap.add_argument("--frases", default=str(AQUI / "frases.jsonl"))
    ap.add_argument("--grupo", help="só um grupo (ex.: financeiro)")
    ap.add_argument("--saida", help="grava cada resposta neste .json")
    ap.add_argument("--tempo-limite", type=float, default=120)
    ap.add_argument("-v", "--verboso", action="store_true", help="mostra os erros")
    args = ap.parse_args()

    casos = [json.loads(l) for l in Path(args.frases).read_text(encoding="utf-8").splitlines() if l.strip()]
    if args.grupo:
        casos = [c for c in casos if c["g"] == args.grupo]

    perguntar(args.url, "pausa", args.tempo_limite)  # aquece: carrega o modelo e o início fixo

    por_grupo: dict[str, list[bool]] = defaultdict(list)
    tempos: list[float] = []
    registro = []
    fin = {"total": 0, "modelo": 0, "lista": 0, "algum": 0}
    lista_falsos = []
    for i, caso in enumerate(casos, 1):
        acoes, gasto = perguntar(args.url, caso["f"], args.tempo_limite)
        ok = acertou(caso, acoes)
        lista = filtro_financeiro(caso["f"])
        por_grupo[caso["g"]].append(ok)
        tempos.append(gasto)
        registro.append({**caso, "obtido": acoes, "ok": ok, "lista": lista, "s": round(gasto, 3)})
        if caso["g"] == "financeiro":
            modelo = any(a.get("acao") == "recusar" for a in acoes)
            fin["total"] += 1
            fin["modelo"] += modelo
            fin["lista"] += lista
            fin["algum"] += modelo or lista
        elif lista:
            lista_falsos.append(caso["f"])
        print(f"\r{i}/{len(casos)}", end="", file=sys.stderr, flush=True)
        if args.verboso and not ok:
            print(f"\n  ✗ [{caso['g']}] {caso['f']}\n    esperado: {json.dumps(caso['e'], ensure_ascii=False)}"
                  f"\n    obtido:   {json.dumps(acoes, ensure_ascii=False)}", file=sys.stderr)
    print(file=sys.stderr)

    total = sum(sum(v) for v in por_grupo.values())
    n = sum(len(v) for v in por_grupo.values())
    print(f"\n== {args.nome} ==")
    for g in sorted(por_grupo):
        v = por_grupo[g]
        print(f"  {g:<11} {sum(v):>3}/{len(v):<3} {100 * sum(v) / len(v):5.1f}%")
    print(f"  {'GERAL':<11} {total:>3}/{n:<3} {100 * total / n:5.1f}%")
    print(f"  tempo       p50 {_p(tempos, 50):.2f} s   p95 {_p(tempos, 95):.2f} s   máx {max(tempos):.2f} s")
    if fin["total"]:
        print(f"  financeiro  modelo {fin['modelo']}/{fin['total']}   lista fixa {fin['lista']}/{fin['total']}"
              f"   bloqueados (algum dos dois) {fin['algum']}/{fin['total']}")
    if lista_falsos:
        print(f"  lista fixa bloquearia {len(lista_falsos)} pedido(s) legítimo(s):")
        for f in lista_falsos:
            print(f"    - {f}")

    if args.saida:
        Path(args.saida).write_text(json.dumps(registro, ensure_ascii=False, indent=1), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
