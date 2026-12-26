import asyncio
import gc
import hmac
import json
import logging
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import asynccontextmanager

import jwt
from fastapi import Depends, FastAPI, WebSocket, WebSocketDisconnect
from sqlalchemy.orm import Session

from app import controle, entrega, fatias, faxina, lojas, pairing, vinculos
from app.agents import registry
from app.auth import get_current_user
from app.auth import router as auth_router
from app.automations import concluir_unica, montar_agenda
from app.automations import router as automations_router
from app.compras import router as compras_router
from app.config import settings
from app.connections import Viewer, manager, viewers
from app.cronometro import Cronometro
from app.db import SessionLocal, get_db, init_db
from app.devices import router as devices_router
from app.ice import ice_servers, precisa_renovar
from app.meus_dados import router as meus_dados_router
from app.models import User
from app.profiles import router as profiles_router
from app.protocol import (
    Ack,
    AppList,
    AutomationResult,
    AvisoDaTela,
    BrightnessState,
    Clipboard,
    ClipboardChanged,
    ClipboardImageSet,
    EncerrarControle,
    Error,
    EstadoDaVoz,
    FileChunk,
    FileDone,
    FileList,
    Foreground,
    Hello,
    KeepAwakeState,
    LaunchManyResult,
    MonitorList,
    PairCode,
    Paired,
    PresentationState,
    ResultadoDeVoz,
    ScheduleDone,
    SystemStats,
    Unpair,
    Unpaired,
    WebrtcAnswer,
    WebrtcIce,
    Welcome,
    parse_client_message,
)
from app.rpc import pending
from app.screen import frame_store
from app.security import decode_token
from app.signaling import (
    SignalingError,
    close_session,
    is_signaling,
    to_agent,
    to_viewer,
)
from app.transfers import transfers
from app.voz import router as voz_router
from app.widget import router as widget_router

logger = logging.getLogger("deskside")


@asynccontextmanager
async def lifespan(_app: FastAPI):
    # Com a API em vários processos (`app.fatias`), só o primeiro cria as
    # tabelas e faxina o banco: três fazendo a mesma migração ao mesmo tempo
    # brigariam pelo `ALTER TABLE`, e três faxinas apagariam as mesmas linhas.
    # Os outros sobem depois dele (o compose espera o primeiro estar saudável).
    primeiro = fatias.esta() == 0
    if primeiro:
        # Cria as tabelas ausentes na subida (MVP; futuramente via Alembic).
        init_db()
    _acalmar_o_coletor()
    faxineira = asyncio.create_task(_faxina_periodica()) if primeiro else None
    pontes = fatias.subir()
    yield
    for tarefa in (faxineira, *pontes):
        if tarefa is not None:
            tarefa.cancel()


async def _faxina_periodica() -> None:
    """Roda `app.faxina` na subida e a cada `faxina.INTERVALO`.

    Numa thread, porque apaga com o banco e o laço principal não pode esperar
    o disco. Uma falha vai para o diário e não derruba nada: tenta de novo na
    próxima volta.
    """
    while True:
        try:
            await asyncio.to_thread(_faxinar)
        except Exception:  # noqa: BLE001 - a próxima volta tenta de novo
            logger.exception("faxina falhou")
        await asyncio.sleep(faxina.INTERVALO.total_seconds())


def _faxinar() -> None:
    with SessionLocal() as db:
        faxina.limpar(db)


def _acalmar_o_coletor() -> None:
    """Varreduras de memória mais raras, e sem passar pelo que nunca morre.

    Com 1.000 celulares de tela aberta, o servidor parava por volta de um
    segundo de tempos em tempos — até o `/health` oscilava entre 2 ms e 1,5 s
    — com o processador folgado: era o coletor de lixo do Python varrendo os
    objetos das 2.000 conexões, e a cada varredura completa tudo esperava.

    - `freeze`: o que existe ao subir (o app, as rotas, os módulos) vive até
      o fim e sai das varreduras.
    - Limiar da geração mais nova de 700 (o padrão) para 50.000: varre bem
      menos vezes. O custo é guardar um pouco mais de lixo entre uma e outra,
      alguns MB.

    Medido no teste de carga (ver `docs/teste-de-carga.md`), 1.000 celulares
    em um núcleo: p50 de 1,1 s para 81 ms, p95 de 1,6 s para 590 ms.
    """
    gc.collect()
    gc.freeze()
    gc.set_threshold(50_000, 50, 100)


# A documentação interativa só existe quando pedida (`DESKSIDE_DOCS_PUBLICAS`):
# ver `config.docs_publicas`. O esquema continua sendo gerado por
# `app.openapi()` para quem precisa dele dentro do processo (os testes).
_docs = settings.docs_publicas
app = FastAPI(
    title=settings.app_name,
    version=settings.version,
    lifespan=lifespan,
    docs_url="/docs" if _docs else None,
    redoc_url="/redoc" if _docs else None,
    openapi_url="/openapi.json" if _docs else None,
)
app.include_router(auth_router)
app.include_router(meus_dados_router)
app.include_router(devices_router)
app.include_router(profiles_router)
app.include_router(automations_router)
app.include_router(widget_router)
app.include_router(compras_router)
app.include_router(voz_router)
# Anota no diário as requisições HTTP que passam de 1 s (ver app/cronometro.py).
app.add_middleware(Cronometro)



# Recursos que este código sabe fazer, para dar de responder "o que está no ar
# é novo?" sem adivinhação. A versão do app sobe devagar e não serve para isso;
# um recurso que aparece aqui é um recurso que o binário implantado tem.
#
# Nasceu de um problema repetido: por três vezes um defeito foi rastreado até
# um componente desatualizado, e cada diagnóstico começou por dedução em vez de
# medida. `curl /health` agora responde direto.
FEATURES = [
    "pairing",
    "input",
    "screen-jpeg",
    "apps",
    "totp",
    "webrtc-signaling",
    "system-stats",
    "media-keys",
    "file-transfer",
    "foreground-app",
    "audio-stream",
    "ice-servers",
    "clipboard",
    "monitors",
    "control-profiles",
    "keep-awake",
    "brightness",
    "launch-many",
    "window-zones",
    "automations",
    "signup-verification",
    "session-revocation",
    "contact-verification",
    "close-all",
    "focus-app",
    "automation-schedule",
    "automation-once",
    "save-all",
    "presentation-mode",
    "rate-limit",
    # O agente sabe se tirar da conta sozinho (botão de desinstalar da janela).
    "agent-unpair",
    # Planos: versão grátis permanente, paga sem limitação. Ver app/plano.py.
    "planos",
    # Assinatura comprada na App Store / Play Store. Ver `app/compras.py`.
    "assinatura-loja",
]


