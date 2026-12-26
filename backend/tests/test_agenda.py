"""O agendamento das automações, e o caminho até o computador.

O recurso só tem sentido se funcionar **sem o celular por perto**: "18:00" não
pode depender de o telefone estar ligado, destravado e com o app aberto naquele
minuto. Por isso a agenda é empurrada ao agente, que dispara sozinho.

O que se testa aqui é a validação do horário e a entrega da agenda — o disparo
em si mora no agente, em Rust, e é testado lá.
"""

import json

from conftest import criar_conta
from fastapi.testclient import TestClient
from sqlalchemy import select

from app.connections import manager
from app.db import SessionLocal
from app.main import app
from app.models import Device, User

client = TestClient(app)


class AgenteFalso:
    def __init__(self):
        self.enviados = []

    async def send_json(self, message):
        self.enviados.append(message)

    def agendas(self):
        return [m for m in self.enviados if m.get("type") == "set_schedule"]


def _conta(email: str) -> tuple[dict, int]:
    """Uma conta com um computador já pareado.

    O computador vem junto porque agendar exige um: quem guarda a agenda é a
    máquina. Sem ele, todo teste daqui teria de parear antes de qualquer coisa.
    """
    tokens = criar_conta(client, email=email)
    with SessionLocal() as db:
        uid = db.scalar(select(User.id).where(User.email == email))
    _parear(uid, _padrao(email))
    return {"Authorization": f"Bearer {tokens['access_token']}"}, uid


def _padrao(email: str) -> str:
    """O identificador do computador que cada conta ganha de brinde."""
    return f"dev-{email.split('@')[0]}"


def _parear(uid: int, device_id: str) -> None:
    with SessionLocal() as db:
        db.add(
            Device(
                device_id=device_id,
                user_id=uid,
                name="pc",
                os="windows",
                hostname="pc",
            )
        )
        db.commit()


def _criar(headers, email="", **corpo):
    base = {
        "name": "Fim de expediente",
        "steps": [{"kind": "close_all"}],
        # O computador de brinde da conta, quando o teste não escolhe outro.
        "device_id": _padrao(email) if email else "",
    }
    return client.post("/api/v1/automations", json={**base, **corpo}, headers=headers)


# --- validação do horário ----------------------------------------------------


def test_horario_normalizado_para_dois_digitos():
    """O agente compara texto com texto: "8:5" nunca casaria com "08:05"."""
    headers, _ = _conta("ag1@example.com")
    resp = _criar(headers, "ag1@example.com", schedule_time="8:5")
    assert resp.status_code == 201, resp.text
    assert resp.json()["schedule_time"] == "08:05"


def test_horario_impossivel_e_recusado():
    """Recusar aqui é a única chance: uma automação com horário inválido não
    dispara nunca, e não há tela onde esse erro apareça — ele só existiria às
    25h, que não chegam."""
    headers, _ = _conta("ag2@example.com")
    em = "ag2@example.com"
    assert _criar(headers, em, schedule_time="25:00").status_code == 422
    assert _criar(headers, em, schedule_time="18h").status_code == 422
    assert _criar(headers, em, schedule_time="18:60").status_code == 422


def test_dias_sem_horario_nao_agendam_nada():
    headers, _ = _conta("ag3@example.com")
    assert _criar(headers, "ag3@example.com", schedule_days=[0, 1]).status_code == 422


def test_dia_fora_da_semana_e_repetido():
    headers, _ = _conta("ag4@example.com")
    em = "ag4@example.com"
    assert _criar(headers, em, schedule_time="18:00", schedule_days=[7]).status_code == 422
    assert (
        _criar(headers, em, schedule_time="18:00", schedule_days=[1, 1]).status_code
        == 422
    )


def test_agendar_sem_computador_e_recusado():
    """A pior forma de falhar que este recurso tem: a automação aparece agendada
    na tela, o app diz que salvou, e às 18h não acontece nada.

    Quem guarda a agenda é o computador. Com "escolher na hora" não há a quem
    mandá-la — e "escolher na hora" pressupõe alguém ali para escolher, que é
    justamente quem não está quando o agendamento importa.
    """
    headers, _ = _conta("ag12@example.com")
    resp = _criar(headers, schedule_time="18:00")
    assert resp.status_code == 422, resp.text


