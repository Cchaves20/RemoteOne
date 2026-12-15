"""Quantos logins com senha por segundo o servidor aguenta.

O login confere a senha com bcrypt, que é caro **de propósito** (~200 ms de
processador cada). É o pedido mais caro do servidor, e o que mais sobe de uma
vez quando muita gente abre o app junto. Mede, em degraus de logins por
segundo, o tempo de resposta e o que voltou: 200, 429 (limite de tentativas,
que só conta erros e não deveria aparecer) ou outro.

Usa as contas `carga-login-*` (ver `contas_a1.py criar-login`), com o bcrypt de
verdade, em rodízio.

    python login.py --url https://deskside.com.br --degraus 1,2,4,8 --segundos 30
"""

from __future__ import annotations

import argparse
import asyncio
import collections
import json
import os
import sys
import time

import aiohttp

from contas_a1 import conta_de_login


def percentil(v: list[float], p: float) -> float:
    if not v:
        return 0.0
    v = sorted(v)
    return round(v[min(len(v) - 1, round(p / 100 * (len(v) - 1)))], 1)


async def degrau(cliente, contas, por_segundo: float, segundos: int, indice: list[int]):
    tempos: list[float] = []
    respostas: collections.Counter = collections.Counter()

    async def um(conta):
        inicio = time.perf_counter()
        try:
            async with cliente.post("/api/v1/auth/login",
                                    json={"email": conta["email"], "password": conta["senha"]}) as r:
                await r.read()
                respostas[str(r.status)] += 1
        except Exception as e:  # noqa: BLE001
            respostas[type(e).__name__] += 1
        tempos.append((time.perf_counter() - inicio) * 1000)

    tarefas = []
    fim = time.monotonic() + segundos
    proximo = time.monotonic()
    while time.monotonic() < fim:
        conta = contas[indice[0] % len(contas)]
        indice[0] += 1
        tarefas.append(asyncio.create_task(um(conta)))
        proximo += 1 / por_segundo
        await asyncio.sleep(max(0, proximo - time.monotonic()))
    await asyncio.gather(*tarefas)
    return {
        "por_segundo": por_segundo,
        "pedidos": len(tarefas),
        "respostas": dict(respostas),
        "ms": {"p50": percentil(tempos, 50), "p95": percentil(tempos, 95),
               "p99": percentil(tempos, 99), "max": round(max(tempos), 1) if tempos else 0},
    }


async def principal(args) -> int:
    semente = os.environ.get("CARGA_SEMENTE", "")
    if len(semente) < 32:
        raise SystemExit("sem CARGA_SEMENTE no ambiente")
    contas = [conta_de_login(semente, i) for i in range(args.contas)]
    resultados = []
    indice = [args.inicio]
    prazo = aiohttp.ClientTimeout(total=60)
    async with aiohttp.ClientSession(base_url=args.url, timeout=prazo,
                                     connector=aiohttp.TCPConnector(limit=0)) as cliente:
        for por_segundo in (float(x) for x in args.degraus.split(",")):
            linha = await degrau(cliente, contas, por_segundo, args.segundos, indice)
            resultados.append(linha)
            print(json.dumps(linha, ensure_ascii=False), flush=True)
            ok = linha["respostas"].get("200", 0)
            if ok < linha["pedidos"] * 0.99 or linha["ms"]["p95"] > args.teto_ms:
                print(f"parou em {por_segundo} logins/s", flush=True)
                break
    if args.saida:
        with open(args.saida, "w") as f:
            json.dump({"degraus": resultados}, f, ensure_ascii=False, indent=1)
    return 0


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--url", required=True)
    p.add_argument("--degraus", default="1,2,4,8", help="logins por segundo, nesta máquina")
    p.add_argument("--segundos", type=int, default=30)
    p.add_argument("--contas", type=int, default=200, help="quantas carga-login-* existem")
    p.add_argument("--inicio", type=int, default=0, help="por onde começar o rodízio")
    p.add_argument("--teto-ms", type=float, default=5000)
    p.add_argument("--saida")
    sys.exit(asyncio.run(principal(p.parse_args())))


if __name__ == "__main__":
    main()