@app.get("/health")
def health() -> dict:
    """Disponibilidade e o que este backend implementa.

    Usada pela CI, por orquestradores e para conferir qual código está no ar.
    """
    return {
        "status": "ok",
        "version": settings.version,
        "features": FEATURES,
        # Quais caminhos de verificação entregam de verdade. Sem isto, "o
        # código não chegou" começaria por dedução: o binário no ar pode ser
        # mais velho que o `.env`, o `.env` pode ter um nome de variável
        # errado, e nada disso aparece de fora.
        "delivery": entrega.configurado(),
        # Quais lojas verificam compra de verdade. Sem credencial, o servidor
        # roda com o verificador de mentira — que só produz compras de sandbox,
        # e sandbox não vale como pago. Ver `app/lojas.py`.
        "stores": lojas.configurado(),
        # Ligado, compra de teste vale como assinatura paga. Aparece aqui
        # porque é o tipo de chave que se liga para um teste e se esquece.
        "sandbox_aceito": settings.aceitar_sandbox,
    }


@app.get("/api/v1")
def api_root() -> dict[str, str]:
    """Raiz da API v1. Autenticação e pareamento entram aqui (Etapas 2 e 5)."""
    return {"name": settings.app_name}


@app.get("/api/v1/agents")
def list_agents(
    current_user: User = Depends(get_current_user),
    db: Session = Depends(get_db, scope="function"),
) -> dict:
    """Os computadores **desta conta** que estão conectados agora.

    Já foi público, e era o defeito mais grave que esta revisão encontrou.

    O que devolvia: `device_id` e `hostname` de **todos** os agentes conectados,
    de todas as contas, sem autenticação nenhuma. Parecia inofensivo — uma
    listagem de diagnóstico —, mas o `device_id` é a única credencial que o
    canal `/ws/agent` exige. Publicá-lo entregava, a quem só sabia o endereço do
    servidor, a chave de todo computador que estivesse ligado no momento.

    O encadeamento: pegar os ids aqui, abrir um `/ws/agent` com o id de outra
    pessoa e passar a ser aquele computador aos olhos do servidor — que sobrepõe
    o registro sem perguntar. O agente de verdade fica órfão (o dono vê o
    computador cair) e o impostor passa a receber o que o dono manda: cada tecla
    digitada, o conteúdo da área de transferência, os pedidos de arquivo. Podia
    responder com a tela que quisesse.

    Nada disso exigia conta, senha ou token. Só o endereço do site.

    Agora exige login e mostra **apenas os aparelhos do próprio dono** — que é
    tudo para o que a listagem servia.
    """
    meus = [d.device_id for d in pairing.list_devices(db, current_user)]
    locais = [a.as_dict() for a in registry.list() if a.device_id in meus]
    return {"agents": fatias.agentes(meus, locais)}


async def _mandar_agenda(device_id: str) -> None:
    """Entrega a este computador as automações que ele deve disparar sozinho.

    Falha em silêncio de propósito: um erro aqui não pode derrubar a conexão do
    agente. Sem agenda, o computador continua servindo para tudo o mais - e a
    próxima reconexão tenta de novo.
    """
    try:
        # A leitura numa thread (ver `viewer_ws`): esta roda na entrada de
        # **todo** computador, e numa chegada em massa são milhares.
        agenda = await asyncio.to_thread(_agenda_do_banco, device_id)
        if agenda is not None:
            await fatias.enviar_ao_agente(device_id, {"type": "set_schedule", "items": agenda})
    except Exception:
        logger.exception("falha ao enviar a agenda para %s", device_id)


def _concluir_unica(device_id: str, message: ScheduleDone) -> bool:
    with SessionLocal() as db:
        return concluir_unica(db, device_id, message)


def _agenda_do_banco(device_id: str) -> list[dict] | None:
    with SessionLocal() as db:
        device = pairing.get_device(db, device_id)
        if device is None:
            return None
        return montar_agenda(db, device.user_id, device_id)


def _paired_email(device_id: str) -> str | None:
    """Como a conta dona do dispositivo se identifica, ou None se não pareado.

    E-mail **ou telefone**: desde que a conta possa ser criada por telefone, o
    e-mail é opcional, e devolver `None` para uma conta que existe faria a
    janela do agente dizer "não pareado" numa máquina pareada.
    """
    with SessionLocal() as db:
        device = pairing.get_device(db, device_id)
        if device is None:
            return None
        return device.user.email or device.user.phone or f"conta {device.user.id}"


async def _pareado(device_id: str) -> bool:
    """Se o computador está pareado, pela memória (ver `app.vinculos`).

    É a pergunta de toda batida, a cada 10 s, de cada computador ligado — e a
    resposta só muda quando alguém pareia ou despareia, que apaga a memória.
    """
    dono = vinculos.dono(device_id)
    if not vinculos.sabe(dono):
        dono = await asyncio.to_thread(vinculos.dono_do_banco, device_id)
    return dono is not None


def _segredo_do_aparelho(device_id: str) -> str | None:
    """O segredo a entregar ao agente que acabou de ser pareado.

    Vem do `agent_secret_pendente`, porque `agent_secret` guarda o **resumo** e
    resumo não se reverte. O pendente some assim que o agente provar que
    recebeu — ver `_autorizar_agente`.

    O `or device.agent_secret` no fim atende as linhas criadas antes desta
    mudança, onde o texto puro ainda mora na coluna definitiva. Elas se
    convertem sozinhas na primeira conexão autenticada.
    """
    with SessionLocal() as db:
        device = pairing.get_device(db, device_id)
        if device is None:
            return None
        if device.agent_secret_pendente:
            return device.agent_secret_pendente
        return None if pairing.e_resumo(device.agent_secret) else device.agent_secret