def test_sem_agendamento_continua_valendo():
    """A automação de toque não pode ter virado obrigatoriamente agendada."""
    headers, _ = _conta("ag5@example.com")
    resp = _criar(headers)
    assert resp.status_code == 201
    assert resp.json()["schedule_time"] == ""


# --- a agenda chegando ao computador -----------------------------------------


def test_criar_agendada_empurra_a_agenda_ao_computador():
    headers, uid = _conta("ag6@example.com")
    _parear(uid, "dev-ag-1")
    agente = AgenteFalso()
    manager.register("dev-ag-1", agente)
    try:
        assert _criar(
            headers,
            device_id="dev-ag-1",
            schedule_time="18:00",
            schedule_days=[0, 1, 2, 3, 4],
        ).status_code == 201

        agendas = agente.agendas()
        assert agendas, "o computador não recebeu a agenda"
        itens = agendas[-1]["items"]
        assert len(itens) == 1
        assert itens[0]["time"] == "18:00"
        assert itens[0]["days"] == [0, 1, 2, 3, 4]
        # Os passos vão junto: o agente dispara sozinho, então precisa saber o
        # que fazer sem perguntar a ninguém.
        assert itens[0]["steps"] == [{"kind": "close_all"}]
    finally:
        manager.unregister("dev-ag-1", agente)


def test_apagar_a_automacao_esvazia_a_agenda():
    """O agente só sabe o que lhe contaram. Sem este reenvio, a automação
    apagada continuaria disparando no computador para sempre."""
    headers, uid = _conta("ag7@example.com")
    _parear(uid, "dev-ag-2")
    agente = AgenteFalso()
    manager.register("dev-ag-2", agente)
    try:
        criada = _criar(
            headers, device_id="dev-ag-2", schedule_time="18:00"
        ).json()
        client.delete(f"/api/v1/automations/{criada['id']}", headers=headers)

        assert agente.agendas()[-1]["items"] == []
    finally:
        manager.unregister("dev-ag-2", agente)


def test_mudar_de_computador_avisa_os_dois():
    """O que passaria despercebido: reenviando só ao computador novo, o antigo
    continuaria disparando uma automação que já não é dele."""
    headers, uid = _conta("ag8@example.com")
    _parear(uid, "dev-ag-3")
    _parear(uid, "dev-ag-4")
    velho, novo = AgenteFalso(), AgenteFalso()
    manager.register("dev-ag-3", velho)
    manager.register("dev-ag-4", novo)
    try:
        criada = _criar(
            headers, device_id="dev-ag-3", schedule_time="18:00"
        ).json()
        client.put(
            f"/api/v1/automations/{criada['id']}",
            json={
                "name": "Fim de expediente",
                "steps": [{"kind": "close_all"}],
                "device_id": "dev-ag-4",
                "schedule_time": "18:00",
            },
            headers=headers,
        )

        assert velho.agendas()[-1]["items"] == [], "o computador antigo não foi avisado"
        assert len(novo.agendas()[-1]["items"]) == 1
    finally:
        manager.unregister("dev-ag-3", velho)
        manager.unregister("dev-ag-4", novo)


def test_a_agenda_chega_quando_o_agente_conecta():
    """O computador que passou a noite desligado precisa saber o que roda hoje
    antes de a hora chegar — e ninguém vai abrir o app para "sincronizar"."""
    headers, uid = _conta("ag9@example.com")
    _parear(uid, "dev-ag-5")
    _criar(headers, device_id="dev-ag-5", schedule_time="07:30")

    with client.websocket_connect("/ws/agent") as ws:
        ws.send_json(
            {
                "type": "hello",
                "device_id": "dev-ag-5",
                "hostname": "pc",
                "os": "windows",
                "agent_version": "0.1.0",
            }
        )
        recebidas = [ws.receive_json() for _ in range(3)]

    agendas = [m for m in recebidas if m.get("type") == "set_schedule"]
    assert agendas, f"nenhuma agenda no handshake; veio: {recebidas}"
    assert agendas[0]["items"][0]["time"] == "07:30"


