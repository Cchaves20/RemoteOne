"""A API em vários processos (`app.fatias`), com um Redis de mentira.

O resto da suíte roda com um processo só, que é o padrão. Aqui o processo
finge ser o 0 de 3, e os outros dois existem só pelo que deixam no Redis.
"""

import asyncio
import json

import fakeredis
import fakeredis.aioredis
import pytest
from fastapi.testclient import TestClient
from starlette.websockets import WebSocketDisconnect

from app import fatias, limite, vinculos
from app.config import settings
from app.connections import manager
from app.main import CODIGO_OUTRO_PROCESSO, app
from app.rpc import pending

client = TestClient(app)

# Um id em cada faixa, com 3 processos: 0-5, 6-a, b-f.
DESTE = "0aaa-deste"
DO_1 = "7bbb-do-1"
DO_2 = "cccc-do-2"


@pytest.fixture
def tres_processos(monkeypatch):
    servidor = fakeredis.FakeServer()
    sincrono = fakeredis.FakeRedis(server=servidor, decode_responses=True)
    monkeypatch.setattr(settings, "fatias", 3)
    monkeypatch.setattr(settings, "fatia", 0)

    def novo_assincrono():
        return fakeredis.aioredis.FakeRedis(server=servidor, decode_responses=True)

    fatias.usar(sincrono, None)
    yield sincrono, novo_assincrono
    fatias.usar(None, None)
    pending.ao_faltar = None
    vinculos.ao_esquecer = None
    limite.usar_redis(None)


def test_as_faixas_de_cada_processo():
    # As mesmas que o Caddyfile usa: se as duas contas divergirem, o celular
    # chega a um processo e o computador está noutro.
    assert [fatias.fatia_de(c, 3) for c in "012345"] == [0] * 6
    assert [fatias.fatia_de(c, 3) for c in "6789aA"] == [1] * 6
    assert [fatias.fatia_de(c, 3) for c in "bcdefF"] == [2] * 6
    # Id que não começa por hexadecimal: processo 0, como no Caddy.
    assert fatias.fatia_de("zzz", 3) == 0
    assert fatias.fatia_de("", 3) == 0
    # Com um processo só, tudo é dele.
    assert fatias.fatia_de("f00", 1) == 0


def test_com_um_processo_tudo_e_local_e_o_redis_nao_e_tocado():
    assert not fatias.ativo()
    assert fatias.minha(DO_2)
    # Nenhum cliente configurado: se `online` tocasse o Redis, conectaria em
    # localhost e falharia.
    assert fatias.online([DO_1, DO_2]) == set()


def test_o_agente_de_outro_processo_e_recusado_no_hello(tres_processos):
    with client.websocket_connect("/ws/agent") as ws:
        ws.send_json(
            {"type": "hello", "device_id": DO_2, "hostname": "pc", "os": "linux",
             "agent_version": "0.1.0"}
        )
        with pytest.raises(WebSocketDisconnect) as fechou:
            ws.receive_json()
    assert fechou.value.code == CODIGO_OUTRO_PROCESSO
    assert not manager.is_online(DO_2)


def test_online_junta_os_deste_processo_e_os_dos_outros(tres_processos, monkeypatch):
    sincrono, _ = tres_processos
    sincrono.hset("deskside:online:2", DO_2, json.dumps({"device_id": DO_2}))
    monkeypatch.setattr(manager, "_agents", {DESTE: object()})
    assert fatias.online([DESTE, DO_1, DO_2]) == {DESTE, DO_2}
    assert fatias.esta_online(DO_2)
    assert not fatias.esta_online(DO_1)


def test_sem_redis_os_dos_outros_aparecem_desligados(tres_processos, monkeypatch):
    class Quebrado:
        def pipeline(self, **_):
            raise ConnectionError("redis fora")

    fatias.usar(Quebrado(), None)
    monkeypatch.setattr(manager, "_agents", {DESTE: object()})
    assert fatias.online([DESTE, DO_2]) == {DESTE}


def test_mensagem_ao_agente_de_outro_processo_vai_pelo_canal_dele(tres_processos):
    _, novo = tres_processos

    async def rodar():
        cliente = novo()
        fatias.usar(fatias._s(), cliente)
        ouvinte = cliente.pubsub()
        await ouvinte.subscribe("deskside:fatia:2")
        await ouvinte.get_message(timeout=1)  # a confirmação da inscrição

        # Desligado: nem tenta.
        assert not await fatias.enviar_ao_agente(DO_2, {"type": "x"})

        await cliente.hset("deskside:online:2", DO_2, "{}")
        assert await fatias.enviar_ao_agente(DO_2, {"type": "set_schedule"})
        chegou = await ouvinte.get_message(timeout=1)
        return json.loads(chegou["data"])

    assert asyncio.run(rodar()) == {
        "t": "agente", "d": DO_2, "m": {"type": "set_schedule"}
    }


def test_o_processo_dono_entrega_ao_agente(tres_processos, monkeypatch):
    recebidas = []

    class Agente:
        async def send_json(self, mensagem):
            recebidas.append(mensagem)

    monkeypatch.setattr(manager, "_agents", {DESTE: Agente()})
    corpo = json.dumps({"t": "agente", "d": DESTE, "m": {"type": "run_automation"}})
    asyncio.run(fatias.tratar(corpo))
    assert recebidas == [{"type": "run_automation"}]