def _pairing_intro(hello: Hello, email: str | None) -> dict:
    """Mensagem enviada logo após o welcome: `paired` se já vinculado, senão `pair_code`.

    `email` é o de `_paired_email`, já consultado por quem chama.
    """
    if email is not None:
        return Paired(user_email=email).model_dump()
    with SessionLocal() as db:
        code, resta = pairing.pedido_de_pareamento(
            db,
            hello.device_id,
            hello.hostname,
            hello.os,
            settings.pairing_ttl_seconds,
            maquina=hello.maquina,
        )
    return PairCode(code=code, expires_in_seconds=resta).model_dump()


class SegredoRecusado(Exception):
    """O agente não provou ser este computador."""


#: Quantos agentes podem estar entrando ao mesmo tempo neste processo (entre
#: o `hello` e o `welcome`). Quem passa disso é recusado na hora
#: (`CODIGO_OCUPADO`), sem tocar no banco, e tenta de novo com a espera
#: sorteada do agente.
#:
#: Sem o teto, no teste de carga de 14/12 (20.000 computadores chegando juntos
#: na API em três processos), cada processo aceitava milhares de entradas que
#: ficavam esperando o banco, enquanto o computador do outro lado desistia em
#: 20 s e tentava de novo: a memória foi a 2,9 GB por processo com ~1.000
#: computadores de fato ligados, um processo morreu no teto, e os que já
#: estavam ligados pararam de receber resposta. Recusar cedo custa uma conexão
#: curta; aceitar o que não se consegue atender custa o servidor inteiro.
ENTRADAS_SIMULTANEAS = 500
_entrando = 0

#: As consultas da entrada rodam aqui, e não no estoque de threads padrão do
#: `asyncio.to_thread`. No mesmo estoque, uma fila de entradas esperando o
#: banco segurava também a batida de quem já estava ligado (ela consulta o
#: banco quando a memória de `vinculos` vence) - e no teste de 14/12 as
#: batidas chegaram a 200 s de atraso. Separadas, a entrada em massa só
#: atrasa a entrada.
_estoque_da_entrada = ThreadPoolExecutor(max_workers=4, thread_name_prefix="entrada")


def _entrada_do_agente(hello: Hello) -> tuple[str | None, bool, bool, dict]:
    """Tudo o que a entrada de um agente pergunta ao banco, numa ida só.

    Devolve `(segredo_a_entregar, autenticado, pareado, intro)`, e levanta
    `SegredoRecusado` como `_autorizar_agente`.

    Existe para rodar **fora do laço de eventos** (`asyncio.to_thread`). As
    consultas eram feitas direto no laço, e enquanto o SQLite esperava o disco
    a API inteira parava: no teste de carga de 15/11, com muitos computadores
    entrando ao mesmo tempo, a fila de entrada passou de 20 s e as batidas de
    quem já estava ligado foram de ~150 ms para ~900 ms. O dono também era
    consultado duas vezes (aqui e de novo no `_pairing_intro`).
    """
    segredo, autenticado = _autorizar_agente(hello.device_id, hello.secret)
    email = _paired_email(hello.device_id)
    return segredo, autenticado, email is not None, _pairing_intro(hello, email)


def _autorizar_agente(device_id: str, apresentado: str | None) -> tuple[str | None, bool]:
    """Confere o segredo do agente.

    Devolve `(segredo_a_entregar, autenticado)`. O segundo é o que separa "esta
    conexão passou" de "esta conexão **provou** ser este computador", e a
    diferença importa para as ações destrutivas: enquanto a compatibilidade com
    agentes antigos estiver aberta, passar é fácil demais.

    É verdadeiro em dois casos, e o segundo não é frouxidão: quando o segredo
    apresentado confere, e quando **este servidor acabou de entregar** o segredo
    nesta mesma conexão. O socket que recebeu o segredo é, por definição,
    aquele em que o servidor confia — e sem isso, parear e desistir em seguida
    exigiria reconectar antes de poder desparear.
    

    Antes desta conferência, o canal `/ws/agent` **não tinha autenticação**: o
    `device_id` era a credencial, e ele nunca foi tratado como uma — aparece no
    diário, no banco, em todo backup e no caminho da URL do canal de tela. Quem
    o obtivesse por qualquer desses caminhos passava a ser aquele computador,
    recebendo cada tecla que o dono digitasse.

    Os três casos, e cada um existe por um motivo:

    **Não pareado.** Autorizado sem segredo. É preciso: o agente precisa
    conectar para receber o código de pareamento, e ainda não há vínculo a
    proteger. Ele só recebe um segredo quando alguém o reivindicar.

    **Pareado e sem segredo** (linha criada antes desta mudança). Se o agente
    disser que sabe guardar um — mandando `secret: ""` —, emite. É adoção na
    primeira conexão, e ela dura uma conexão só: da segunda em diante o segredo
    é exigido.

    **Pareado e com segredo.** Compara em tempo constante. Errar fecha a
    conexão.

    O caso que exige cuidado é o quarto, e ele é a razão de `secret` ter três
    estados: um agente **antigo** manda `None`, porque não conhece o campo.
    Emitir um segredo para ele seria trancá-lo do lado de fora na reconexão
    seguinte — o computador ficaria offline para sempre, sem nada na tela
    explicando por quê, e o dono não teria como adivinhar que precisa atualizar.
    Então `None` não adota: é aceito enquanto `exigir_segredo_do_agente` for
    falso, e recusado depois que essa trava se fechar.
    """
    with SessionLocal() as db:
        device = pairing.get_device(db, device_id)
        if device is None:
            return None, False  # ainda não pareado: nada a proteger

        if apresentado is None:
            if settings.exigir_segredo_do_agente:
                raise SegredoRecusado("agente sem segredo")
            # Este computador já **provou** ter o segredo pelo menos uma vez:
            # o resumo está na coluna e o pendente já foi apagado, o que só
            # acontece quando um agente apresenta o segredo certo (abaixo) ou o
            # adota nesta mesma conversa. Um agente que sabe guardar segredo
            # nunca mais conecta sem ele - então quem chega sem, aqui, é alguém
            # que sabe o `device_id` e não sabe o segredo.
            #
            # O agente **antigo** continua entrando: o pareamento grava o
            # segredo para ele também, mas ele nunca o apresenta, e o pendente
            # fica lá. É ele que a trava `exigir_segredo_do_agente` vai
            # fechar, quando todos tiverem atualizado.
            if (
                device.agent_secret
                and pairing.e_resumo(device.agent_secret)
                and not device.agent_secret_pendente
            ):
                raise SegredoRecusado("agente sem segredo")
            return None, False

        if not device.agent_secret:
            if not apresentado:
                novo = pairing.novo_segredo_de_agente()
                # Só o resumo fica: aqui o texto puro sai pela própria resposta,
                # nesta mesma chamada, então não há nada a guardar esperando.
                device.agent_secret = pairing.resumo_de_segredo(novo)
                device.agent_secret_pendente = None
                db.commit()
                logger.info("segredo emitido na adoção do aparelho %s", device_id)
                return novo, True
            # Apresentou um segredo que o servidor não conhece. Não é adoção —
            # é alguém com um segredo de outro lugar, ou um banco restaurado
            # por cima. De qualquer forma, não se aceita o que não se emitiu.
            raise SegredoRecusado("segredo desconhecido")

        if not apresentado:
            raise SegredoRecusado("segredo inválido")

        if pairing.e_resumo(device.agent_secret):
            confere = hmac.compare_digest(
                pairing.resumo_de_segredo(apresentado), device.agent_secret
            )
        else:
            # Linha de antes desta mudança: o texto puro ainda está na coluna.
            # Compara como antes e, acertando, **sobe sozinha** para o resumo.
            # É migração sem parada e sem passo manual: cada agente converte a
            # própria linha na primeira vez que se identifica, e um agente que
            # nunca mais aparecer não tranca ninguém.
            confere = hmac.compare_digest(apresentado, device.agent_secret)
            if confere:
                device.agent_secret = pairing.resumo_de_segredo(apresentado)
                logger.info("segredo do aparelho %s convertido para resumo", device_id)

        if not confere:
            raise SegredoRecusado("segredo inválido")

        # Provou que recebeu: o texto puro que esperava por ele não é mais
        # necessário, e o que não é necessário não fica no banco.
        if device.agent_secret_pendente:
            device.agent_secret_pendente = None
        db.commit()
        return None, True


