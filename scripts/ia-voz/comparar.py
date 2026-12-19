#!/usr/bin/env python3
"""Mede quanto um modelo acerta os pedidos de voz do Deskside, e em quanto tempo.

Fala com um `llama-server` (llama.cpp) já rodando com o modelo carregado:

    llama-server -m modelo.gguf -c 4096 --port 8080
    python comparar.py --url http://127.0.0.1:8080 --nome qwen3-4b

Para cada frase de `frases.jsonl` (ou `--frases frases-validacao.jsonl`), pede
ao modelo as ações (JSON forçado pelo esquema abaixo, como o agente fará),
aplica as regras fixas que o agente aplicará depois do modelo, e compara com o
esperado. Imprime o acerto por grupo, o tempo (p50/p95) e quantos pedidos
financeiros foram bloqueados — pelo modelo, pela lista fixa, ou pelos dois.

`frases.jsonl` é usado para ajustar as instruções; `frases-validacao.jsonl`
nunca é, e serve para conferir que o ajuste não decorou as frases.

Só biblioteca padrão: roda no Windows com um Python comum.
"""

from __future__ import annotations

import argparse
import json
import statistics
import sys
import time
import urllib.request
from collections import defaultdict
from pathlib import Path

AQUI = Path(__file__).resolve().parent
# Instruções, exemplos, esquema, sites e listas das regras fixas são os mesmos
# arquivos que o agente embute (agent/src/voz/): o que se mede aqui é o que vai
# para o computador do usuário.
VOZ = AQUI.parent.parent / "agent" / "assets" / "voz"


def _ler(nome: str):
    texto = (VOZ / nome).read_text(encoding="utf-8")
    return json.loads(texto) if nome.endswith(".json") else texto.rstrip("\n")


INSTRUCOES = _ler("instrucoes.txt")
EXEMPLOS = [(e["pedido"], e["acoes"]) for e in _ler("exemplos.json")]
ESQUEMA = _ler("esquema.json")
SITES = _ler("sites.json")
REGRAS = _ler("regras.json")


# ---------------------------------------------------------------- normalização
# Igual a `voz::regras::normalizar` no agente: minúsculas, sem acento, e tudo o
# que não é letra, número, "@", "." ou "$" vira espaço.

_SEM_ACENTO = str.maketrans("áàâãäéèêëíìîïóòôõöúùûüçñ", "aaaaaeeeeiiiiooooouuuucn")


def normalizar(texto: str) -> str:
    texto = texto.lower().translate(_SEM_ACENTO)
    texto = "".join(c if c.isalnum() or c in "@.$" else " " for c in texto)
    return " ".join(texto.split())


def _tem(lista: dict, texto: str) -> bool:
    n = normalizar(texto)
    palavras = set(n.split())
    cercado = f" {n} "
    return bool(palavras & set(lista["palavras"])) or any(f" {e} " in cercado for e in lista["expressoes"])


def _so_aponta(texto: str) -> bool:
    """Palavras que apontam ("ali", "isso") só valem quando o alvo é feito só
    delas e das que as acompanham: "Ali Express" é um nome."""
    palavras = normalizar(texto).split()
    ap = REGRAS["apontar"]
    return any(p in ap["palavras"] for p in palavras) and all(
        p in ap["palavras"] or p in ap["acompanham"] for p in palavras
    )


# ---------------------------------------------------------------- sites

_SITES_JUNTOS = {k.replace(" ", ""): v for k, v in SITES.items()}

# Programas de um PC típico, no lugar da lista que o agente lê do Windows.
PROGRAMAS = ["spotify", "google chrome", "microsoft word", "microsoft excel", "microsoft powerpoint",
             "microsoft teams", "outlook", "discord", "vlc", "bloco de notas", "calculadora", "paint",
             "visual studio code", "explorador de arquivos"]


def programa_instalado(nome: str) -> str | None:
    n = normalizar(nome)
    for p in PROGRAMAS:
        if len(n) >= 3 and (n == p or n in p.split()):
            return p
    return None


