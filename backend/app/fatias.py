"""A API em mais de um processo: cada computador mora num deles.

## Por quê

Um processo Python usa um núcleo. No teste de carga de 13/12 na A1, era ele
que parava a entrada em massa (~13.000 computadores chegando juntos) e os
celulares de tela aberta (~1.500), com os outros núcleos sobrando.

## Como

O servidor roda em `settings.fatias` processos (`DESKSIDE_FATIAS`), e cada
computador pertence a um, pelo primeiro caractere do `device_id` (ver
`fatia_de`). O Caddy faz a mesma conta pela URL e manda para o processo dono
**tudo** o que é daquele computador: a conexão do agente (`/ws/agent?d=...`), a
tela aberta (`/ws/viewer/{id}`) e as perguntas do celular
(`/api/v1/devices/{id}/...`). Por isso o caminho que pesa - celular ↔
computador - continua inteiro dentro de um processo, na memória, como sempre
foi: nada de Redis no meio de cada pergunta.

O resto (login, lista de computadores, automações) vai para qualquer processo,
e o pouco que cruza de um para outro passa pelo Redis:

- **Quem está online** (`entrou`, `saiu`, `online`), para a lista de
  computadores do app, que mostra aparelhos de vários processos.
- **Mensagens a um agente de outro processo** (`enviar_ao_agente`): a agenda
  de uma automação editada, uma automação disparada.
- **Respostas que voltam ao processo errado**: a automação disparada espera a
  resposta no processo que recebeu o pedido, e o agente responde no dele.
- **A memória de `app.vinculos`**: trocar a senha num processo precisa apagar
  o que os outros sabem da sessão velha.
- **O limite de tentativas** (`app.limite`), que precisa contar o total.

## Com um processo só

`fatias = 1` é o padrão, e aí nada aqui toca o Redis: tudo responde pela
memória deste processo, exatamente como antes. Os testes e o servidor local
rodam assim.

## Agentes antigos

Os que não mandam `?d=` caem em qualquer processo. O errado recusa no `hello`
(`minha`), e o agente tenta de novo; o Caddy reparte as tentativas entre os
processos, então em poucas voltas ele acha o seu. Dura só até o agente se
atualizar sozinho.
"""

from __future__ import annotations

import asyncio
import json
import logging
import time

import redis
import redis.asyncio as aioredis

from app.config import settings

logger = logging.getLogger("deskside.fatias")

CANAL_TODOS = "deskside:todos"


def _canal(fatia: int) -> str:
    return f"deskside:fatia:{fatia}"


def _chave_online(fatia: int) -> str:
    return f"deskside:online:{fatia}"


def total() -> int:
    return max(1, settings.fatias)


def esta() -> int:
    return settings.fatia


def ativo() -> bool:
    """Mais de um processo? Só aí o Redis entra."""
    return total() > 1


def fatia_de(device_id: str, n: int | None = None) -> int:
    """O processo dono deste computador.

    O primeiro caractere do `device_id`, lido como hexadecimal (o agente gera
    um UUID, então os 16 valores aparecem igualmente), repartido em faixas: com
    3 processos, `0-5`, `6-a` e `b-f`. O Caddyfile repete essas faixas, e as
    duas contas precisam bater.

    Um id que não começa por hexadecimal (nenhum agente gera, mas o id vem de
    fora) vai para o processo 0, e o Caddy faz o mesmo.
    """
    n = total() if n is None else n
    if n <= 1 or not device_id:
        return 0
    try:
        valor = int(device_id[0], 16)
    except ValueError:
        return 0
    return valor * n // 16


def minha(device_id: str) -> bool:
    return not ativo() or fatia_de(device_id) == esta()


# --- os clientes do Redis ------------------------------------------------------

_sincrono: redis.Redis | None = None
_assincrono: aioredis.Redis | None = None


def _s() -> redis.Redis:
    global _sincrono
    if _sincrono is None:
        _sincrono = redis.Redis.from_url(
            settings.redis_url,
            decode_responses=True,
            socket_timeout=2,
            socket_connect_timeout=2,
        )
    return _sincrono


def _a() -> aioredis.Redis:
    global _assincrono
    if _assincrono is None:
        _assincrono = aioredis.Redis.from_url(
            settings.redis_url,
            decode_responses=True,
            socket_connect_timeout=2,
        )
    return _assincrono


def usar(sincrono: redis.Redis | None, assincrono: aioredis.Redis | None) -> None:
    """Troca os clientes (os testes usam um Redis de mentira)."""
    global _sincrono, _assincrono
    _sincrono, _assincrono = sincrono, assincrono


