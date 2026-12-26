"""IA por voz: o servidor confere o plano e repassa ao computador.

Quem entende o pedido é o modelo no computador (testado no agente, em Rust).
Aqui se testa o caminho: a recusa do plano grátis, o repasse do texto e da
confirmação, e as respostas do agente chegando inteiras ao app.
"""

import json
from datetime import UTC, datetime, timedelta

from conftest import criar_conta
from fastapi.testclient import TestClient
from sqlalchemy import select

from app.connections import manager
from app.db import SessionLocal
from app.main import app
from app.models import Automation, Device, User
from app.protocol import parse_client_message
from app.rpc import pending

client = TestClient(app)

PRONTA = {"estado": "pronta"}


def _conta(email: str, gratis: bool = False) -> tuple[dict, int]:
    tokens = criar_conta(client, email=email)
    with SessionLocal() as db:
        user = db.scalar(select(User).where(User.email == email))
        if gratis:
            user.plano_ate = datetime.now(UTC) - timedelta(seconds=1)
        uid = user.id
        db.commit()
    return {"Authorization": f"Bearer {tokens['access_token']}"}, uid


def _computador(user_id: int, device_id: str) -> None:
    with SessionLocal() as db:
        db.add(
            Device(
                device_id=device_id,
                user_id=user_id,
                name=device_id,
                os="windows",
                hostname=device_id,
            )
        )
        db.commit()


class Agente:
    """Responde na hora, como o agente responderia."""

    def __init__(self, resultado: dict | None = None):
        self.enviados: list[dict] = []
        self.resultado = resultado or {"desfecho": "feito", "mensagem": "Pausando"}

    async def send_json(self, message: dict) -> None:
        self.enviados.append(message)
        tipo = message.get("type")
        if tipo in ("voz_info", "ativar_voz"):
            estado = (
                {"estado": "baixando", "feito": 0, "total": 10} if tipo == "ativar_voz" else PRONTA
            )
            pending.resolve(message["request_id"], {"voz": estado})
        elif tipo == "comando_de_voz":
            pending.resolve(message["request_id"], dict(self.resultado))


def _com_agente(device_id: str, agente: Agente, fazer):
    manager.register(device_id, agente)
    try:
        return fazer()
    finally:
        manager.unregister(device_id, agente)


def test_protocolo_aceita_as_respostas_do_agente():
    r = parse_client_message(
        {
            "type": "resultado_de_voz",
            "request_id": "r1",
            "desfecho": "confirmar",
            "mensagem": "Confirmar: Fechando chrome?",
            "confirmacao": "abc123",
        }
    )
    assert r.confirmacao == "abc123"
    e = parse_client_message(
        {"type": "estado_da_voz", "request_id": "r2", "voz": {"estado": "pronta"}}
    )
    assert e.voz == {"estado": "pronta"}


def test_desfecho_desconhecido_e_recusado():
    import pytest

    with pytest.raises(ValueError):
        parse_client_message(
            {"type": "resultado_de_voz", "request_id": "r", "desfecho": "apagar", "mensagem": ""}
        )


def test_pedido_vai_ao_computador_e_a_resposta_volta():
    headers, uid = _conta("voz1@example.com")
    _computador(uid, "dev-voz-1")
    agente = Agente({"desfecho": "aviso", "mensagem": "Não consigo fazer isso com precisão."})
    resp = _com_agente(
        "dev-voz-1",
        agente,
        lambda: client.post(
            "/api/v1/devices/dev-voz-1/voz", json={"texto": "clica no botão azul"}, headers=headers
        ),
    )
    assert resp.status_code == 200, resp.text
    assert resp.json()["desfecho"] == "aviso"
    (enviado,) = agente.enviados
    assert enviado["type"] == "comando_de_voz"
    assert enviado["texto"] == "clica no botão azul"
    assert "confirmar" not in enviado


