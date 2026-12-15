"""Teste de carga da retransmissão de vídeo (TURN).

Cada sessão é o caso mais comum de retransmissão: o **computador** atrás do
TURN (aloca uma porta no coturn) e o **celular** com endereço direto. O
computador manda o vídeo (~1,6 Mbit/s, em quadros de 33 ms) pelo coturn até o
celular, e o celular devolve um fio (~64 kbit/s, o RTCP e a entrada). Cada
sessão ocupa uma porta do coturn, como na prática.

Mede, por degrau: sessões abertas, as que não conseguiram alocar, a perda de
pacotes e o atraso de ida (os dois lados estão na mesma máquina, então o
relógio é o mesmo). A subida para quando a perda passa de `--teto-perda` ou as
falhas de alocação passam de 1%.

    python turn.py --url https://deskside.com.br --semente --degraus 20,50,100 \\
        --segundos 60 --saida resultado-turn.json

Com `--semente`, entra na conta `carga-00000` (ver `contas_a1.py`) para pegar
uma credencial do TURN em `/api/v1/ice-servers`, como o app faz. Para testar com um
coturn local: `--turn 127.0.0.1:3478 --credencial usuario:senha`.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import os
import socket
import statistics
import struct
import sys
import time
import urllib.parse
import urllib.request

from aioice import stun
from aioice.turn import create_turn_endpoint

# O cabeçalho de cada pacote: sessão, sequência e a hora do envio.
CABECALHO = struct.Struct("!IId")


def credencial_do_servidor(url: str, semente: str) -> tuple[tuple[str, int], str, str]:
    """Entra numa conta de carga e pede os servidores ICE, como o app."""
    from contas_a1 import conta

    c = conta(semente, 0)
    pedido = urllib.request.Request(
        url + "/api/v1/auth/login",
        data=json.dumps({"email": c["email"], "password": c["senha"]}).encode(),
        headers={"content-type": "application/json"},
    )
    token = json.load(urllib.request.urlopen(pedido, timeout=30))["access_token"]
    pedido = urllib.request.Request(
        url + "/api/v1/ice-servers", headers={"Authorization": f"Bearer {token}"}
    )
    resposta = json.load(urllib.request.urlopen(pedido, timeout=30))
    servidores = resposta["ice_servers"] if isinstance(resposta, dict) else resposta
    for s in servidores:
        for u in s.get("urls", []):
            if u.startswith("turn:") and "transport=udp" in u:
                hostporta = urllib.parse.urlparse(u.replace("turn:", "turn://")).netloc
                host, porta = hostporta.rsplit(":", 1)
                return (socket.gethostbyname(host), int(porta)), s["username"], s["credential"]
    raise SystemExit("o servidor não entregou um TURN por UDP")


class Medidas:
    def __init__(self) -> None:
        self.enviados = 0
        self.recebidos = 0
        self.atrasos: list[float] = []
        self.falhas: list[str] = []
        self.portas_trocadas = 0

    def zerar(self) -> "Medidas":
        antigo = Medidas()
        antigo.enviados, antigo.recebidos = self.enviados, self.recebidos
        antigo.atrasos, antigo.falhas = self.atrasos, self.falhas
        antigo.portas_trocadas = self.portas_trocadas
        self.enviados, self.recebidos, self.atrasos, self.falhas = 0, 0, [], []
        self.portas_trocadas = 0
        return antigo


MEDIDAS = Medidas()


class Celular(asyncio.DatagramProtocol):
    """O lado direto: recebe o vídeo e conta."""

    def __init__(self) -> None:
        self.mapeado: asyncio.Future = asyncio.get_event_loop().create_future()

    def datagram_received(self, data: bytes, addr) -> None:
        if not self.mapeado.done():
            try:
                msg = stun.parse_message(data)
                self.mapeado.set_result(msg.attributes["XOR-MAPPED-ADDRESS"])
                return
            except Exception:  # noqa: BLE001 - não era a resposta do STUN
                pass
        if len(data) >= CABECALHO.size:
            _, _, enviado = CABECALHO.unpack_from(data)
            MEDIDAS.recebidos += 1
            MEDIDAS.atrasos.append((time.time() - enviado) * 1000)


class Computador(asyncio.DatagramProtocol):
    """O lado atrás do TURN. Aprende o endereço do celular pelo primeiro pacote
    dele, como o ICE faz com um candidato "peer reflexive"."""

    def __init__(self) -> None:
        self.celular: asyncio.Future = asyncio.get_event_loop().create_future()

    def datagram_received(self, data: bytes, addr) -> None:
        if not self.celular.done():
            self.celular.set_result(addr)


async def sessao(numero: int, turn, usuario, senha, kbps: int, pacote: int,
                 parar: asyncio.Event, pronto: asyncio.Event) -> None:
    loop = asyncio.get_running_loop()
    computador = celular_transporte = None
    try:
        # O celular descobre o próprio endereço público pelo STUN do coturn.
        celular_transporte, celular = await loop.create_datagram_endpoint(
            Celular, family=socket.AF_INET, local_addr=("0.0.0.0", 0))
        pedido = stun.Message(message_method=stun.Method.BINDING,
                              message_class=stun.Class.REQUEST)
        for _ in range(5):
            celular_transporte.sendto(bytes(pedido), turn)
            try:
                mapeado = await asyncio.wait_for(asyncio.shield(celular.mapeado), 2)
                break
            except asyncio.TimeoutError:
                continue
        else:
            raise TimeoutError("sem resposta do STUN")

        computador, lado = await asyncio.wait_for(
            create_turn_endpoint(Computador, turn, usuario, senha), 15)
        retransmitido = computador.get_extra_info("sockname")
        interno = computador._TurnTransport__inner_protocol  # noqa: SLF001
        # A permissão do TURN é por IP: amarrar um canal ao endereço do STUN
        # já deixa entrar o que vier do IP do celular, de qualquer porta.
        await interno.send_data(b"\0" * CABECALHO.size, mapeado)
        # O celular manda ao endereço retransmitido, e o computador aprende
        # dali a porta de verdade. Atrás de um NAT que muda de porta a cada
        # destino (o das máquinas do GitHub), ela não é a que o STUN viu, e
        # mandar o vídeo para a do STUN se perde inteiro.
        for _ in range(10):
            celular_transporte.sendto(b"oi", retransmitido)
            try:
                celular_visto = await asyncio.wait_for(asyncio.shield(lado.celular), 1)
                break
            except asyncio.TimeoutError:
                continue
        else:
            raise TimeoutError(
                f"o celular não alcança a porta {retransmitido[1]} do coturn (firewall?)")
        if celular_visto != mapeado:
            MEDIDAS.portas_trocadas += 1
        mapeado = celular_visto
    except Exception as e:  # noqa: BLE001
        MEDIDAS.falhas.append(f"{type(e).__name__}: {e}")
        for t in (computador, celular_transporte):
            if t is not None:
                t.close()
        pronto.set()
        return
    pronto.set()

    # 30 quadros por segundo; cada quadro em pacotes de `pacote` bytes.
    por_quadro = max(1, round(kbps * 1000 / 8 / 30 / pacote))
    volta = 0
    seq = 0
    corpo = b"\x55" * (pacote - CABECALHO.size)
    proximo = time.monotonic()
    try:
        while not parar.is_set():
            for _ in range(por_quadro):
                seq += 1
                await interno.send_data(CABECALHO.pack(numero, seq, time.time()) + corpo, mapeado)
                MEDIDAS.enviados += 1
            volta += 1
            if volta % 4 == 0:  # ~64 kbit/s de volta: RTCP, entrada
                celular_transporte.sendto(b"\x01" * 260, retransmitido)
            proximo += 1 / 30
            espera = proximo - time.monotonic()
            if espera > 0:
                await asyncio.sleep(espera)
            else:
                proximo = time.monotonic()  # atrasado: não acumula rajada
    except Exception as e:  # noqa: BLE001
        if not parar.is_set():
            MEDIDAS.falhas.append(f"envio: {type(e).__name__}: {e}")
    finally:
        computador.close()
        celular_transporte.close()


def percentil(valores: list[float], p: float) -> float:
    if not valores:
        return 0.0
    v = sorted(valores)
    return round(v[min(len(v) - 1, round(p / 100 * (len(v) - 1)))], 1)


async def fatia(args, indice: int, n: int, turn, usuario, senha, fila, barreira) -> None:
    degraus = [int(x) for x in args.degraus.split(",")]
    parar = asyncio.Event()
    tarefas = []
    abertas = 0
    for alvo in degraus:
        meus = len([i for i in range(alvo) if i % n == indice])
        novos = []
        while abertas < meus:
            pronto = asyncio.Event()
            numero = indice + abertas * n
            tarefas.append(asyncio.create_task(sessao(
                numero, turn, usuario, senha, args.kbps, args.pacote, parar, pronto)))
            novos.append(pronto)
            abertas += 1
            await asyncio.sleep(n / args.abertura_por_segundo)
        await asyncio.gather(*(p.wait() for p in novos))
        entrada = MEDIDAS.zerar()
        await asyncio.to_thread(barreira.wait)
        await asyncio.sleep(3)  # os canais novos assentam
        MEDIDAS.zerar()
        await asyncio.sleep(args.segundos)
        m = MEDIDAS.zerar()
        fila.put({"falhas": entrada.falhas + m.falhas, "enviados": m.enviados,
                  "portas_trocadas": entrada.portas_trocadas,
                  "recebidos": m.recebidos, "atrasos": m.atrasos[::10]})
        await asyncio.to_thread(barreira.wait)
        if args._parar.is_set():
            break
    parar.set()
    await asyncio.gather(*tarefas, return_exceptions=True)


def _rodar(args, indice, n, turn, usuario, senha, fila, barreira):
    asyncio.run(fatia(args, indice, n, turn, usuario, senha, fila, barreira))


def principal(args) -> int:
    import multiprocessing

    if args.credencial:
        usuario, senha = args.credencial.rsplit(":", 1)  # o usuário tem ":" (expira:quem)
        host, porta = args.turn.rsplit(":", 1)
        turn = (socket.gethostbyname(host), int(porta))
    else:
        semente = os.environ.get("CARGA_SEMENTE", "")
        if len(semente) < 32:
            raise SystemExit("--semente sem CARGA_SEMENTE no ambiente")
        turn, usuario, senha = credencial_do_servidor(args.url, semente)
    print(f"TURN em {turn[0]}:{turn[1]}", flush=True)

    ctx = multiprocessing.get_context("spawn")
    n = args.processos
    fila = ctx.Queue()
    barreira = ctx.Barrier(n + 1, timeout=7200)
    args._parar = ctx.Event()
    procs = [ctx.Process(target=_rodar, args=(args, i, n, turn, usuario, senha, fila, barreira))
             for i in range(n)]
    for p in procs:
        p.start()

    resultados = []
    for numero, alvo in enumerate(int(x) for x in args.degraus.split(",")):
        barreira.wait()
        print(f"medindo {alvo} sessões", flush=True)
        partes = [fila.get() for _ in range(n)]
        enviados = sum(p["enviados"] for p in partes)
        recebidos = sum(p["recebidos"] for p in partes)
        falhas = [f for p in partes for f in p["falhas"]]
        atrasos = [a for p in partes for a in p["atrasos"]]
        # Pacotes em trânsito na virada da janela podem passar o enviado.
        perda = max(0.0, 1 - recebidos / enviados) if enviados else 1.0
        linha = {
            "sessoes": alvo,
            "falhas_de_alocacao": len(falhas),
            "nat_trocou_a_porta": sum(p["portas_trocadas"] for p in partes),
            "exemplo_de_falha": falhas[0] if falhas else None,
            "mbit_por_segundo": round(recebidos * args.pacote * 8 / args.segundos / 1e6, 1),
            "perda_pct": round(perda * 100, 2),
            "atraso_ms": {"p50": percentil(atrasos, 50), "p95": percentil(atrasos, 95),
                          "p99": percentil(atrasos, 99),
                          "media": round(statistics.mean(atrasos), 1) if atrasos else 0},
        }
        resultados.append(linha)
        print(json.dumps(linha, ensure_ascii=False), flush=True)
        if perda > args.teto_perda or len(falhas) > max(1, alvo * 0.01):
            print(f"parou em {alvo} sessões", flush=True)
            args._parar.set()
        barreira.wait()
        if args._parar.is_set():
            break
    for p in procs:
        p.join(timeout=60)
    if args.saida:
        with open(args.saida, "w") as f:
            json.dump({"degraus": resultados}, f, ensure_ascii=False, indent=1)
    return 0


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--url", default="https://deskside.com.br")
    p.add_argument("--semente", action="store_true",
                   help="credencial do TURN pela conta carga-00000 (CARGA_SEMENTE)")
    p.add_argument("--turn", help="host:porta, com --credencial (teste local)")
    p.add_argument("--credencial", help="usuario:senha do TURN (teste local)")
    p.add_argument("--degraus", default="10,20,40", help="sessões em cada degrau")
    p.add_argument("--segundos", type=int, default=60)
    p.add_argument("--kbps", type=int, default=1600, help="vídeo de cada sessão")
    p.add_argument("--pacote", type=int, default=1200, help="bytes por pacote")
    p.add_argument("--abertura-por-segundo", type=float, default=5)
    p.add_argument("--teto-perda", type=float, default=0.05)
    p.add_argument("--processos", type=int, default=2)
    p.add_argument("--saida")
    args = p.parse_args()
    if not args.credencial and not args.semente:
        p.error("use --semente (servidor de verdade) ou --turn com --credencial")
    sys.exit(principal(args))


if __name__ == "__main__":
    main()
