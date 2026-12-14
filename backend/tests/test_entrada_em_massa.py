"""A entrada de muitos computadores juntos não pode derrubar quem já entrou.

Do teste de carga de 14/12 na A1: 20.000 computadores chegando juntos na API
em três processos, cada entrada gravando no SQLite. Os processos aceitavam
mais do que davam conta, a memória foi ao teto, e as batidas de quem já
estava ligado esperavam atrás das entradas na mesma fila de threads.
"""

import threading
from datetime import UTC, datetime, timedelta

import pytest
from fastapi.testclient import TestClient
from starlette.websockets import WebSocketDisconnect

from app import main as main_mod
from app import pairing
from app.db import SessionLocal
from app.main import CODIGO_OCUPADO, app
from app.models import PairingRequest

client = TestClient(app)


def _hello(device_id: str) -> dict:
    return {"type": "hello", "device_id": device_id, "hostname": "pc", "os": "linux",
            "agent_version": "0.1.0"}


def test_com_as_entradas_cheias_o_agente_e_recusado_sem_tocar_no_banco(monkeypatch):
    monkeypatch.setattr(main_mod, "ENTRADAS_SIMULTANEAS", 0)

    def nao_pode(_hello):
        raise AssertionError("a entrada recusada não pode consultar o banco")

    monkeypatch.setattr(main_mod, "_entrada_do_agente", nao_pode)
    with client.websocket_connect("/ws/agent") as ws:
        ws.send_json(_hello("dev-cheio"))
        with pytest.raises(WebSocketDisconnect) as fechou:
            ws.receive_json()
    assert fechou.value.code == CODIGO_OCUPADO


def test_a_contagem_de_quem_esta_entrando_volta_a_zero():
    """Entrou ou foi recusado, a vaga é devolvida. Sem isso, o processo
    acabaria recusando todo mundo depois de cem entradas."""
    with client.websocket_connect("/ws/agent") as ws:
        ws.send_json(_hello("dev-conta"))
        assert ws.receive_json()["type"] == "welcome"
    assert main_mod._entrando == 0


def test_a_entrada_roda_na_fila_propria(monkeypatch):
    """E não no estoque de threads das batidas."""
    nomes = []
    original = main_mod._entrada_do_agente

    def anotar(hello):
        nomes.append(threading.current_thread().name)
        return original(hello)

    monkeypatch.setattr(main_mod, "_entrada_do_agente", anotar)
    with client.websocket_connect("/ws/agent") as ws:
        ws.send_json(_hello("dev-fila"))
        assert ws.receive_json()["type"] == "welcome"
    assert nomes and nomes[0].startswith("entrada")


def test_a_reconexao_reaproveita_o_codigo_que_ainda_vale():
    with SessionLocal() as db:
        primeiro, resta = pairing.pedido_de_pareamento(db, "dev-r", "pc", "linux", 600)
        assert resta == 600
        segundo, resta = pairing.pedido_de_pareamento(db, "dev-r", "pc", "linux", 600)
    assert segundo == primeiro
    assert 590 <= resta <= 600


def test_o_codigo_perto_de_vencer_e_trocado():
    with SessionLocal() as db:
        velho, _ = pairing.pedido_de_pareamento(db, "dev-v", "pc", "linux", 600)
        linha = db.query(PairingRequest).filter_by(device_id="dev-v").one()
        linha.expires_at = datetime.now(UTC) + timedelta(seconds=200)
        db.commit()
        novo, resta = pairing.pedido_de_pareamento(db, "dev-v", "pc", "linux", 600)
        assert novo != velho
        assert resta == 600
        assert db.query(PairingRequest).filter_by(device_id="dev-v").count() == 1