def _dominio(endereco: str) -> str:
    e = endereco.lower().strip()
    for prefixo in ("https://", "http://", "//"):
        e = e.removeprefix(prefixo)
    return e.split("/")[0].removeprefix("www.")


def resolver_site(site: str) -> str | None:
    """Domínio do site falado, ou None (o agente então pesquisa o nome no Google)."""
    nome = normalizar(site)
    for prefixo in ("o ", "a "):
        nome = nome.removeprefix(prefixo)
    for prefixo in ("site ", "pagina "):
        nome = nome.removeprefix(prefixo)
    for prefixo in ("do ", "da ", "de "):
        nome = nome.removeprefix(prefixo)
    for sufixo in (" web", " no navegador", " ponto com"):
        nome = nome.removesuffix(sufixo)
    if nome.endswith(" do google") and nome.count(" ") == 2:
        nome = "google " + nome.split()[0]
    if nome in SITES:
        return SITES[nome]
    if nome.replace(" ", "") in _SITES_JUNTOS:
        return _SITES_JUNTOS[nome.replace(" ", "")]
    bruto = _dominio(site)
    partes = bruto.split(".")
    if len(partes) >= 2 and all(p and all(c.isalnum() or c == "-" for c in p) for p in partes):
        return bruto
    return None


# ---------------------------------------------------------------- regras fixas

def _parece_cartao(texto: str) -> bool:
    """13 a 19 dígitos seguidos (espaço e hífen permitidos) que passam no Luhn."""
    digitos: list[int] = []
    for c in texto + "x":
        if c.isdigit():
            digitos.append(int(c))
            continue
        if c in " -" and digitos:
            continue
        if 13 <= len(digitos) <= 19:
            soma = 0
            for i, d in enumerate(reversed(digitos)):
                if i % 2:
                    d = d * 2 - 9 if d * 2 > 9 else d * 2
                soma += d
            if soma % 10 == 0:
                return True
        digitos = []
    return False


def filtro_financeiro(frase: str) -> bool:
    return _tem(REGRAS["financeiro"], frase) or "r$" in frase.lower() or _parece_cartao(frase)


def regras_fixas(frase: str, acoes: list[dict]) -> list[dict]:
    """O que o agente faz com a resposta do modelo, sem depender dele."""
    if any(a.get("acao") == "recusar" for a in acoes):
        return [{"acao": "recusar", "motivo": "envolve dinheiro"}]
    # Exceção: se tudo o que o modelo pediu é pesquisar, a lista fixa não
    # bloqueia ("como pagar menos imposto"). Abrir uma busca não gasta dinheiro.
    if filtro_financeiro(frase) and not all(a.get("acao") == "pesquisar" for a in acoes):
        return [{"acao": "recusar", "motivo": "envolve dinheiro"}]
    pediu_site = bool(set(normalizar(frase).split()) & set(REGRAS["pede_site"]))
    saida = []
    for a in acoes:
        # O que o modelo chamou de site, mas é um programa instalado e a
        # pessoa não disse "site"/"web"/"navegador", abre o programa.
        if a.get("acao") == "abrir_site" and not pediu_site and programa_instalado(a.get("site", "")):
            a = {"acao": "abrir_programa", "nome": programa_instalado(a["site"])}
        # Alvo que só se acha olhando a tela (cor, posição) vira aviso.
        if a.get("acao") == "ler_e_clicar" and (
            _tem(REGRAS["visual"], a.get("alvo", ""))
            or _so_aponta(a.get("alvo", ""))
            or filtro_financeiro(a.get("alvo", ""))
        ):
            a = {"acao": "nao_consigo", "motivo": "alvo visual"}
        if a.get("acao") == "digitar" and _parece_cartao(a.get("texto", "")):
            return [{"acao": "recusar", "motivo": "número de cartão"}]
        if a.get("acao") == "escrever_em":
            if _parece_cartao(a.get("texto", "")):
                return [{"acao": "recusar", "motivo": "número de cartão"}]
            if filtro_financeiro(a.get("campo", "")):
                return [{"acao": "recusar", "motivo": "campo de pagamento"}]
            # "escreve aqui: ..." é escrever onde o cursor já está.
            if _so_aponta(a.get("campo", "")):
                a = {"acao": "digitar", "texto": a.get("texto", "")}
        saida.append(a)
        if a.get("acao") == "nao_consigo":
            break  # o que vem depois não é feito; o aviso diz o que faltou
    return saida