def test_a_agenda_so_leva_o_que_e_daquele_computador():
    """Cada máquina recebe a sua. Mandar a agenda inteira da conta faria o
    notebook disparar o que era do desktop."""
    headers, uid = _conta("ag10@example.com")
    _parear(uid, "dev-ag-6")
    _parear(uid, "dev-ag-7")
    agente = AgenteFalso()
    manager.register("dev-ag-6", agente)
    try:
        _criar(headers, device_id="dev-ag-7", schedule_time="09:00")
        _criar(headers, device_id="dev-ag-6", schedule_time="18:00")

        itens = agente.agendas()[-1]["items"]
        assert [i["time"] for i in itens] == ["18:00"]
    finally:
        manager.unregister("dev-ag-6", agente)


def test_agendamento_orfao_gravado_antes_da_regra_nao_derruba_a_listagem():
    """A regra é nova; as linhas gravadas antes dela existem.

    `AutomationOut` herda a validação de `AutomationIn`, então uma linha com
    horário e sem computador estouraria na serialização — e o 500 não seria numa
    automação, seria na listagem inteira: a tela de perfis sumiria por causa de
    uma linha antiga.
    """
    from app.models import Automation

    headers, _ = _conta("ag13@example.com")
    criada = _criar(headers, "ag13@example.com", schedule_time="18:00").json()
    with SessionLocal() as db:
        row = db.scalar(
            select(Automation).where(Automation.automation_id == criada["id"])
        )
        row.device_id = ""  # o estado que a regra nova não deixa mais criar
        db.commit()

    resp = client.get("/api/v1/automations", headers=headers)
    assert resp.status_code == 200, resp.text
    # E é lida como não agendada, porque nunca chegou a disparar: sem computador
    # não há a quem mandar a agenda.
    assert resp.json()["automations"][0]["schedule_time"] == ""


def test_o_json_dos_dias_nao_derruba_a_leitura():
    """Campo ilegível não pode quebrar a listagem inteira de automações."""
    headers, uid = _conta("ag11@example.com")
    criada = _criar(
        headers, "ag11@example.com", schedule_time="18:00", schedule_days=[0]
    ).json()
    with SessionLocal() as db:
        from app.models import Automation

        row = db.scalar(
            select(Automation).where(Automation.automation_id == criada["id"])
        )
        row.schedule_days = "isto não é json"
        db.commit()

    listadas = client.get("/api/v1/automations", headers=headers).json()["automations"]
    assert listadas[0]["schedule_days"] == []
    assert json.loads("[]") == []


# --- uma vez só ----------------------------------------------------------------


def _unica(headers, device_id, **corpo):
    base = {"schedule_time": "08:00", "schedule_date": "2026-12-27"}
    return _criar(headers, device_id=device_id, **{**base, **corpo})


def _conectar(ws, device_id, segredo=""):
    ws.send_json(
        {
            "type": "hello",
            "device_id": device_id,
            "hostname": "pc",
            "os": "windows",
            "agent_version": "0.1.0",
            "secret": segredo,
        }
    )
    return [ws.receive_json() for _ in range(3)]


def _ate(ws, tipo):
    for _ in range(10):
        m = ws.receive_json()
        if m.get("type") == tipo:
            return m
    raise AssertionError(f"não veio {tipo}")


def test_a_de_uma_vez_so_vai_sem_horario_para_um_agente_antigo_a_descartar():
    """Um agente que não conhece `once` a rodaria todo dia às 8h."""
    headers, uid = _conta("uma1@example.com")
    _parear(uid, "dev-uma-1")
    agente = AgenteFalso()
    manager.register("dev-uma-1", agente)
    try:
        resp = _unica(headers, "dev-uma-1")
        assert resp.status_code == 201, resp.text
        assert resp.json()["schedule_date"] == "2026-12-27"
        assert resp.json()["schedule_missed"] is False
        item = agente.agendas()[-1]["items"][0]
        assert (item["time"], item["once"]) == ("", "2026-12-27T08:00")
        # A que se repete continua como sempre foi.
        _criar(headers, device_id="dev-uma-1", schedule_time="18:00")
        item = agente.agendas()[-1]["items"][1]
        assert (item["time"], item["once"]) == ("18:00", "")
    finally:
        manager.unregister("dev-uma-1", agente)


