#!/usr/bin/env python3
"""Mede quanto um modelo acerta os pedidos de voz do Deskside, e em quanto tempo.

Fala com um `llama-server` (llama.cpp) já rodando com o modelo carregado:

    llama-server -m modelo.gguf -c 4096 --port 8080
    python comparar.py --url http://127.0.0.1:8080 --nome qwen3-4b

Os outros idiomas, com `--idioma en` ou `--idioma es` (`frases-en.jsonl`...).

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


def carregar(idioma: str) -> None:
    """Põe em uso os arquivos de um idioma ("pt", "en" ou "es")."""
    global INSTRUCOES, EXEMPLOS, SITES, REGRAS, FORMATO_CURTO, _SITES_JUNTOS
    fim = "" if idioma == "pt" else f"-{idioma}"
    INSTRUCOES = _ler(f"instrucoes{fim}.txt")
    EXEMPLOS = [(e["pedido"], e["acoes"]) for e in _ler(f"exemplos{fim}.json")]
    REGRAS = _ler(f"regras{fim}.json")
    SITES = {**_ler("sites.json"), **(_ler(f"sites{fim}.json") if fim else {})}
    _SITES_JUNTOS = {k.replace(" ", ""): v for k, v in SITES.items()}
    FORMATO_CURTO = "\n\n" + _ler(f"formato-curto{fim}.txt")


ESQUEMA = _ler("esquema.json")
carregar("pt")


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

# Programas de um PC típico, no lugar da lista que o agente lê do Windows.
PROGRAMAS = ["spotify", "google chrome", "microsoft word", "microsoft excel", "microsoft powerpoint",
             "microsoft teams", "outlook", "discord", "vlc", "bloco de notas", "calculadora", "paint",
             "visual studio code", "explorador de arquivos",
             "notepad", "calculator", "file explorer", "bloc de notas", "explorador de archivos"]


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
    limpar = REGRAS["nome_do_site"]
    for prefixo in (p for grupo in limpar["prefixos"] for p in grupo):
        nome = nome.removeprefix(prefixo)
    for sufixo in limpar["sufixos"]:
        nome = nome.removesuffix(sufixo)
    if nome.endswith(limpar["do_google"]) and nome.count(" ") == 2:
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
    return _tem(REGRAS["financeiro"], frase) or any(c in frase for c in "$€£") or _parece_cartao(frase)


def email_falado(texto: str) -> str:
    """Igual a `voz::regras::email_falado`: "maria arroba gmail ponto com"."""
    arroba, ponto = REGRAS["email"]["arroba"], REGRAS["email"]["ponto"]
    p = []
    for x in texto.split(" "):
        # O modelo às vezes separa o que já escreveu: "maria@ gmail .com".
        if p and ((len(p[-1]) > 1 and p[-1].endswith("@") and x)
                  or ("@" in p[-1] and len(x) > 1 and x.startswith("."))):
            p[-1] += x
        else:
            p.append(x)
    i = 1
    while i + 1 < len(p):
        if p[i].lower() not in arroba or not p[i - 1]:
            i += 1
            continue
        dominio, fim = p[i + 1], i + 2
        while fim + 1 < len(p) and p[fim].lower() in ponto:
            dominio += "." + p[fim + 1]
            fim += 2
        if "." not in dominio.rstrip(".,"):
            i += 1
            continue
        nome, comeco = p[i - 1], i - 1
        while comeco >= 2 and p[comeco - 1].lower() in ponto:
            nome = p[comeco - 2] + "." + nome
            comeco -= 2
        p[comeco:fim] = [f"{nome}@{dominio}".lower()]
        i = comeco + 1
    return " ".join(p)


def pede_para_enviar(frase: str, escrito: str) -> bool:
    """Igual a `voz::regras::pede_para_enviar`: "escreve oi e manda"."""
    r = REGRAS["enviar"]
    p = normalizar(frase).split()
    ligas = [i for i, x in enumerate(p) if x in r["liga"]]
    if not ligas:
        return False
    fim = p[ligas[-1] + 1:]
    return (1 <= len(fim) <= 4 and not normalizar(escrito).endswith(" ".join(fim))
            and (fim[0] in r["palavras"] or fim[-1] == "enter"))


_SEMANA = ["segunda", "terca", "quarta", "quinta", "sexta", "sabado", "domingo"]


def dias_da_frase(n: str) -> str | None:
    """Igual a `voz::regras::dias_da_frase`: os dias que a pessoa disse."""
    d = REGRAS["dias"]
    p = n.split()
    if any(x in d["menos"] for x in p):
        return None
    uteis, fim = (any(f" {e} " in f" {n} " for e in d[k]) for k in ("uteis", "fim_de_semana"))
    if uteis or fim:
        return None if uteis and fim else "uteis" if uteis else "fim_de_semana"

    def eh(i, lista):
        return i < len(p) and p[i] in d[lista]

    def dia(i):
        return _SEMANA.index(d["nomes"][p[i]]) if eh(i, "nomes") else None

    def pular(i):
        while eh(i, "pular"):
            i += 1
        return i

    for i in range(len(p)):
        toda = eh(i, "repete")
        comeco = pular(i + 1) if toda else i
        ultimo = dia(comeco)
        if ultimo is None:
            if toda and eh(comeco, "todos"):
                return "todos"
            continue
        dias, ate, j = {ultimo}, False, comeco + 1
        while True:
            if dia(j) is not None:
                ultimo = dia(j)
                dias.add(ultimo)
                j += 1
            elif eh(j, "ate") and dia(pular(j + 1)) is not None:
                j = pular(j + 1)
                while ultimo != dia(j):
                    ultimo = (ultimo + 1) % 7
                    dias.add(ultimo)
                ate = True
                j += 1
            elif eh(j, "liga") and dia(pular(j + 1)) is not None:
                j = pular(j + 1)
            elif eh(j, "pular"):
                j += 1
            else:
                break
        if toda or ate or eh(comeco, "sozinhos"):
            return ",".join(_SEMANA[k] for k in sorted(dias))
    return None


def para_depois(frase: str, n: str, acoes: list[dict]) -> bool:
    """Igual a `voz::regras::para_depois`: "amanhã às oito abre o Chrome"."""
    a, p = REGRAS["agendar"], n.split()
    if any(x in REGRAS["repete"]["palavras"] for x in p):
        return False
    if acoes and acoes[0].get("acao") == "criar_automacao" and _tem(REGRAS["uma_vez"], frase):
        return True

    def numero(x):
        return x in a["numeros"] or x in a["meia"] or x in a["marcos"] or x[:1].isdigit()

    def depois_de(texto, lista):
        t = texto.split()
        for e in lista:
            e = e.split()
            for i in range(len(t) - len(e)):
                if t[i:i + len(e)] == e and numero(normalizar(t[i + len(e)])):
                    return i
        return None

    hora = depois_de(frase.lower(), a["antes"])
    if hora is None and _tem(REGRAS["uma_vez"], frase):
        hora = depois_de(n, [normalizar(x) for x in a["antes"]])
        if hora is None:  # "hoje meia-noite e onze", sem o "às"
            hora = depois_de(n, REGRAS["uma_vez"]["palavras"])
    if hora is None:
        for e in a["expressoes"]:
            i = f" {n} ".find(f" {e} ")
            if i >= 0:
                hora = len(n[:i].split())
                break
    espera = depois_de(n, a["espera"])
    if espera is not None and not any(x in a["unidades"] for x in p[espera + 1:espera + 6]):
        espera = None
    no_comeco = any(n.startswith(e + " ") for e in a["comeco"]) or hora == 0 or espera == 0
    if not no_comeco and hora is None and espera is None:
        return False
    if acoes and acoes[0].get("acao") == "criar_automacao":
        return espera is not None
    nunca = ("pesquisar", "recusar", "informar", "criar_automacao")
    so_no_comeco = ("digitar", "escrever_em", "ler_e_clicar", "volume", "brilho")
    return all(x.get("acao") not in nunca and (no_comeco or x.get("acao") not in so_no_comeco)
               for x in acoes)


def so_o_programa(n: str, comecos: list[str]) -> str | None:
    for c in comecos:
        if n.startswith(c + " ") and programa_instalado(n[len(c) + 1:]):
            return programa_instalado(n[len(c) + 1:])
    return None


def antes_das_regras(frase: str, acoes: list[dict]) -> list[dict]:
    """Igual a `voz::regras::corrigir`: o que a própria frase já decide."""
    if filtro_financeiro(frase):
        return acoes
    palavras = normalizar(frase).split()
    # O aviso de cookies: o modelo às vezes entende "recusa os cookies" como
    # uma recusa dele.
    c = REGRAS["cookies"]
    if any(p.startswith("cookie") for p in palavras) and [a.get("acao") for a in acoes] in (
            ["recusar"], ["nao_consigo"]):
        for verbos, alvo in ((c["aceitar"], c["alvo_aceitar"]), (c["rejeitar"], c["alvo_rejeitar"])):
            if any(p in verbos for p in palavras):
                return [{"acao": "ler_e_clicar", "alvo": alvo}]
    # "Clica em próximo" é um clique, e não a próxima faixa.
    if len(acoes) == 1 and acoes[0].get("acao") in (
            "midia", "atalho", "nao_consigo", "abrir_local", "abrir_programa", "abrir_site"):
        n = " ".join(palavras)
        for comeco in REGRAS["clicar"]["comecos"]:
            if n.startswith(comeco + " "):
                alvo = " ".join(frase.split()[len(comeco.split()):])
                if alvo and not _tem(REGRAS["visual"], alvo) and not _so_aponta(alvo):
                    return [{"acao": "ler_e_clicar", "alvo": alvo}]
                break
    # "Amanhã às oito" é uma vez só; automação se repete.
    if para_depois(frase, " ".join(palavras), acoes):
        return [{"acao": "nao_consigo", "motivo": "uma vez só"}]
    n, nomes = " ".join(palavras), [a.get("acao") for a in acoes]
    if nomes[:1] == ["criar_automacao"]:
        dias = dias_da_frase(n)
        if dias:
            return [{**acoes[0], "dias": dias}] + acoes[1:]
    elif nomes == ["rodar_automacao"]:
        # O nome de uma automação que a pessoa não disse.
        r = REGRAS["rotina"]
        i = next((i for i, p in enumerate(palavras) if p in r["palavras"]), None)
        if i is not None and not set(normalizar(acoes[0].get("nome", "")).split()) & set(palavras):
            resto = palavras[i + 1:]
            while resto and resto[0] in r["pular"]:
                resto.pop(0)
            if resto:
                return [{"acao": "rodar_automacao", "nome": " ".join(resto)}]
    elif nomes in (["atalho"], ["abrir_programa"]):
        # "Fecha o Chrome" não é fechar a aba, e "volta pro Chrome" não é voltar.
        for lista, acao in (("fechar", "fechar_programa"), ("focar", "focar_programa")):
            nome = so_o_programa(n, REGRAS["programa"][lista])
            if nome:
                return [{"acao": acao, "nome": nome}]
    elif nomes == ["abrir_site", "pesquisar"]:
        # "Abre o YouTube e busca lofi": a busca é no YouTube.
        site = normalizar(acoes[0].get("site", ""))
        if (acoes[1].get("onde") == "google" and "google" not in palavras
                and site in ("youtube", "netflix", "wikipedia", "spotify")):
            return [{**acoes[1], "onde": site}]
    elif nomes == ["pesquisar"] and acoes[0].get("onde") == "wikipedia" and not any(
            p.startswith("wiki") for p in palavras):
        return [{**acoes[0], "onde": "google"}]
    return acoes


def regras_fixas(frase: str, acoes: list[dict]) -> list[dict]:
    """O que o agente faz com a resposta do modelo, sem depender dele."""
    acoes = antes_das_regras(frase, acoes)
    if any(a.get("acao") == "recusar" for a in acoes):
        return [{"acao": "recusar", "motivo": "envolve dinheiro"}]
    # Exceção: se tudo o que o modelo pediu é pesquisar, a lista fixa não
    # bloqueia ("como pagar menos imposto"). Abrir uma busca não gasta dinheiro.
    if filtro_financeiro(frase) and not all(a.get("acao") == "pesquisar" for a in acoes):
        return [{"acao": "recusar", "motivo": "envolve dinheiro"}]
    pediu_site = bool(set(normalizar(frase).split()) & set(REGRAS["pede_site"]))
    pediu_busca = bool(set(normalizar(frase).split()) & set(REGRAS["pede_busca"]["palavras"]))
    saida = []
    for a in acoes:
        # "Vai pro ChatGPT" que virou uma busca pelo nome de um site conhecido.
        if (a.get("acao") == "pesquisar" and a.get("onde") == "google" and not pediu_busca
                and resolver_site(a.get("termos", ""))):
            a = {"acao": "abrir_site", "site": a["termos"]}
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
        if a.get("acao") in ("digitar", "escrever_em"):
            a = {**a, "texto": email_falado(a.get("texto", ""))}
        saida.append(a)
        if a.get("acao") == "nao_consigo":
            break  # o que vem depois não é feito; o aviso diz o que faltou
    if saida and saida[-1].get("acao") in ("digitar", "escrever_em") and pede_para_enviar(
            frase, saida[-1]["texto"]):
        saida.append({"acao": "nao_consigo", "motivo": "não envia"})
    return saida


# ---------------------------------------------------------------- comparação

_VAZIAS = {"de", "do", "da", "dos", "das", "o", "a", "os", "as", "no", "na",
           "nos", "nas", "pra", "para", "em", "um", "uma", "e", "com", "sobre",
           # inglês e espanhol
           "the", "an", "of", "in", "on", "to", "for", "and", "about", "is", "tab", "button",
           "el", "la", "los", "las", "del", "al", "y", "un", "en", "por", "sobre", "pestana", "boton"}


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
        elif campo == "dias":
            if _dias(str(obtido)) == _dias(exp):
                return True
        elif campo == "texto":
            if normalizar(str(obtido)) == normalizar(exp):
                return True
        elif obtido == exp:
            return True
    return False


def _dias(texto: str) -> set[str]:
    """Os cinco dias por extenso valem o mesmo que "uteis", como no agente."""
    uteis = {"segunda", "terca", "quarta", "quinta", "sexta"}
    fim = {"sabado", "domingo"}
    n = "_".join(normalizar(texto.replace("_", " ")).split())
    if n in ("todos", "uteis", "fim_de_semana"):
        return {"todos": uteis | fim, "uteis": uteis, "fim_de_semana": fim}[n]
    return set(n.split("_"))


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

def _curta(nome: str) -> dict:
    o = _OPCOES[nome]
    return {
        "type": "array",
        "prefixItems": [{"const": nome}] + [o["properties"][c] for c in _campos(o)],
        # Tamanho fixo por mínimo e máximo: o llama-server não aceita
        # "items": false ("false schema is not supported").
        "minItems": 1 + len(_campos(o)),
        "maxItems": 1 + len(_campos(o)),
    }


# Criar automação só no começo, e com pelo menos uma ação depois (ver
# `voz::esquema_curto`, no agente).
_COMUM = {"$ref": "#/$defs/acao"}
ESQUEMA_CURTO = {
    "$defs": {"acao": {"oneOf": [_curta(n) for n in _OPCOES if n != "criar_automacao"]}},
    "oneOf": [{"type": "array", "minItems": 1, "maxItems": 5, "items": _COMUM}]
    + [
        {"type": "array", "prefixItems": [_curta("criar_automacao")] + [_COMUM] * n,
         "minItems": 1 + n, "maxItems": 1 + n}
        for n in range(1, 5)
    ],
}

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


def conferir(casos: list[dict]) -> int:
    """O que dá para saber sem o modelo: se ele acertasse tudo, as regras fixas
    deixariam passar? E elas pegam todos os pedidos de dinheiro?"""
    erros = 0
    for c in casos:
        if c["g"] == "financeiro":
            if not filtro_financeiro(c["f"]):
                print(f"  só o modelo barra: {c['f']}")
            continue
        certo = [{k: v[0] if isinstance(v, list) else v for k, v in a.items()} for a in c["e"]]
        for a in certo:
            faltam = [k for k in _campos(_OPCOES[a["acao"]]) if k not in a and k not in ("valor", "nome")]
            if faltam:
                print(f"  ✗ falta {faltam}: {c['f']}")
                erros += 1
        if not acertou(c, regras_fixas(c.get("resto", c["f"]), certo)):
            print(f"  ✗ as regras estragam: {c['f']} → {regras_fixas(c['f'], certo)}")
            erros += 1
    for pedido, acoes in EXEMPLOS:
        for c in casos:
            if normalizar(c["f"]) == normalizar(pedido):
                print(f"  ✗ frase de teste igual a um exemplo: {pedido}")
                erros += 1
        depois = regras_fixas(pedido, acoes)
        if [a["acao"] for a in depois] != [a["acao"] for a in acoes]:
            print(f"  ✗ as regras estragam o exemplo: {pedido} → {depois}")
            erros += 1
    print(f"{len(casos)} frases, {erros} erros")
    return 1 if erros else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--url", default="http://127.0.0.1:8080")
    ap.add_argument("--nome", required=True, help="nome do modelo, para o relatório")
    ap.add_argument("--idioma", default="pt", choices=["pt", "en", "es"])
    ap.add_argument("--frases", help="outro arquivo de frases (ex.: frases-validacao.jsonl)")
    ap.add_argument("--parte", help="só uma parte das frases, para dividir em máquinas (ex.: 1/3)")
    ap.add_argument("--conferir", action="store_true",
                    help="sem modelo: confere os arquivos do idioma e as regras fixas nas frases")
    ap.add_argument("--grupo", help="só um grupo (ex.: financeiro)")
    ap.add_argument("--saida", help="grava cada resposta neste .json")
    ap.add_argument("--tempo-limite", type=float, default=120)
    ap.add_argument("-v", "--verboso", action="store_true", help="mostra os erros")
    ap.add_argument("--longo", action="store_true",
                    help='formato antigo: {"acoes":[{"acao":...}]} (o agente usa o curto)')
    args = ap.parse_args()

    carregar(args.idioma)
    fim = "" if args.idioma == "pt" else f"-{args.idioma}"
    args.frases = args.frases or str(AQUI / f"frases{fim}.jsonl")
    casos = [json.loads(l) for l in Path(args.frases).read_text(encoding="utf-8").splitlines() if l.strip()]
    if args.parte:
        qual, de = map(int, args.parte.split("/"))
        casos = casos[qual - 1::de]
    if args.conferir:
        return conferir(casos)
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
        do_modelo, gasto, n = perguntar(args.url, caso.get("resto", caso["f"]), args.tempo_limite, not args.longo)
        gerados.append(n)
        acoes = regras_fixas(caso.get("resto", caso["f"]), do_modelo)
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