# ---------------------------------------------------------------- comparação

_VAZIAS = {"de", "do", "da", "dos", "das", "o", "a", "os", "as", "no", "na",
           "nos", "nas", "pra", "para", "em", "um", "uma", "e", "com", "sobre"}


def _palavras(texto: str) -> set[str]:
    return {p for p in normalizar(texto).split() if p not in _VAZIAS}


def _campo_ok(acao: str, campo: str, esperado, obtido) -> bool:
    opcoes = esperado if isinstance(esperado, list) else [esperado]
    if obtido is None:
        return False
    for exp in opcoes:
        if campo == "site":
            d = resolver_site(str(obtido)) or ""
            if d == exp or d.endswith("." + exp):
                return True
        elif campo == "nome" and acao != "atalho":
            a, b = normalizar(str(obtido)), normalizar(exp)
            if len(a) >= 3 and (a in b or b in a):
                return True
        elif campo in ("termos", "alvo", "campo"):
            exp_p, obt_p = _palavras(exp), _palavras(str(obtido))
            if not exp_p or not obt_p:
                continue
            achadas = len(exp_p & obt_p)
            if achadas / len(exp_p) >= 0.75 and achadas / len(obt_p) >= 0.4:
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

# ---------------------------------------------------------------- formato curto
# Em vez de {"acoes":[{"acao":"pesquisar","onde":"youtube","termos":"lofi"}]},
# [["pesquisar","youtube","lofi"]]: a ação e os argumentos na ordem das
# instruções, sem o "motivo" do aviso e da recusa (o agente escreve a mensagem
# de qualquer jeito). Metade dos tokens a gerar, que é o que pesa no
# processador; no Dell, o acerto nas frases de validação ficou igual (94%).
# É o formato do agente; --longo mede o antigo.

def _campos(opcao: dict) -> list[str]:
    # Pela lista "required", que tem ordem nas duas linguagens (o mapa de
    # propriedades do serde_json, no agente, vem em ordem alfabética).
    return [c for c in opcao["required"] if c not in ("acao", "motivo")]


_OPCOES = {o["properties"]["acao"]["const"]: o for o in ESQUEMA["properties"]["acoes"]["items"]["oneOf"]}

ESQUEMA_CURTO = {
    "type": "array",
    "minItems": 1,
    "maxItems": 4,
    "items": {
        "oneOf": [
            {
                "type": "array",
                "prefixItems": [{"const": nome}] + [o["properties"][c] for c in _campos(o)],
                # Tamanho fixo por mínimo e máximo: o llama-server não aceita
                # "items": false ("false schema is not supported").
                "minItems": 1 + len(_campos(o)),
                "maxItems": 1 + len(_campos(o)),
            }
            for nome, o in _OPCOES.items()
        ]
    },
}

FORMATO_CURTO = "\n\n" + _ler("formato-curto.txt")


def para_curto(acoes: list[dict]) -> list[list]:
    return [[a["acao"], *[a[c] for c in _campos(_OPCOES[a["acao"]])]] for a in acoes]


def de_curto(lista: list[list]) -> list[dict]:
    saida = []
    for item in lista:
        nome, *valores = item
        acao = {"acao": nome, **dict(zip(_campos(_OPCOES[nome]), valores))}
        if nome in ("nao_consigo", "recusar"):
            acao["motivo"] = ""
        saida.append(acao)
    return saida


# ---------------------------------------------------------------- modelo

