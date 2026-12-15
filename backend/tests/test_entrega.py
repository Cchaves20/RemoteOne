"""O envio de e-mail: domínios reservados e o texto de cada código.

Os dois nasceram de um incidente em 12/2026. O teste de carga fazia login com
contas `@carga.example.com`, cada login disparava o aviso de "novo acesso", e as
milhares de tentativas gastaram a cota diária do provedor: quem foi recuperar a
senha de verdade recebeu "não conseguimos enviar o código". E o e-mail que
chegava na recuperação dizia que o código servia para "terminar de criar a sua
conta".
"""

import smtplib

import pytest
from conftest import criar_conta
from fastapi.testclient import TestClient

from app import entrega
from app.config import settings
from app.main import app

client = TestClient(app)


@pytest.mark.parametrize(
    "destino",
    [
        "carga-00001@carga.example.com",
        "alguem@example.com",
        "x@example.org",
        "x@sub.example.net",
        "x@algo.invalid",
        "x@algo.test",
        "x@maquina.localhost",
        "x@EXAMPLE.COM",
    ],
)
def test_dominio_reservado_nao_recebe(destino):
    assert not entrega.entregavel(destino)


@pytest.mark.parametrize(
    "destino",
    ["caio@gmail.com", "contato@deskside.com.br", "x@exampleco.com", "x@meuexample.com"],
)
def test_dominio_de_verdade_recebe(destino):
    assert entrega.entregavel(destino)


class _SmtpFalso:
    """Guarda a mensagem em vez de falar com um servidor."""

    enviadas: list = []

    def __init__(self, *_, **__):
        pass

    def __enter__(self):
        return self

    def __exit__(self, *_):
        return False

    def starttls(self):
        pass

    def login(self, *_):
        pass

    def send_message(self, msg):
        _SmtpFalso.enviadas.append(msg)


@pytest.fixture
def smtp(monkeypatch):
    _SmtpFalso.enviadas = []
    monkeypatch.setattr(smtplib, "SMTP", _SmtpFalso)
    monkeypatch.setattr(settings, "smtp_host", "smtp.exemplo")
    monkeypatch.setattr(settings, "smtp_from", "Deskside <conta@deskside.com.br>")
    return _SmtpFalso


def test_codigo_para_dominio_reservado_nem_abre_conexao(smtp):
    entrega.PorSmtp().email("carga-00001@carga.example.com", "123456")
    entrega.PorSmtp().aviso("carga-00001@carga.example.com", "Novo acesso", "...")
    assert smtp.enviadas == []


def test_cada_codigo_diz_para_que_serve(smtp):
    por_smtp = entrega.PorSmtp()
    por_smtp.email("caio@gmail.com", "111111")
    por_smtp.email("caio@gmail.com", "222222", finalidade="senha")
    por_smtp.email("caio@gmail.com", "333333", finalidade="contato")
    cadastro, senha, contato = (m.get_content() for m in smtp.enviadas)
    assert "terminar de criar a sua conta" in cadastro
    assert "senha nova" in senha and "criar a sua conta" not in senha
    assert "a sua senha continua a mesma" in senha
    assert "novo contato" in contato and "criar a sua conta" not in contato


def test_recuperar_senha_manda_o_codigo_da_senha(espiao):
    criar_conta(client, email="esqueci@example.com")
    assert espiao.finalidades[-1] == "cadastro"
    client.post("/api/v1/auth/password/forgot", json={"email": "esqueci@example.com"})
    assert espiao.finalidades[-1] == "senha"