def test_o_idioma_do_app_chega_ao_computador():
    headers, uid = _conta("voz-idioma@example.com")
    _computador(uid, "dev-voz-idioma")
    agente = Agente({"desfecho": "feito", "mensagem": "Opening spotify"})
    base = "/api/v1/devices/dev-voz-idioma/voz"

    def fazer():
        client.get(f"{base}?idioma=en", headers=headers)
        client.post(f"{base}/ativar?idioma=es", headers=headers)
        client.post(f"{base}/preparar?idioma=en", headers=headers)
        client.post(base, json={"texto": "open spotify", "idioma": "en"}, headers=headers)
        return client.post(base, json={"texto": "x", "idioma": "xx"}, headers=headers)

    assert _com_agente("dev-voz-idioma", agente, fazer).status_code == 422
    assert [m["idioma"] for m in agente.enviados] == ["en", "es", "en", "en"]


def test_automacao_proposta_chega_ao_app():
    headers, uid = _conta("voz-proposta@example.com")
    _computador(uid, "dev-voz-proposta")
    proposta = {
        "name": "desligar às 18h",
        "steps": [{"kind": "power", "action": "shutdown"}],
        "schedule_time": "18:00",
        "schedule_days": [],
    }
    r = parse_client_message(
        {
            "type": "resultado_de_voz",
            "request_id": "r",
            "desfecho": "automacao",
            "mensagem": "Criar a automação?",
            "automacao": proposta,
        }
    )
    agente = Agente(r.model_dump(exclude={"type", "request_id"}))
    corpo = {"texto": "todo dia às 18h desliga o computador", "cria_automacao": True}
    resp = _com_agente(
        "dev-voz-proposta",
        agente,
        lambda: client.post(
            "/api/v1/devices/dev-voz-proposta/voz", json=corpo, headers=headers
        ),
    )
    assert resp.json()["desfecho"] == "automacao"
    assert agente.enviados[0]["cria_automacao"] is True
    # O que a IA monta tem de ser aceito, como está, por quem salva.
    salva = client.post(
        "/api/v1/automations",
        json={**resp.json()["automacao"], "device_id": "dev-voz-proposta"},
        headers=headers,
    )
    assert salva.status_code == 201, salva.text
    assert salva.json()["schedule_time"] == "18:00"


def test_automacoes_da_conta_vao_junto_e_o_ditado_vai_marcado():
    headers, uid = _conta("voz-auto@example.com")
    _computador(uid, "dev-voz-auto")
    _computador(uid, "dev-voz-outro")
    passos = [{"type": "media", "action": "play_pause"}]
    with SessionLocal() as db:
        for nome, onde in [
            ("Modo Reunião", ""),
            ("Só neste", "dev-voz-auto"),
            ("De outro computador", "dev-voz-outro"),
        ]:
            db.add(
                Automation(
                    automation_id=f"a-{nome}",
                    user_id=uid,
                    name=nome,
                    steps=json.dumps(passos),
                    device_id=onde,
                )
            )
        db.commit()
    agente = Agente()
    resp = _com_agente(
        "dev-voz-auto",
        agente,
        lambda: client.post(
            "/api/v1/devices/dev-voz-auto/voz",
            json={"texto": "roda a automação modo reunião"},
            headers=headers,
        ),
    )
    assert resp.status_code == 200, resp.text
    nomes = [a["nome"] for a in agente.enviados[0]["automacoes"]]
    assert nomes == ["Modo Reunião", "Só neste"]
    assert agente.enviados[0]["automacoes"][0]["passos"] == passos
    assert "ditado" not in agente.enviados[0]

    agente = Agente()
    _com_agente(
        "dev-voz-auto",
        agente,
        lambda: client.post(
            "/api/v1/devices/dev-voz-auto/voz",
            json={"texto": " e depois a gente vê", "ditado": True},
            headers=headers,
        ),
    )
    (enviado,) = agente.enviados
    assert enviado["ditado"] is True
    # O espaço do começo fica: é o que separa a frase da anterior.
    assert enviado["texto"] == " e depois a gente vê"
    assert "automacoes" not in enviado