_ultimo_aviso = 0.0


def _reclamar(o_que: str) -> None:
    """Anota que o Redis falhou, no máximo uma vez a cada 30 s.

    Com o Redis fora, cada pedido que precisa dele falharia e anotaria: o
    diário viraria uma parede da mesma linha.
    """
    global _ultimo_aviso
    agora = time.monotonic()
    if agora - _ultimo_aviso > 30:
        _ultimo_aviso = agora
        logger.exception("redis falhou (%s); seguindo com o que este processo sabe", o_que)


# --- quem está online ----------------------------------------------------------


#: Entradas e saídas esperando ir ao Redis: `(device_id, info)`, com `info`
#: `None` na saída. Uma fila, e não uma ida ao Redis por computador: na chegada
#: em massa (milhares juntos), uma ida por computador esgotava as conexões com
#: o Redis ("Too many connections", medido aqui com 600 computadores), e as
#: saídas que falhavam deixavam computadores desligados aparecendo ligados.
#: Na fila, quem escreve (`_escrever_presencas`) leva centenas numa ida só, e
#: na ordem em que aconteceram.
_fila: asyncio.Queue | None = None
_LOTE = 500
#: Uma escrita falhou e o Redis pode estar errado: reescrever tudo na próxima.
_refazer = False


async def entrou(device_id: str, info: dict) -> None:
    """Anota que este computador está ligado neste processo."""
    await _anotar(device_id, json.dumps(info))


async def saiu(device_id: str) -> None:
    await _anotar(device_id, None)


async def _anotar(device_id: str, info: str | None) -> None:
    if not ativo():
        return
    if _fila is not None:
        _fila.put_nowait((device_id, info))
        return
    # Sem a fila (fora do servidor, nos testes): direto.
    await _gravar([(device_id, info)])


async def _gravar(lote: list[tuple[str, str | None]]) -> None:
    chave = _chave_online(esta())
    async with _a().pipeline(transaction=False) as p:
        for device_id, info in lote:
            if info is None:
                p.hdel(chave, device_id)
            else:
                p.hset(chave, device_id, info)
        await p.execute()


async def _escrever_presencas() -> None:
    global _refazer
    while True:
        lote = [await _fila.get()]
        while len(lote) < _LOTE and not _fila.empty():
            lote.append(_fila.get_nowait())
        try:
            if _refazer:
                # O que estava na fila já está na memória: a reescrita cobre.
                await _ressincronizar()
                _refazer = False
            else:
                await _gravar(lote)
        except asyncio.CancelledError:
            raise
        except Exception:  # noqa: BLE001 - presença é melhor esforço
            _reclamar("presença")
            _refazer = True
            await asyncio.sleep(1)


def online(device_ids: list[str]) -> set[str]:
    """Quais destes computadores estão ligados, em qualquer processo.

    Os deste processo pela memória (que é a fonte da verdade deles); os dos
    outros pelo Redis, uma consulta por processo. Sem Redis, os dos outros
    aparecem desligados - o mesmo que o app mostraria com o servidor fora.
    """
    from app.connections import manager

    locais = {d for d in device_ids if minha(d) and manager.is_online(d)}
    if not ativo():
        return locais
    por_fatia: dict[int, list[str]] = {}
    for d in device_ids:
        if not minha(d):
            por_fatia.setdefault(fatia_de(d), []).append(d)
    if not por_fatia:
        return locais
    try:
        with _s().pipeline(transaction=False) as p:
            for fatia, ids in por_fatia.items():
                p.hmget(_chave_online(fatia), ids)
            respostas = p.execute()
    except Exception:  # noqa: BLE001
        _reclamar("online")
        return locais
    for ids, valores in zip(por_fatia.values(), respostas, strict=True):
        locais.update(d for d, v in zip(ids, valores, strict=True) if v is not None)
    return locais


def esta_online(device_id: str) -> bool:
    return device_id in online([device_id])


def agentes(device_ids: list[str], locais: list[dict]) -> list[dict]:
    """Os dados de conexão destes computadores, em qualquer processo.

    `locais` são os deste processo (do `AgentRegistry`). Dos outros, vale o que
    foi anotado na entrada: o `last_seen` lá é o da conexão, não o da última
    batida - escrever no Redis a cada batida de cada computador seria trabalho
    à toa para um campo que ninguém usa.
    """
    if not ativo():
        return locais
    outros = [d for d in device_ids if not minha(d)]
    if not outros:
        return locais
    try:
        with _s().pipeline(transaction=False) as p:
            for d in outros:
                p.hget(_chave_online(fatia_de(d)), d)
            valores = p.execute()
    except Exception:  # noqa: BLE001
        _reclamar("agentes")
        return locais
    return locais + [json.loads(v) for v in valores if v is not None]