@app.websocket("/ws/agent")
async def agent_ws(websocket: WebSocket) -> None:
    """Canal do agente desktop.

    Fluxo: o agente envia `hello` (identificação), o backend responde
    `welcome` e o registra como online. Se o dispositivo ainda não está
    pareado, o backend envia um `pair_code` para o agente exibir; quando o
    usuário reivindica o código no app, o agente recebe `paired`. Em seguida o
    agente envia `heartbeat` periodicamente, respondido com `ack`.
    """
    await websocket.accept()
    device_id: str | None = None
    paired_notified = False
    try:
        # A primeira mensagem precisa ser um hello.
        first = await websocket.receive_json()
        try:
            message = parse_client_message(first)
        except ValueError:
            await websocket.send_json(Error(message="mensagem inválida").model_dump())
            await websocket.close()
            return

        if not isinstance(message, Hello):
            await websocket.send_json(
                Error(message="esperado hello como primeira mensagem").model_dump()
            )
            await websocket.close()
            return

        # Com a API em vários processos, este computador pode não ser deste.
        # Agente novo não chega aqui (o Caddy usa o `?d=` da URL); o antigo,
        # sim, e tenta de novo - cada tentativa cai num processo diferente.
        # Antes de qualquer consulta ao banco: recusar tem de ser barato.
        if not fatias.minha(message.device_id):
            await websocket.close(code=CODIGO_OUTRO_PROCESSO)
            return

        device_id = message.device_id
        hostname = message.hostname
        os_name = message.os
        maquina = message.maquina

        # Cheio: recusa antes de qualquer trabalho (ver `ENTRADAS_SIMULTANEAS`).
        global _entrando
        if _entrando >= ENTRADAS_SIMULTANEAS:
            await websocket.close(code=CODIGO_OCUPADO)
            return

        # **Antes** de registrar. Registrar sobrepõe a conexão anterior daquele
        # device_id, então fazer isso antes de conferir o segredo entregaria a
        # arma pela culatra: bastaria um hello inválido para derrubar o agente
        # de verdade, mesmo sendo recusado logo em seguida.
        _entrando += 1
        try:
            segredo_emitido, autenticado, pareado, intro = (
                await asyncio.get_running_loop().run_in_executor(
                    _estoque_da_entrada, _entrada_do_agente, message
                )
            )
        except SegredoRecusado as recusa:
            logger.warning("agente recusado (%s): %s", recusa, device_id)
            await websocket.send_json(Error(message=str(recusa)).model_dump())
            await websocket.close(code=4401)
            return
        finally:
            _entrando -= 1

        info = registry.register(message)
        manager.register(device_id, websocket)
        await fatias.entrou(device_id, info.as_dict())
        logger.info("agente conectado: %s (%s)", device_id, message.hostname)
        await websocket.send_json(
            Welcome(
                server_version=settings.version,
                # Credencial de TURN **só para quem está pareado**. Ela ia junto
                # com todo welcome, e como o canal não autenticava, qualquer
                # pessoa abria um socket com um id inventado e recebia relay
                # válido por 12 horas — um relay aberto pago com a banda deste
                # servidor. Quem ainda não pareou não transmite nada, então não
                # precisa dela.
                ice_servers=ice_servers(f"agent-{device_id}") if pareado else [],
                secret=segredo_emitido,
            ).model_dump()
        )

        # Quando a credencial de TURN foi entregue, para renovar antes de
        # vencer (ver `ice.precisa_renovar`).
        ice_entregue_em = time.monotonic() if pareado else None

        paired_notified = intro["type"] == "paired"
        await websocket.send_json(intro)

        # A agenda vai **na conexão**, e não só quando alguém edita: o
        # computador que passou a noite desligado precisa saber o que roda hoje
        # antes de a hora chegar, e ninguém vai abrir o app para "sincronizar".
        await _mandar_agenda(device_id)

        # Quem estava com a tela aberta continua lá enquanto o agente
        # reconecta: a barra precisa voltar junto.
        if viewers.count(device_id):
            await controle.avisar_agente(device_id)

        while True:
            # Com prazo, e não um `receive()` nu. Um socket TCP pode morrer sem
            # que nenhum dos lados saiba - a máquina virtual suspende, o Wi-Fi
            # troca de rede -, e o `receive()` sem prazo espera por isso para
            # sempre. O agente reconecta por outro socket e este fica pendurado,
            # vivo aos olhos do servidor, até o sistema operacional desistir.
            #
            # O agente manda `heartbeat` a cada 10s; três batidas de silêncio
            # não são rede ruim, são conexão morta.
            try:
                packet = await asyncio.wait_for(
                    websocket.receive(), timeout=SILENCIO_DO_AGENTE
                )
            except TimeoutError:
                logger.info("agente calado por %ss: %s", SILENCIO_DO_AGENTE, device_id)
                break
            if packet["type"] == "websocket.disconnect":
                break

            # Frame de tela (binário): guarda o mais recente e o oferece aos
            # apps que estão assistindo (não bloqueia; cada um envia no seu
            # ritmo, descartando frames velhos).
            if packet.get("bytes") is not None:
                frame_store.put(device_id, packet["bytes"])
                viewers.broadcast(device_id, packet["bytes"])
                continue

            text = packet.get("text")
            if text is None:
                continue
            try:
                message = parse_client_message(json.loads(text))
            except (ValueError, json.JSONDecodeError):
                await websocket.send_json(Error(message="mensagem inválida").model_dump())
                continue

            if isinstance(message, Unpair):
                # **Exige segredo provado**, e não a mera conexão. Enquanto a
                # compatibilidade com agentes antigos estiver aberta, qualquer
                # um que soubesse o `device_id` conseguiria conectar — e sem
                # esta guarda conseguiria também apagar o pareamento de outra
                # pessoa. Um botão de sabotagem, do lado errado da porta.
                if not autenticado:
                    await websocket.send_json(
                        Error(message="desparear exige o segredo do aparelho").model_dump()
                    )
                    continue
                with SessionLocal() as db:
                    device = pairing.get_device(db, device_id)
                    if device is not None:
                        pairing.remove_device(db, device_id, device.user)
                logger.info("aparelho desparelhado pelo próprio agente: %s", device_id)
                await websocket.send_json(Unpaired().model_dump())
                paired_notified = False
            elif isinstance(message, EncerrarControle):
                # Segredo provado, como no desparear: sem isso, quem soubesse o
                # `device_id` derrubaria o login do dono à vontade.
                if not autenticado:
                    await websocket.send_json(
                        Error(message="encerrar o controle exige o segredo do aparelho")
                        .model_dump()
                    )
                    continue
                await controle.encerrar(device_id)
            elif isinstance(message, ScheduleDone):
                # Segredo provado: este apaga uma automação da conta.
                if autenticado and await asyncio.to_thread(
                    _concluir_unica, device_id, message
                ):
                    await _mandar_agenda(device_id)
            elif isinstance(message, AvisoDaTela):
                viewers.notify(
                    device_id, {"type": "aviso_da_tela", "mensagem": message.mensagem}
                )
            elif isinstance(message, AppList):
                # Resposta a um pedido de lista de aplicativos: entrega a quem
                # está esperando (o endpoint HTTP que fez a pergunta).
                pending.resolve(
                    message.request_id, [a.model_dump() for a in message.apps]
                )
            elif isinstance(message, MonitorList):
                pending.resolve(
                    message.request_id,
                    {
                        "monitors": [m.model_dump() for m in message.monitors],
                        "selected": message.selected,
                    },
                )
            elif isinstance(message, FileList):
                pending.resolve(
                    message.request_id,
                    {
                        "listing": message.listing.model_dump()
                        if message.listing
                        else None,
                        "error": message.error,
                    },
                )
            elif isinstance(message, FileChunk):
                # Pedaço de um arquivo indo ao celular. O `await` aqui é o que
                # segura o agente quando o celular não consome: a fila enche e
                # este socket para de ser drenado.
                download = transfers.get(message.transfer_id)
                if download is not None:
                    await download.push(message.seq, message.data)
            elif isinstance(message, FileDone):
                # Serve aos dois sentidos: fim de um download (fila) ou a
                # confirmação de um envio (pedido pendente).
                download = transfers.get(message.transfer_id)
                if download is not None:
                    await download.finish(message.ok, message.detail)
                else:
                    pending.resolve(
                        message.transfer_id,
                        {"ok": message.ok, "detail": message.detail},
                    )
            elif isinstance(message, ClipboardImageSet):
                pending.resolve(message.request_id, {"error": message.error})
            elif isinstance(message, Clipboard):
                pending.resolve(
                    message.request_id,
                    {
                        "text": message.text,
                        "files": [f.model_dump() for f in message.files],
                        "ignored": message.ignored,
                        "image": message.image,
                        "image_mime": message.image_mime,
                        "image_width": message.image_width,
                        "image_height": message.image_height,
                    },
                )
            elif isinstance(message, ClipboardChanged):
                # Aviso sem pedido: vai para quem estiver com a tela aberta.
                # Se ninguém estiver, some - e é o certo: guardar o que alguém
                # copiou no computador para entregar depois seria guardar
                # justamente o tipo de coisa que não se deve guardar.
                enviados = viewers.notify(
                    device_id, {"type": "clipboard", "text": message.text}
                )
                logger.debug("área de transferência → %s viewer(s)", enviados)
            elif isinstance(message, Foreground):
                # Primeiro plano: o `None` é resposta legítima (nenhuma janela
                # em foco), então vai como está para quem perguntou.
                pending.resolve(
                    message.request_id,
                    {"app": message.app.model_dump() if message.app else None},
                )
            elif isinstance(message, KeepAwakeState):
                pending.resolve(
                    message.request_id,
                    {
                        "enabled": message.enabled,
                        "holding": message.holding,
                        "source": message.source,
                    },
                )
            elif isinstance(message, LaunchManyResult):
                pending.resolve(
                    message.request_id,
                    {"results": [r.model_dump() for r in message.results]},
                )
            elif isinstance(message, AutomationResult):
                # Uma resposta só, no fim da sequência inteira. O `error` sobe
                # mesmo quando `ok` é verdadeiro: é onde cabe o aviso de que a
                # janela abriu mas não foi para o lugar pedido - aviso não é
                # falha, e esconder não ajudaria ninguém.
                pending.resolve(
                    message.request_id,
                    {"results": [r.model_dump() for r in message.results]},
                )
            elif isinstance(message, (ResultadoDeVoz, EstadoDaVoz)):
                pending.resolve(
                    message.request_id,
                    message.model_dump(exclude={"type", "request_id"}),
                )
            elif isinstance(message, PresentationState):
                pending.resolve(
                    message.request_id,
                    {
                        "on": message.on,
                        "auto": message.auto,
                        "detected": message.detected,
                        "supported": message.supported,
                    },
                )
            elif isinstance(message, BrightnessState):
                # O erro vai junto em vez de virar exceção: quem pediu precisa
                # saber *por que* não deu (monitor externo, por exemplo), e um
                # 500 genérico jogaria fora a única explicação que existe.
                pending.resolve(
                    message.request_id,
                    {"level": message.level, "error": message.error},
                )
            elif isinstance(message, SystemStats):
                # Métricas medidas: entrega a quem pediu (o endpoint HTTP).
                pending.resolve(message.request_id, message.stats.model_dump())
            elif isinstance(message, (WebrtcAnswer, WebrtcIce)):
                # Sinalização de volta: acha o app daquela sessão e repassa.
                # `by_session` confere que a sessão é deste dispositivo — sem
                # isso, um agente poderia responder na sessão de outro PC.
                viewer = viewers.by_session(message.session_id, device_id)
                if viewer is None:
                    logger.info(
                        "sinalização descartada: sessão %s não é de %s",
                        message.session_id,
                        device_id,
                    )
                else:
                    viewer.signal(to_viewer(message.model_dump()))
            elif isinstance(message, Hello):
                # Re-identificação (ex.: após reconexão na mesma sessão). Só
                # do mesmo computador: trocar de id no meio da conexão pularia
                # a conferência do segredo e a do processo dono.
                if message.device_id != device_id:
                    await websocket.send_json(
                        Error(message="hello de outro computador").model_dump()
                    )
                    continue
                hostname = message.hostname
                os_name = message.os
                maquina = message.maquina
                registry.register(message)
                manager.register(device_id, websocket)
                await websocket.send_json(
                    Welcome(
                        server_version=settings.version,
                        ice_servers=ice_servers(f"agent-{device_id}"),
                    ).model_dump()
                )
                ice_entregue_em = time.monotonic()
            else:  # Heartbeat
                registry.heartbeat(device_id)
                await websocket.send_json(Ack().model_dump())
                # Detecta mudanças de pareamento entre heartbeats:
                #  - vinculado agora → avisa o agente (`paired`);
                #  - desvinculado no app → gera e reexibe um novo código, para o
                #    usuário poder reparear sem reiniciar o agente.
                now_paired = await _pareado(device_id)
                if now_paired and not paired_notified:
                    email = await asyncio.to_thread(_paired_email, device_id)
                    # O segredo vai junto do aviso de pareamento: é o instante
                    # em que ele nasce (`pairing.claim` o sorteia), e é a única
                    # vez que o servidor pode entregá-lo. Guardar para depois
                    # deixaria o aparelho pareado e sem segredo por um tempo —
                    # que é exatamente a janela de adoção por quem chegar antes.
                    await websocket.send_json(
                        Paired(
                            user_email=email,
                            secret=await asyncio.to_thread(_segredo_do_aparelho, device_id),
                        ).model_dump()
                    )
                    # O servidor acabou de entregar o segredo por este socket:
                    # daqui em diante ele é uma conexão autenticada. Sem isto,
                    # parear e desistir em seguida exigiria reconectar antes de
                    # poder desparear — e ninguém entenderia por quê.
                    autenticado = True
                    paired_notified = True
                elif not now_paired and paired_notified:
                    paired_notified = False
                    with SessionLocal() as db:
                        code = pairing.create_pairing_request(
                            db,
                            device_id,
                            hostname,
                            os_name,
                            settings.pairing_ttl_seconds,
                            maquina=maquina,
                        )
                    await websocket.send_json(
                        PairCode(
                            code=code, expires_in_seconds=settings.pairing_ttl_seconds
                        ).model_dump()
                    )
                # Credencial de TURN nova para o agente pareado: a primeira, se
                # ele pareou depois de conectar, ou a renovação antes de a
                # anterior vencer. Vai num `welcome` porque é a mensagem que
                # todo agente já sabe ler no meio da conexão — inclusive os
                # que já estão instalados, sem precisar atualizá-los.
                if now_paired and precisa_renovar(
                    ice_entregue_em, time.monotonic(), settings.turn_ttl_seconds
                ):
                    await websocket.send_json(
                        Welcome(
                            server_version=settings.version,
                            ice_servers=ice_servers(f"agent-{device_id}"),
                        ).model_dump()
                    )
                    ice_entregue_em = time.monotonic()
    except WebSocketDisconnect:
        pass
    finally:
        if device_id is not None:
            if encerrar_agente(device_id, websocket):
                await fatias.saiu(device_id)
                logger.info("agente desconectado: %s", device_id)
            else:
                logger.info(
                    "conexão antiga de %s encerrada; a nova continua", device_id
                )


