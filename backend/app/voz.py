"""IA por voz: o app manda o texto falado e o computador faz.

O servidor só confere o plano e repassa. Quem entende o pedido é um modelo
rodando **no computador da pessoa** (ver `docs/ia-por-voz.md` e
`agent/src/voz/`): nenhum texto falado passa por IA aqui, e nada é guardado.

Três rotas, todas no caminho `/api/v1/devices/{id}/...`, que o Caddy manda à
fatia do computador:

- `GET .../voz`: o estado da IA naquele computador. Sem cobrança: é o que o
  app usa para desenhar o botão, inclusive o convite para assinar.
- `POST .../voz/ativar`: baixa a IA (2,5 GB, em segundo plano no computador).
- `POST .../voz/preparar`: carrega o modelo antes do primeiro pedido.
- `POST .../voz`: um pedido falado, ou a confirmação de um plano mostrado.
"""

import asyncio
from typing import Literal

from fastapi import APIRouter, Depends, HTTPException, status
from pydantic import BaseModel, Field
from sqlalchemy import or_, select
from sqlalchemy.orm import Session

from app import cobranca, plano
from app.auth import get_current_user
from app.automations import _loads
from app.connections import manager
from app.db import get_db, liberar
from app.devices import _owned_device_or_404, dono_do_computador
from app.models import Automation, User
from app.rpc import pending

router = APIRouter(prefix="/api/v1", tags=["voz"])

#: O estado responde na hora (o agente só mede o computador).
_ESTADO_SEGUNDOS = 10
#: Um pedido pode carregar o modelo (até ~20 s na primeira vez) e esperar o
#: programa abrir.
_PEDIDO_SEGUNDOS = 90


#: Os idiomas que a IA entende (`agent/src/voz/idioma.rs`).
IdiomaDaVoz = Literal["pt", "en", "es"]


class PedidoDeVoz(BaseModel):
    #: O que a pessoa falou, já em texto (o reconhecimento é do celular).
    texto: str = Field(default="", max_length=500)
    #: O código de um plano que o agente pediu para confirmar.
    confirmar: str | None = Field(default=None, max_length=64)
    #: Modo ditado do app: o texto é para escrever como está, sem a IA.
    ditado: bool = False
    #: Em que idioma a pessoa falou (o do app). O agente antigo só sabe
    #: português, e o app só mostra o microfone nos que ele diz saber.
    idioma: IdiomaDaVoz = "pt"
    #: O app sabe mostrar e salvar uma automação que a IA montou.
    cria_automacao: bool = False
    #: E uma que roda uma vez só, num dia marcado.
    agenda_uma_vez: bool = False


class ResultadoDeVozOut(BaseModel):
    desfecho: str
    mensagem: str
    confirmacao: str | None = None
    voz: dict | None = None
    #: Com `desfecho: automacao`: a automação montada, no formato de
    #: `POST /automations`. Nada foi salvo: quem salva é a pessoa, no app.
    automacao: dict | None = None


class EstadoDaVozOut(BaseModel):
    voz: dict


async def _perguntar(device_id: str, mensagem: dict, segundos: float) -> dict:
    request_id, future = pending.create()
    mensagem = {**mensagem, "request_id": request_id}
    if not await manager.send_to_agent(device_id, mensagem):
        pending.cancel(request_id)
        raise HTTPException(
            status_code=status.HTTP_503_SERVICE_UNAVAILABLE, detail="agente offline"
        )
    try:
        return await asyncio.wait_for(future, timeout=segundos)
    except (TimeoutError, asyncio.CancelledError) as exc:
        pending.cancel(request_id)
        raise HTTPException(
            status_code=status.HTTP_504_GATEWAY_TIMEOUT,
            detail="o computador demorou para responder",
        ) from exc


def _exigir_voz(db: Session, device_id: str, user: User) -> None:
    _owned_device_or_404(db, device_id, user)
    cobranca.exigir_recurso(user, plano.Recurso.VOZ)
    liberar(db)


#: Quantas automações vão junto de um pedido, no máximo.
_MAX_AUTOMACOES = 50