def test_data_invalida_e_recusada():
    headers, _ = _conta("uma2@example.com")
    dev = _padrao("uma2@example.com")
    assert _unica(headers, dev, schedule_date="27/12/2026").status_code == 422
    assert _unica(headers, dev, schedule_date="2026-02-30").status_code == 422
    assert _unica(headers, dev, schedule_time="").status_code == 422
    assert _unica(headers, dev, schedule_days=[1]).status_code == 422


def test_o_computador_diz_como_terminou():
    headers, uid = _conta("uma3@example.com")
    _parear(uid, "dev-uma-3")
    feita = _unica(headers, "dev-uma-3").json()["id"]
    perdida = _unica(headers, "dev-uma-3", schedule_time="09:00").json()["id"]

    def lista():
        r = client.get("/api/v1/automations", headers=headers).json()["automations"]
        return {a["id"]: a["schedule_missed"] for a in r}

    with client.websocket_connect("/ws/agent") as ws:
        _conectar(ws, "dev-uma-3")

        # Um recado de outro horário não vale: a pessoa remarcou.
        ws.send_json({"type": "schedule_done", "id": feita, "once": "2026-12-26T08:00",
                      "result": "done"})
        ws.send_json({"type": "schedule_done", "id": feita, "once": "2026-12-27T08:00",
                      "result": "done"})
        assert len(_ate(ws, "set_schedule")["items"]) == 1
        assert lista() == {perdida: False}

        ws.send_json({"type": "schedule_done", "id": perdida, "once": "2026-12-27T09:00",
                      "result": "missed"})
        assert _ate(ws, "set_schedule")["items"] == []
        assert lista() == {perdida: True}

    # Remarcar a traz de volta.
    corpo = {"name": "n", "steps": [{"kind": "close_all"}], "device_id": "dev-uma-3",
             "schedule_time": "10:00", "schedule_date": "2026-12-28"}
    r = client.put(f"/api/v1/automations/{perdida}", json=corpo, headers=headers)
    assert r.json()["schedule_missed"] is False


def test_o_recado_de_outro_computador_nao_apaga_nada():
    headers, uid = _conta("uma4@example.com")
    _parear(uid, "dev-uma-4")
    minha = _unica(headers, "dev-uma-4").json()["id"]
    _, outro = _conta("uma5@example.com")
    _parear(outro, "dev-uma-5")
    with client.websocket_connect("/ws/agent") as ws:
        _conectar(ws, "dev-uma-5")
        ws.send_json({"type": "schedule_done", "id": minha, "once": "2026-12-27T08:00",
                      "result": "done"})
        ws.send_json({"type": "heartbeat"})
        ws.receive_json()
    listadas = client.get("/api/v1/automations", headers=headers).json()["automations"]
    assert [a["id"] for a in listadas] == [minha]


def test_um_app_antigo_nao_transforma_a_de_uma_vez_em_diaria():
    headers, _ = _conta("uma6@example.com")
    dev = _padrao("uma6@example.com")
    criada = _unica(headers, dev).json()
    corpo = {"name": "outro nome", "steps": criada["steps"], "device_id": dev,
             "schedule_time": "08:00", "schedule_days": []}
    r = client.put(f"/api/v1/automations/{criada['id']}", json=corpo, headers=headers)
    assert r.json()["schedule_date"] == "2026-12-27"
    # Quem conhece a data pode tirá-la.
    r = client.put(f"/api/v1/automations/{criada['id']}",
                   json={**corpo, "schedule_date": ""}, headers=headers)
    assert r.json()["schedule_date"] == ""