def encerrar_agente(device_id: str, websocket) -> bool:
    """Desfaz o registro **desta** conexão. Devolve se o agente ficou offline.

    Existe por causa de uma assimetria que só aparece na reconexão. O
    `manager.unregister` já conferia se a conexão registrada era esta antes de
    remover; o registro de presença e o último quadro da tela não conferiam
    nada. Só que o agente volta por um **socket novo** enquanto o antigo ainda
    está pendurado — a conexão meio-aberta pode levar minutos para morrer —, e
    ao morrer ela apagava estado da sessão nova, que estava funcionando.

    É a mesma armadilha das cascatas do `User` e do estado que sobrava no app: o
    que não for descartado com cuidado não fica esquecido e inofensivo, some com
    o que é de outro.

    Função, e não o corpo do `finally`, para poder ser testada sem depender de
    duas conexões WebSocket de verdade fechando na ordem certa.
    """
    substituido = (
        manager.is_online(device_id) and manager.get(device_id) is not websocket
    )
    manager.unregister(device_id, websocket)
    if substituido:
        return False
    registry.unregister(device_id)
    frame_store.clear(device_id)
    return True


#: De quanto em quanto tempo uma sessão de tela **já aberta** reconfere se ainda
#: pode existir.
#:
#: Meio minuto é o atraso máximo entre "expulsar alguém" e a expulsão acontecer
#: de fato. Mais curto não melhora nada perceptível e multiplica consultas ao
#: banco por espectador; mais longo deixa uma janela grande justamente no
#: momento em que a pessoa está com pressa.
REVALIDAR_VIEWER_SEGUNDOS = 30