def _automacoes(db: Session, device_id: str, user: User) -> list[dict]:
    """As automações da conta que valem neste computador, para "roda a
    automação X": as sem computador fixo e as fixadas nele. O agente acha
    pelo nome e roda as etapas pelo mesmo caminho do toque."""
    linhas = db.scalars(
        select(Automation)
        .where(
            Automation.user_id == user.id,
            or_(Automation.device_id == "", Automation.device_id == device_id),
        )
        .order_by(Automation.position, Automation.id)
        .limit(_MAX_AUTOMACOES)
    ).all()
    return [{"nome": a.name, "passos": _loads(a.steps)} for a in linhas if _loads(a.steps)]


@router.get("/devices/{device_id}/voz", response_model=EstadoDaVozOut)
async def estado_da_voz(
    device_id: str,
    idioma: IdiomaDaVoz = "pt",
    _dono: int = Depends(dono_do_computador),
) -> EstadoDaVozOut:
    """Como está a IA por voz naquele computador."""
    resposta = await _perguntar(device_id, {"type": "voz_info", "idioma": idioma}, _ESTADO_SEGUNDOS)
    return EstadoDaVozOut(**resposta)


@router.post("/devices/{device_id}/voz/ativar", response_model=EstadoDaVozOut)
async def ativar_voz(
    device_id: str,
    idioma: IdiomaDaVoz = "pt",
    current_user: User = Depends(get_current_user),
    db: Session = Depends(get_db, scope="function"),
) -> EstadoDaVozOut:
    """Começa a baixar a IA no computador; responde o estado logo depois."""
    _exigir_voz(db, device_id, current_user)
    resposta = await _perguntar(
        device_id, {"type": "ativar_voz", "idioma": idioma}, _ESTADO_SEGUNDOS
    )
    return EstadoDaVozOut(**resposta)


@router.post("/devices/{device_id}/voz/preparar", status_code=status.HTTP_204_NO_CONTENT)
async def preparar_voz(
    device_id: str,
    idioma: IdiomaDaVoz = "pt",
    current_user: User = Depends(get_current_user),
    db: Session = Depends(get_db, scope="function"),
) -> None:
    """Carrega o modelo no computador antes do primeiro pedido.

    O app manda ao abrir a tela de controle: subir o modelo leva alguns
    segundos, e é melhor gastá-los enquanto a pessoa ainda olha a tela do que
    depois que ela falou. Sem resposta do agente.
    """
    _exigir_voz(db, device_id, current_user)
    if not await manager.send_to_agent(device_id, {"type": "preparar_voz", "idioma": idioma}):
        raise HTTPException(
            status_code=status.HTTP_503_SERVICE_UNAVAILABLE, detail="agente offline"
        )


@router.post("/devices/{device_id}/voz", response_model=ResultadoDeVozOut)
async def pedido_de_voz(
    device_id: str,
    body: PedidoDeVoz,
    current_user: User = Depends(get_current_user),
    db: Session = Depends(get_db, scope="function"),
) -> ResultadoDeVozOut:
    """Um pedido falado (ou a confirmação de um plano) para o computador."""
    # O dono antes de tudo: um 422 aqui diria a um estranho que o computador
    # existe.
    _owned_device_or_404(db, device_id, current_user)
    cobranca.exigir_recurso(current_user, plano.Recurso.VOZ)
    if not body.texto.strip() and not body.confirmar:
        raise HTTPException(
            status_code=status.HTTP_422_UNPROCESSABLE_CONTENT,
            detail="fale alguma coisa",
        )
    automacoes = [] if body.ditado else _automacoes(db, device_id, current_user)
    liberar(db)
    mensagem: dict = {
        "type": "comando_de_voz",
        "texto": body.texto,
        "idioma": body.idioma,
    }
    if body.cria_automacao:
        mensagem["cria_automacao"] = True
    if body.agenda_uma_vez:
        mensagem["agenda_uma_vez"] = True
    if body.confirmar:
        mensagem["confirmar"] = body.confirmar
    if body.ditado:
        mensagem["ditado"] = True
    if automacoes:
        mensagem["automacoes"] = automacoes
    resposta = await _perguntar(device_id, mensagem, _PEDIDO_SEGUNDOS)
    return ResultadoDeVozOut(**resposta)
