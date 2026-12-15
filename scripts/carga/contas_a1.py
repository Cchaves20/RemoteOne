"""Contas descartáveis para o teste de carga na A1, a partir de uma semente.

O simulador de celulares precisa de contas com um computador pareado, e o
servidor de produção não tem contas de teste. Este arquivo cria e apaga essas
contas, e é também de onde o simulador tira as senhas e os segredos — sem que
nada disso passe pelo repositório: tudo sai de uma **semente** secreta, que
fica no A1 na hora de criar e no secret `CARGA_SEMENTE` do GitHub na hora de
usar. Os dois lados chegam às mesmas contas.

## No A1 (pasta ~/RemoteOne)

    SEMENTE=...   # a mesma do secret do GitHub
    sudo docker compose -f deploy/docker-compose.lite.yml exec -T -e CARGA_SEMENTE="$SEMENTE" \\
        api python - criar 2000 < scripts/carga/contas_a1.py
    ... api python - apagar < scripts/carga/contas_a1.py

Para medir o login, `criar-login 200` grava `carga-login-*` com o bcrypt de
verdade (ver `login.py`).

`criar` é idempotente: rodar de novo não duplica nada. `apagar` tira as contas
`carga-*@carga.example.com` (as de login também), os computadores `?-carga-pc-*` e os códigos de
pareamento que os computadores sem conta (`?-carga-vps-*`) deixaram.

## Por que o login delas é barato

O custo do bcrypt fica gravado no próprio hash. A senha destas contas é gravada
com o custo mínimo (4), e o login delas não mede o bcrypt — que é caro de
propósito e já foi medido à parte. Nada muda no servidor.
"""

from __future__ import annotations

import base64
import hashlib
import hmac
import os
import sys

DOMINIO = "carga.example.com"


def _hmac(semente: str, texto: str) -> bytes:
    return hmac.new(semente.encode(), texto.encode(), hashlib.sha256).digest()


def senha_de(semente: str) -> str:
    return "Carga-" + _hmac(semente, "senha").hex()[:24]


def conta(semente: str, i: int) -> dict:
    """A conta número `i`: e-mail, senha, computador e o segredo dele."""
    segredo = base64.urlsafe_b64encode(_hmac(semente, f"pc:{i}")).decode().rstrip("=")
    return {
        "email": f"carga-{i:05d}@{DOMINIO}",
        "senha": senha_de(semente),
        # Começa por um hexadecimal que gira com `i`, como o UUID do agente:
        # a API em vários processos reparte os computadores por esse primeiro
        # caractere (`backend/app/fatias.py`), e "carga-..." cairia tudo no
        # mesmo processo.
        "device_id": f"{i % 16:x}-carga-pc-{i:05d}",
        "segredo": segredo,
    }


def contas(semente: str, inicio: int, quantas: int) -> list[dict]:
    return [conta(semente, i) for i in range(inicio, inicio + quantas)]


def conta_de_login(semente: str, i: int) -> dict:
    """Conta só para medir o login: senha com o bcrypt de verdade, sem computador."""
    return {"email": f"carga-login-{i:05d}@{DOMINIO}", "senha": senha_de(semente)}


# --- no contêiner da API ---------------------------------------------------------


def criar(semente: str, quantas: int) -> None:
    import bcrypt
    from sqlalchemy import select

    from app import termos
    from app.db import SessionLocal
    from app.models import Device, User
    from app.pairing import resumo_de_segredo

    hash_barato = bcrypt.hashpw(senha_de(semente).encode(), bcrypt.gensalt(rounds=4)).decode()
    novas = 0
    with SessionLocal() as db:
        existentes = set(db.scalars(
            select(User.email).where(User.email.like(f"carga-%@{DOMINIO}"))
        ))
        for i in range(quantas):
            c = conta(semente, i)
            if c["email"] in existentes:
                continue
            user = User(
                email=c["email"],
                hashed_password=hash_barato,
                first_name="Carga",
                last_name=f"{i:05d}",
                termos_versao=termos.VERSAO,
            )
            db.add(user)
            db.flush()
            db.add(Device(
                device_id=c["device_id"],
                user_id=user.id,
                name=f"carga-{i:05d}",
                os="Linux",
                hostname=f"carga-{i:05d}",
                agent_secret=resumo_de_segredo(c["segredo"]),
            ))
            novas += 1
            if novas % 500 == 0:
                db.commit()
        db.commit()
    print(f"{novas} contas novas; {len(existentes)} já existiam")


def criar_login(semente: str, quantas: int) -> None:
    """Contas `carga-login-*` com o bcrypt do servidor (o custo de sempre).

    Um hash só para todas — calcular é o que não se mede —, mas cada login
    confere o hash inteiro, como o de uma conta de verdade.
    """
    from sqlalchemy import select

    from app import termos
    from app.db import SessionLocal
    from app.models import User
    from app.security import hash_password

    hash_real = hash_password(senha_de(semente))
    with SessionLocal() as db:
        existentes = set(db.scalars(
            select(User.email).where(User.email.like(f"carga-login-%@{DOMINIO}"))
        ))
        novas = 0
        for i in range(quantas):
            c = conta_de_login(semente, i)
            if c["email"] in existentes:
                continue
            db.add(User(email=c["email"], hashed_password=hash_real, first_name="Carga",
                        last_name=f"login {i:05d}", termos_versao=termos.VERSAO))
            novas += 1
        db.commit()
    print(f"{novas} contas de login novas; {len(existentes)} já existiam")


def apagar() -> None:
    from sqlalchemy import delete, select

    from app.db import SessionLocal
    from app.models import Device, PairingRequest, User

    with SessionLocal() as db:
        usuarios = db.scalars(select(User).where(User.email.like(f"carga-%@{DOMINIO}"))).all()
        # Um a um, pelo ORM: é ele que leva junto o que pertence à conta
        # (computadores, sessões, automações), como a exclusão de conta do app.
        for u in usuarios:
            db.delete(u)
        db.flush()
        # Os dois formatos: `carga-pc-*` (antes de 12/2026) e `?-carga-pc-*`.
        sobras = db.execute(
            delete(Device).where(
                Device.device_id.like("carga-pc-%") | Device.device_id.like("_-carga-pc-%")
            )
        ).rowcount
        codigos = db.execute(
            delete(PairingRequest).where(
                PairingRequest.device_id.like("carga-%")
                | PairingRequest.device_id.like("_-carga-%")
            )
        ).rowcount
        db.commit()
    print(f"apagadas {len(usuarios)} contas, {sobras} computadores soltos, "
          f"{codigos} códigos de pareamento")


def main() -> None:
    semente = os.environ.get("CARGA_SEMENTE", "")
    acao = sys.argv[1] if len(sys.argv) > 1 else ""
    if acao == "criar":
        if len(semente) < 32:
            sys.exit("CARGA_SEMENTE ausente ou curta (use a mesma do secret do GitHub)")
        criar(semente, int(sys.argv[2]))
    elif acao == "criar-login":
        if len(semente) < 32:
            sys.exit("CARGA_SEMENTE ausente ou curta (use a mesma do secret do GitHub)")
        criar_login(semente, int(sys.argv[2]))
    elif acao == "apagar":
        apagar()
    else:
        sys.exit("uso: contas_a1.py criar <quantas> | criar-login <quantas> | apagar")


if __name__ == "__main__":
    main()