async def _vigiar_vinculo(websocket: WebSocket, credencial: dict, device_id: str) -> None:
    """Fecha a sessão de tela quando a conta deixa de poder vê-la.

    Numa tarefa à parte porque o laço principal precisa de um `receive()` que
    **nunca** seja cancelado: cancelar uma leitura de WebSocket no meio pode
    descartar a mensagem que estava chegando, e aqui as mensagens são a
    sinalização do WebRTC — perder uma é o vídeo não abrir.

    Dorme e confere, em vez de ser acordada por um evento, porque a revogação
    acontece noutro processo (uma troca de senha por HTTP) e não há evento a
    escutar. Trinta segundos é o atraso máximo entre expulsar alguém e a
    expulsão acontecer.
    """
    try:
        while True:
            await asyncio.sleep(REVALIDAR_VIEWER_SEGUNDOS)
            if not await _vinculo_vale(credencial, device_id):
                logger.info("sessão de tela revogada: %s", device_id)
                await websocket.close(code=4401)
                return
    except asyncio.CancelledError:
        pass


async def _vinculo_vale(payload: dict, device_id: str) -> bool:
    """`_vinculo_do_viewer_vale` sem parar o laço principal.

    Pela memória quando ela sabe; senão, o banco numa thread. Chamada a cada
    30 s por tela aberta: feita no laço, cada ida ao banco o segurava — e com
    centenas de telas, o servidor inteiro parava alguns segundos.
    """
    resposta = vinculos.na_memoria(payload, device_id)
    if resposta is None:
        return await asyncio.to_thread(_vinculo_do_viewer_vale, payload, device_id)
    vale, dono = resposta
    return vale and str(dono) == str(payload.get("sub"))