def test_a_resposta_que_chega_ao_processo_errado_vai_aos_outros(tres_processos):
    """A automação disparada: o pedido espera num processo, o agente responde
    noutro."""
    sincrono, _ = tres_processos
    pending.ao_faltar = fatias._resposta_sem_dono
    ouvinte = sincrono.pubsub()
    ouvinte.subscribe(fatias.CANAL_TODOS)
    ouvinte.get_message(timeout=1)

    # Ninguém espera este pedido aqui: o aviso sai.
    assert not pending.resolve("pedido-1", {"results": []})
    saiu = json.loads(ouvinte.get_message(timeout=1)["data"])
    assert saiu == {"t": "resposta", "id": "pedido-1", "v": {"results": []}, "de": 0}

    # E do outro lado: quem espera recebe, vindo de outro processo.
    async def esperar():
        request_id, futuro = pending.create()
        await fatias.tratar(
            json.dumps({"t": "resposta", "id": request_id, "v": {"ok": 1}, "de": 1})
        )
        return await asyncio.wait_for(futuro, 1)

    assert asyncio.run(esperar()) == {"ok": 1}


def test_o_que_este_processo_mandou_a_todos_nao_volta_para_ele(tres_processos):
    async def rodar():
        request_id, futuro = pending.create()
        await fatias.tratar(
            json.dumps({"t": "resposta", "id": request_id, "v": 1, "de": 0})
        )
        return futuro.done()

    assert asyncio.run(rodar()) is False


def test_trocar_a_senha_num_processo_apaga_a_memoria_dos_outros(tres_processos):
    vinculos.guardar_sessao({"sub": 7, "tk": "a", "sid": "s"}, vinculos.geracao())
    vinculos.guardar_dono(DESTE, 7, vinculos.geracao())
    assert vinculos.sessao_vale({"sub": 7, "tk": "a", "sid": "s"})

    asyncio.run(fatias.tratar(json.dumps({"t": "vinculos", "u": [7], "d": [], "de": 2})))

    assert not vinculos.sessao_vale({"sub": 7, "tk": "a", "sid": "s"})
    assert not vinculos.sabe(vinculos.dono(DESTE))


def test_gravar_no_banco_avisa_os_outros_processos(tres_processos):
    from conftest import criar_conta

    sincrono, _ = tres_processos
    vinculos.ao_esquecer = fatias._vinculos_mudaram
    ouvinte = sincrono.pubsub()
    ouvinte.subscribe(fatias.CANAL_TODOS)
    ouvinte.get_message(timeout=1)

    criar_conta(client, email="fatias@exemplo.com")

    avisos = []
    while (m := ouvinte.get_message(timeout=0.2)) is not None:
        avisos.append(json.loads(m["data"]))
    assert any(a["t"] == "vinculos" and a["u"] for a in avisos)


def test_o_limite_de_tentativas_conta_o_total_dos_processos(tres_processos):
    """Dois limitadores com o mesmo nome são o mesmo contador, como dois
    processos lendo o mesmo Redis."""
    sincrono, _ = tres_processos
    limite.usar_redis(sincrono)
    deste = limite.Limitador(limiar=2, nome="teste")
    do_outro = limite.Limitador(limiar=2, nome="teste")

    deste.registrar_falha("a@b.c", agora=1000.0)
    do_outro.registrar_falha("a@b.c", agora=1001.0)
    assert deste.falta_esperar("a@b.c", agora=1002.0) > 0
    assert do_outro.falta_esperar("a@b.c", agora=1002.0) > 0

    # Acertar num processo zera para todos.
    do_outro.registrar_acerto("a@b.c")
    assert deste.falta_esperar("a@b.c", agora=1003.0) == 0

    # E a chave some sozinha: nada fica no Redis para sempre.
    deste.registrar_falha("x@y.z", agora=1000.0)
    assert 0 < sincrono.ttl("deskside:limite:teste:x@y.z") <= limite.JANELA_SEGUNDOS


def test_a_contagem_velha_recomeca(tres_processos):
    sincrono, _ = tres_processos
    limite.usar_redis(sincrono)
    lim = limite.Limitador(limiar=1, nome="velha")
    lim.registrar_falha("k", agora=0.0)
    lim.registrar_falha("k", agora=1.0)
    depois = 1.0 + limite.JANELA_SEGUNDOS + 1
    lim.registrar_falha("k", agora=depois)
    assert sincrono.hget("deskside:limite:velha:k", "falhas") == "1"


def test_entrar_e_sair_anota_no_redis(tres_processos):
    sincrono, novo = tres_processos

    async def rodar():
        fatias.usar(sincrono, novo())
        await fatias.entrou(DESTE, {"device_id": DESTE, "hostname": "pc"})
        dentro = sincrono.hget("deskside:online:0", DESTE)
        await fatias.saiu(DESTE)
        return dentro, sincrono.hget("deskside:online:0", DESTE)

    dentro, fora = asyncio.run(rodar())
    assert json.loads(dentro)["hostname"] == "pc"
    assert fora is None


def test_a_subida_apaga_o_que_sobrou_da_vida_anterior(tres_processos, monkeypatch):
    sincrono, novo = tres_processos
    sincrono.hset("deskside:online:0", "0-velho", "{}")
    monkeypatch.setattr(manager, "_agents", {DESTE: object()})

    async def rodar():
        fatias.usar(sincrono, novo())
        await fatias._ressincronizar()

    asyncio.run(rodar())
    assert sincrono.hkeys("deskside:online:0") == [DESTE]