def test_confirmacao_repassa_o_codigo():
    headers, uid = _conta("voz2@example.com")
    _computador(uid, "dev-voz-2")
    agente = Agente()
    resp = _com_agente(
        "dev-voz-2",
        agente,
        lambda: client.post(
            "/api/v1/devices/dev-voz-2/voz", json={"confirmar": "abc123"}, headers=headers
        ),
    )
    assert resp.status_code == 200, resp.text
    assert agente.enviados[0]["confirmar"] == "abc123"


def test_pedido_vazio_nem_sai_do_servidor():
    headers, uid = _conta("voz3@example.com")
    _computador(uid, "dev-voz-3")
    agente = Agente()
    resp = _com_agente(
        "dev-voz-3",
        agente,
        lambda: client.post("/api/v1/devices/dev-voz-3/voz", json={"texto": "  "}, headers=headers),
    )
    assert resp.status_code == 422
    assert agente.enviados == []


def test_plano_gratis_nao_usa_nem_baixa():
    """A trava é no servidor: o app esconder o botão é só apresentação."""
    headers, uid = _conta("voz4@example.com", gratis=True)
    _computador(uid, "dev-voz-4")
    agente = Agente()

    def pedir():
        return (
            client.post("/api/v1/devices/dev-voz-4/voz", json={"texto": "pausa"}, headers=headers),
            client.post("/api/v1/devices/dev-voz-4/voz/ativar", headers=headers),
        )

    pedido, ativar = _com_agente("dev-voz-4", agente, pedir)
    assert pedido.status_code == 402
    assert "IA por voz" in pedido.json()["detail"]
    assert ativar.status_code == 402
    assert agente.enviados == []


def test_estado_e_livre_para_o_app_desenhar_o_botao():
    """Até quem está no grátis pergunta o estado: é o que mostra o convite."""
    headers, uid = _conta("voz5@example.com", gratis=True)
    _computador(uid, "dev-voz-5")
    resp = _com_agente(
        "dev-voz-5", Agente(), lambda: client.get("/api/v1/devices/dev-voz-5/voz", headers=headers)
    )
    assert resp.status_code == 200, resp.text
    assert resp.json() == {"voz": PRONTA}


def test_ativar_responde_o_estado_do_download():
    headers, uid = _conta("voz6@example.com")
    _computador(uid, "dev-voz-6")
    resp = _com_agente(
        "dev-voz-6",
        Agente(),
        lambda: client.post("/api/v1/devices/dev-voz-6/voz/ativar", headers=headers),
    )
    assert resp.status_code == 200, resp.text
    assert resp.json()["voz"]["estado"] == "baixando"


def test_computador_de_outra_conta():
    headers, _ = _conta("voz7@example.com")
    _, outro = _conta("voz8@example.com")
    _computador(outro, "dev-voz-8")
    resp = client.post("/api/v1/devices/dev-voz-8/voz", json={"texto": "pausa"}, headers=headers)
    assert resp.status_code == 404


def test_computador_desligado():
    headers, uid = _conta("voz9@example.com")
    _computador(uid, "dev-voz-9")
    resp = client.post("/api/v1/devices/dev-voz-9/voz", json={"texto": "pausa"}, headers=headers)
    assert resp.status_code == 503


def test_preparar_avisa_o_computador_e_e_pago():
    headers, uid = _conta("voz10@example.com")
    _computador(uid, "dev-voz-10")
    agente = Agente()
    resp = _com_agente(
        "dev-voz-10",
        agente,
        lambda: client.post("/api/v1/devices/dev-voz-10/voz/preparar", headers=headers),
    )
    assert resp.status_code == 204, resp.text
    assert agente.enviados == [{"type": "preparar_voz", "idioma": "pt"}]

    gratis, uid2 = _conta("voz11@example.com", gratis=True)
    _computador(uid2, "dev-voz-11")
    resp = client.post("/api/v1/devices/dev-voz-11/voz/preparar", headers=gratis)
    assert resp.status_code == 402