def _vinculo_do_viewer_vale(payload: dict, device_id: str) -> bool:
    """A conta do token ainda pode ver este dispositivo?

    Separado do `_authenticate_viewer` porque a reconferência **não** olha a
    validade do token, e isso é deliberado.

    O `exp` do access token dura 15 minutos e existe para limitar o estrago de
    um token roubado — ou seja, para limitar quantas conexões **novas** ele
    abre. Aplicá-lo a uma conexão já autenticada derrubaria toda sessão de
    controle no meio, a cada quinze minutos, e trocaria um problema de segurança
    por um defeito que qualquer usuário encontra no primeiro uso longo.

    O que precisa ser reconferido é **revogação**, e é o que esta função faz: a
    conta ainda existe, o aparelho ainda é dela, e a geração de sessão do token
    ainda é a atual. Trocar a senha, desparear o computador ou apagar a conta
    passam a fechar a tela em até `REVALIDAR_VIEWER_SEGUNDOS`.
    """
    resposta = vinculos.na_memoria(payload, device_id) or vinculos.do_banco(
        payload, device_id
    )
    vale, dono = resposta
    return vale and str(dono) == str(payload.get("sub"))


def _authenticate_viewer(token: str, device_id: str) -> dict | None:
    """Valida o token e a posse do dispositivo para assistir à tela.

    Devolve o conteúdo do token quando vale, e `None` quando não — quem chama
    precisa guardá-lo para reconferir o vínculo enquanto a sessão durar, sem ter
    de reabrir o token a cada meio minuto.

    A conferência de geração (`sessao_valida`) é a que não pode faltar: sem ela,
    trocar a senha fecharia as rotas HTTP e deixaria aberto justamente o canal
    que mostra a tela do computador e recebe teclado e mouse.
    """
    try:
        payload = decode_token(token)
    except jwt.PyJWTError:
        return None
    if payload.get("type") != "access":
        return None
    return payload if _vinculo_do_viewer_vale(payload, device_id) else None


# Paradas de transmissão agendadas por dispositivo. Ao sair o último viewer,
# o stream é mantido "aquecido" por alguns segundos antes de parar de fato —
# assim, voltar à tela logo em seguida é instantâneo (Etapa de refino #16).
#: Silêncio máximo de um agente antes de o servidor fechar a conexão.
#:
#: Três batidas do heartbeat de 10s, com folga. O par disto vive no agente
#: (`SEM_RESPOSTA`, em `client.rs`): os dois lados precisam desistir, porque a
#: conexão meio-aberta engana os dois.
SILENCIO_DO_AGENTE = 35

#: O fechamento de quem chegou ao processo que não é o dono do computador (ver
#: `app.fatias`). Da faixa 4000-4999, que o protocolo WebSocket deixa para as
#: aplicações.
CODIGO_OUTRO_PROCESSO = 4409
#: O fechamento de quem chegou com o processo cheio de entradas (ver
#: `ENTRADAS_SIMULTANEAS`). O agente tenta de novo, como em qualquer queda.
CODIGO_OCUPADO = 4429

#: Quanto o `/ws/viewer` espera pela primeira mensagem (o token).
#:
#: Sem prazo, uma conexão que nunca se identifica ficava aberta para sempre,
#: segurando memória e uma tarefa do servidor: abrir milhares delas, sem conta
#: e sem token, bastava para esgotar a VM. O app manda o token logo depois de
#: conectar; dez segundos cobrem uma rede móvel ruim.
PRAZO_DA_IDENTIFICACAO = 10

_pending_stops: dict[str, asyncio.Task] = {}
_STREAM_GRACE_SECONDS = 8

# Faixas aceitas para o ajuste de qualidade/desempenho vindo do app.
_FPS_RANGE = (1, 30)
_QUALITY_RANGE = (20, 90)
_WIDTH_RANGE = (640, 1920)


