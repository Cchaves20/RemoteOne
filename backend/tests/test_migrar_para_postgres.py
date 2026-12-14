"""A cópia do SQLite para o Postgres (`app.migrar_para_postgres`).

Precisa de um Postgres de verdade: roda quando `DESKSIDE_TESTE_POSTGRES_URL`
aponta para um banco que pode ser apagado (o CI liga um), e é pulado sem ela.
"""

import os
from datetime import UTC, datetime

import pytest
from sqlalchemy import create_engine, func, select, text

from app import migrar_para_postgres as migrar
from app.config import settings
from app.db import Base, _com_o_driver
from app.models import Device, User

DESTINO = os.environ.get("DESKSIDE_TESTE_POSTGRES_URL", "")

pytestmark = pytest.mark.skipif(not DESTINO, reason="sem DESKSIDE_TESTE_POSTGRES_URL")


@pytest.fixture
def bancos(tmp_path, monkeypatch):
    arquivo = tmp_path / "origem.db"
    origem = create_engine(f"sqlite:///{arquivo}")
    Base.metadata.create_all(origem)
    destino = create_engine(_com_o_driver(DESTINO))
    Base.metadata.drop_all(destino)
    monkeypatch.setattr(settings, "database_url", f"sqlite:///{arquivo}")
    monkeypatch.setenv("DESKSIDE_POSTGRES_URL", DESTINO)
    yield origem, destino
    Base.metadata.drop_all(destino)
    # As tabelas que a suíte espera encontrar no banco dela, se for o mesmo.
    Base.metadata.create_all(destino)


def _usuario(c, uid: int, email: str, **extra) -> None:
    c.execute(
        User.__table__.insert(),
        {
            "id": uid,
            "email": email,
            "hashed_password": "x",
            "created_at": datetime(2026, 1, 2, 3, 4, 5),  # sem fuso, como o SQLite devolve
            **extra,
        },
    )


def test_copia_tudo_com_horario_em_utc_e_a_sequencia_adiante(bancos):
    origem, destino = bancos
    with origem.begin() as c:
        _usuario(c, 7, "a@b.c", totp_secret="x" * 150)
        c.execute(
            Device.__table__.insert(),
            {"device_id": "pc-1", "user_id": 7, "name": "pc", "os": "w", "hostname": "h"},
        )
    o, d = migrar._motores()
    migrar.copiar(o, d, descartar_orfaos=False)

    with destino.begin() as c:
        assert c.scalar(select(func.count()).select_from(User.__table__)) == 1
        criado = c.scalar(select(User.__table__.c.created_at))
        assert criado == datetime(2026, 1, 2, 3, 4, 5, tzinfo=UTC)
        assert c.scalar(select(Device.__table__.c.user_id)) == 7
        # O próximo cadastro não pode colidir com o id copiado.
        novo = c.execute(
            User.__table__.insert().returning(User.__table__.c.id),
            {"email": "novo@b.c", "hashed_password": "x"},
        ).scalar()
        assert novo == 8


def test_orfas_sao_deixadas_so_quando_pedido(bancos):
    origem, destino = bancos
    with origem.begin() as c:
        _usuario(c, 1, "a@b.c")
        c.execute(
            Device.__table__.insert(),
            [
                {"device_id": "pc-1", "user_id": 1, "name": "pc", "os": "w", "hostname": "h"},
                {"device_id": "orfao", "user_id": 99, "name": "pc", "os": "w", "hostname": "h"},
            ],
        )
    o, d = migrar._motores()
    with pytest.raises(SystemExit):
        migrar.copiar(o, d, descartar_orfaos=False)
    migrar.copiar(o, d, descartar_orfaos=True)
    with destino.connect() as c:
        assert c.scalars(select(Device.__table__.c.device_id)).all() == ["pc-1"]


def test_texto_maior_que_a_coluna_impede_a_copia(bancos):
    origem, destino = bancos
    with origem.begin() as c:
        _usuario(c, 1, "a@b.c")
        c.execute(
            Device.__table__.insert(),
            {"device_id": "x" * 80, "user_id": 1, "name": "pc", "os": "w", "hostname": "h"},
        )
    o, d = migrar._motores()
    assert not migrar.conferir(o, d)
    with pytest.raises(SystemExit):
        migrar.copiar(o, d, descartar_orfaos=True)
    # E nada foi escrito no destino.
    with destino.connect() as c:
        assert not c.execute(text("SELECT to_regclass('public.users')")).scalar()


def test_destino_com_dados_e_recusado(bancos):
    origem, destino = bancos
    with origem.begin() as c:
        _usuario(c, 1, "a@b.c")
    o, d = migrar._motores()
    migrar.copiar(o, d, descartar_orfaos=False)
    assert not migrar.conferir(o, d)
