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

`criar` é idempotente: rodar de novo não duplica nada. `apagar` tira as contas
`carga-*@carga.example.com`, os computadores `carga-pc-*` e os códigos de
pareamento que os computadores sem conta (`carga-vps-*`) deixaram.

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
        "device_id": f"carga-pc-{i:05d}",
        "segredo": segredo,
    }


def contas(semente: str, inicio: int, quantas: int) -> list[dict]:
    return [conta(semente, i) for i in range(inicio, inicio + quantas)]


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
        sobras = db.execute(delete(Device).where(Device.device_id.like("carga-pc-%"))).rowcount
        codigos = db.execute(
            delete(PairingRequest).where(PairingRequest.device_id.like("carga-%"))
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
    elif acao == "apagar":
        apagar()
    else:
        sys.exit("uso: contas_a1.py criar <quantas> | apagar")


if __name__ == "__main__":
    main()