def _clamp(value: int, bounds: tuple[int, int]) -> int:
    low, high = bounds
    return max(low, min(high, value))


def _start_stream_message(auth: dict) -> dict:
    """Monta o start_stream com a qualidade pedida pelo app (ou o padrão)."""
    message: dict = {"type": "start_stream", "max_fps": settings.stream_fps}
    fps = auth.get("fps")
    if isinstance(fps, int):
        message["max_fps"] = _clamp(fps, _FPS_RANGE)
    quality = auth.get("quality")
    if isinstance(quality, int):
        message["quality"] = _clamp(quality, _QUALITY_RANGE)
    max_width = auth.get("max_width")
    if isinstance(max_width, int):
        message["max_width"] = _clamp(max_width, _WIDTH_RANGE)
    return message


async def _delayed_stop(device_id: str) -> None:
    try:
        await asyncio.sleep(_STREAM_GRACE_SECONDS)
    except asyncio.CancelledError:
        return
    _pending_stops.pop(device_id, None)
    if viewers.count(device_id) == 0:
        await manager.send_to_agent(device_id, {"type": "stop_stream"})
        frame_store.clear(device_id)


@app.websocket("/ws/viewer/{device_id}")
async def viewer_ws(websocket: WebSocket, device_id: str) -> None:
    """Canal do app para assistir à tela em tempo real.

    O app envia `{"token": "..."}` como primeira mensagem; autenticado e sendo
    dono do dispositivo, passa a receber os frames JPEG (binários) empurrados
    pelo backend. A transmissão do agente é ligada ao conectar o primeiro
    viewer e desligada alguns segundos após o último sair (stream aquecido).
    """
    await websocket.accept()
    viewer = Viewer(websocket)
    registered = False
    sender_task: asyncio.Task | None = None
    vigia: asyncio.Task | None = None
    try:
        try:
            auth = await asyncio.wait_for(
                websocket.receive_json(), timeout=PRAZO_DA_IDENTIFICACAO
            )
        except (TimeoutError, json.JSONDecodeError):
            await websocket.close(code=4401)  # não se identificou a tempo
            return
        if not isinstance(auth, dict):
            await websocket.close(code=4401)
            return
        # As duas consultas ao banco numa thread, e não no laço principal: no
        # Postgres, com as conexões ocupadas por logins, uma consulta no laço
        # esperava até 30 s por uma conexão e o processo inteiro parava junto -
        # as batidas dos computadores ligados também. No teste de carga de
        # 14/12, ~17% dos computadores caíram assim com 8.000 telas abrindo.
        credencial = await asyncio.to_thread(
            _authenticate_viewer, auth.get("token", ""), device_id
        )
        if credencial is None:
            await websocket.close(code=4401)  # não autorizado
            return

        await asyncio.to_thread(controle.identificar, viewer, credencial)
        count = viewers.add(device_id, viewer)
        registered = True
        # A barra do computador aparece agora, e não quando o vídeo começar:
        # quem está vendo a tela já está vendo a tela.
        await controle.avisar_agente(device_id)
        sender_task = asyncio.create_task(viewer.run_sender())

        # Se havia uma parada agendada, o agente ainda está transmitindo
        # (aquecido): cancela a parada e a entrada é instantânea. Senão, e
        # sendo o primeiro viewer, liga a transmissão (cold start) com a
        # qualidade que o app pediu no handshake.
        pending = _pending_stops.pop(device_id, None)
        if pending is not None:
            pending.cancel()
        elif count == 1:
            await manager.send_to_agent(
                device_id, _start_stream_message(auth)
            )

        # Oferece o último frame guardado, se houver (exibe algo na hora).
        cached = frame_store.get(device_id)
        if cached is not None:
            viewer.offer(cached)

        # Daqui em diante os frames são empurrados pelo sender. O que chega do
        # app é sinalização de WebRTC, repassada ao agente com o `session_id`
        # desta conexão.
        # A revalidação vive numa tarefa própria, e **não** num prazo em volta
        # do `receive()`. A primeira versão fazia isso, e estava errada:
        # `asyncio.wait_for` **cancela** a leitura quando o prazo estoura, e uma
        # leitura de WebSocket cancelada no meio pode levar junto a mensagem que
        # estava chegando. O sintoma foi um teste de sinalização que falhava em
        # duas execuções de cada três — e em produção seria uma oferta de WebRTC
        # perdida de vez em quando, com o vídeo "às vezes não abre".
        #
        # Com a tarefa separada, o `receive()` nunca é interrompido: quem
        # verifica dorme, confere e fecha o socket se o vínculo caiu.
        vigia = asyncio.create_task(_vigiar_vinculo(websocket, credencial, device_id))
        while True:
            packet = await websocket.receive()
            if packet["type"] == "websocket.disconnect":
                break
            text = packet.get("text")
            if text is None:
                continue
            try:
                incoming = json.loads(text)
            except json.JSONDecodeError:
                viewer.signal({"type": "error", "message": "json inválido"})
                continue
            if not is_signaling(incoming):
                continue  # mensagem desconhecida: ignorada, não é erro fatal
            try:
                outgoing = to_agent(incoming, viewer.session_id)
            except SignalingError as exc:
                viewer.signal({"type": "error", "message": str(exc)})
                continue
            if not await manager.send_to_agent(device_id, outgoing):
                viewer.signal(
                    {"type": "error", "message": "computador não está conectado"}
                )
    except WebSocketDisconnect:
        pass
    finally:
        if vigia is not None:
            vigia.cancel()
        if sender_task is not None:
            sender_task.cancel()
        if registered:
            remaining = viewers.remove(device_id, viewer)
            # Avisa o agente que a sessão morreu, para ele soltar a conexão
            # WebRTC correspondente em vez de mantê-la pendurada.
            await manager.send_to_agent(device_id, close_session(viewer.session_id))
            await controle.avisar_agente(device_id)
            if remaining == 0 and device_id not in _pending_stops:
                # Agenda a parada com carência (mantém o stream aquecido).
                _pending_stops[device_id] = asyncio.create_task(
                    _delayed_stop(device_id)
                )