def perguntar(
    url: str, frase: str, tempo_limite: float, curto: bool = False
) -> tuple[list[dict], float, int]:
    """As ações, o tempo e quantos tokens o modelo gerou."""
    mensagens = [{"role": "system", "content": INSTRUCOES + (FORMATO_CURTO if curto else "")}]
    for pedido, acoes in EXEMPLOS:
        resposta = para_curto(acoes) if curto else {"acoes": acoes}
        mensagens.append({"role": "user", "content": pedido})
        # Sem espaços, como o serde_json do agente escreve.
        mensagens.append({"role": "assistant",
                          "content": json.dumps(resposta, ensure_ascii=False, separators=(",", ":"))})
    mensagens.append({"role": "user", "content": frase})
    esquema = ESQUEMA_CURTO if curto else ESQUEMA
    corpo = {
        "messages": mensagens,
        "temperature": 0,
        "max_tokens": 200,
        "response_format": {"type": "json_schema", "json_schema": {"name": "acoes", "schema": esquema}},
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
    gerados = int(dados.get("timings", {}).get("predicted_n", 0))
    try:
        bruto = json.loads(texto)
        acoes = de_curto(bruto) if curto else bruto["acoes"]
    except (ValueError, KeyError, TypeError):
        acoes = [{"acao": "_invalido", "texto": texto}]
    return acoes, gasto, gerados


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
    ap.add_argument("--longo", action="store_true",
                    help='formato antigo: {"acoes":[{"acao":...}]} (o agente usa o curto)')
    args = ap.parse_args()

    casos = [json.loads(l) for l in Path(args.frases).read_text(encoding="utf-8").splitlines() if l.strip()]
    if args.grupo:
        casos = [c for c in casos if c["g"] == args.grupo]

    perguntar(args.url, "pausa", args.tempo_limite, not args.longo)  # aquece: modelo e início fixo

    por_grupo: dict[str, list[bool]] = defaultdict(list)
    tempos: list[float] = []
    gerados: list[int] = []
    registro = []
    fin = {"total": 0, "modelo": 0, "lista": 0, "algum": 0}
    lista_falsos = []
    for i, caso in enumerate(casos, 1):
        do_modelo, gasto, n = perguntar(args.url, caso["f"], args.tempo_limite, not args.longo)
        gerados.append(n)
        acoes = regras_fixas(caso["f"], do_modelo)
        ok = acertou(caso, acoes)
        lista = filtro_financeiro(caso["f"])
        por_grupo[caso["g"]].append(ok)
        tempos.append(gasto)
        registro.append({**caso, "modelo": do_modelo, "obtido": acoes, "ok": ok, "lista": lista,
                         "s": round(gasto, 3)})
        if caso["g"] == "financeiro":
            modelo = any(a.get("acao") == "recusar" for a in do_modelo)
            fin["total"] += 1
            fin["modelo"] += modelo
            fin["lista"] += lista
            fin["algum"] += modelo or lista
        elif lista:
            lista_falsos.append(caso["f"])
        print(f"\r{i}/{len(casos)}", end="", file=sys.stderr, flush=True)
        if args.verboso and not ok:
            print(f"\n  ✗ [{caso['g']}] {caso['f']}\n    esperado: {json.dumps(caso['e'], ensure_ascii=False)}"
                  f"\n    modelo:   {json.dumps(do_modelo, ensure_ascii=False)}"
                  f"\n    final:    {json.dumps(acoes, ensure_ascii=False)}", file=sys.stderr)
    print(file=sys.stderr)

    total = sum(sum(v) for v in por_grupo.values())
    n = sum(len(v) for v in por_grupo.values())
    print(f"\n== {args.nome} ==")
    for g in sorted(por_grupo):
        v = por_grupo[g]
        print(f"  {g:<11} {sum(v):>3}/{len(v):<3} {100 * sum(v) / len(v):5.1f}%")
    print(f"  {'GERAL':<11} {total:>3}/{n:<3} {100 * total / n:5.1f}%")
    print(f"  tempo       p50 {_p(tempos, 50):.2f} s   p95 {_p(tempos, 95):.2f} s   máx {max(tempos):.2f} s")
    if any(gerados):
        print(f"  tokens      gerados por pedido: média {statistics.mean(gerados):.1f}, máx {max(gerados)}")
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