# --- mensagens entre processos -------------------------------------------------


async def enviar_ao_agente(device_id: str, mensagem: dict) -> bool:
    """`manager.send_to_agent`, para um computador de qualquer processo.

    Devolve se o agente está ligado (e portanto se a mensagem foi). Para um de
    outro processo, a mensagem vai pelo canal daquele processo, que a entrega.
    """
    from app.connections import manager

    if minha(device_id):
        return await manager.send_to_agent(device_id, mensagem)
    fatia = fatia_de(device_id)
    try:
        if not await _a().hexists(_chave_online(fatia), device_id):
            return False
        corpo = json.dumps({"t": "agente", "d": device_id, "m": mensagem})
        return await _a().publish(_canal(fatia), corpo) > 0
    except Exception:  # noqa: BLE001
        _reclamar("enviar_ao_agente")
        return False


def avisar_todos(mensagem: dict) -> None:
    """Manda a todos os processos (inclusive este, que ignora o que é dele)."""
    if not ativo():
        return
    try:
        _s().publish(CANAL_TODOS, json.dumps({**mensagem, "de": esta()}))
    except Exception:  # noqa: BLE001
        _reclamar("avisar_todos")


def _resposta_sem_dono(request_id: str, valor) -> None:
    """O agente respondeu um pedido que não foi feito aqui: vai para os outros."""
    avisar_todos({"t": "resposta", "id": request_id, "v": valor})


def _vinculos_mudaram(users: set, devices: set) -> None:
    avisar_todos({"t": "vinculos", "u": sorted(users), "d": sorted(devices)})


async def tratar(bruto: str) -> None:
    """Uma mensagem que chegou pelo Redis."""
    from app import vinculos
    from app.connections import manager
    from app.rpc import pending

    try:
        mensagem = json.loads(bruto)
    except (TypeError, ValueError):
        return
    tipo = mensagem.get("t")
    if tipo == "agente":
        try:
            await manager.send_to_agent(mensagem["d"], mensagem["m"])
        except Exception:  # noqa: BLE001 - o agente caiu no meio; ele reconecta
            logger.info("mensagem de outro processo não chegou a %s", mensagem.get("d"))
    elif mensagem.get("de") == esta():
        return  # o que este processo mandou a todos já valeu aqui
    elif tipo == "resposta":
        pending.resolve(mensagem["id"], mensagem.get("v"), avisar=False)
    elif tipo == "vinculos":
        vinculos.esquecer(set(mensagem.get("u", [])), set(mensagem.get("d", [])))


async def _ressincronizar() -> None:
    """Reescreve no Redis quem está ligado aqui.

    Na subida a lista está vazia, e isso apaga o que sobrou da vida anterior
    deste processo. Numa reconexão com o Redis (ele reiniciou e perdeu tudo),
    devolve os que continuaram ligados.
    """
    from app.agents import registry
    from app.connections import manager

    mapa = {}
    for d in manager.ligados():
        info = registry.get(d)
        mapa[d] = json.dumps(info.as_dict() if info else {"device_id": d})
    async with _a().pipeline(transaction=True) as p:
        p.delete(_chave_online(esta()))
        if mapa:
            p.hset(_chave_online(esta()), mapping=mapa)
        await p.execute()


async def _ouvir() -> None:
    espera = 1.0
    while True:
        try:
            canal = _a().pubsub()
            await canal.subscribe(_canal(esta()), CANAL_TODOS)
            await _ressincronizar()
            espera = 1.0
            async for mensagem in canal.listen():
                if mensagem.get("type") == "message":
                    await tratar(mensagem["data"])
        except asyncio.CancelledError:
            raise
        except Exception:  # noqa: BLE001 - o Redis volta; até lá, só o local
            _reclamar("ouvir")
            await asyncio.sleep(espera)
            espera = min(espera * 2, 30.0)


def subir() -> list[asyncio.Task]:
    """Liga as pontes com os outros processos. Nada com um processo só."""
    global _fila
    if not ativo():
        return []
    from app import limite, vinculos
    from app.rpc import pending

    pending.ao_faltar = _resposta_sem_dono
    vinculos.ao_esquecer = _vinculos_mudaram
    limite.usar_redis(_s())
    _fila = asyncio.Queue()
    logger.info("processo %s de %s", esta(), total())
    return [asyncio.create_task(_ouvir()), asyncio.create_task(_escrever_presencas())]
