"""O uso do banco que a trava do teste de carga de 14/12 ensinou (ver
`app.db.get_db`)."""

import re
from pathlib import Path

from sqlalchemy import event, select

from app.db import SessionLocal, engine
from app.models import User

APP = Path(__file__).resolve().parent.parent / "app"


def test_toda_rota_fecha_a_sessao_quando_a_resposta_fica_pronta():
    """Sem `scope="function"`, a sessão só fecha depois das tarefas de fundo,
    segurando a conexão enquanto elas esperam uma thread."""
    sem_escopo = []
    for arquivo in APP.glob("*.py"):
        for n, linha in enumerate(arquivo.read_text().splitlines(), 1):
            if re.search(r"Depends\(get_db\s*\)", linha):
                sem_escopo.append(f"{arquivo.name}:{n}")
    assert not sem_escopo, f'use Depends(get_db, scope="function") em: {sem_escopo}'


def test_depois_do_commit_o_objeto_nao_volta_ao_banco(monkeypatch):
    """Era a releitura depois do commit que pegava outra conexão no fim do
    login e a segurava até a resposta sair."""
    from conftest import criar_conta
    from fastapi.testclient import TestClient

    from app.main import app

    criar_conta(TestClient(app), email="expira@example.com")
    consultas = []

    def anotar(*_args, **_kwargs):
        consultas.append(1)

    with SessionLocal() as db:
        user = db.scalar(select(User).where(User.email == "expira@example.com"))
        user.first_name = "Outro"
        db.commit()
        event.listen(engine, "before_cursor_execute", anotar)
        try:
            assert user.first_name == "Outro"
            assert user.email == "expira@example.com"
        finally:
            event.remove(engine, "before_cursor_execute", anotar)
    assert consultas == []
