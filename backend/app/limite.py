"""Limite de tentativas nos caminhos que ninguém precisa estar logado para usar.

Três endpoints são abertos por natureza — `/login`, `/signup/start` e
`/password/forgot` — e cada um paga um preço por tentativa:

- **`/login` gasta um bcrypt.** O hash é caro *de propósito*, e isso corta nos
  dois sentidos: encarece a adivinhação de senha e faz do login o jeito mais
  barato de consumir a CPU do servidor. Não é preciso nem acertar a senha; basta
  tentar. Num servidor de camada gratuita, isso derruba o serviço para todos.
- **`/signup/start` e `/password/forgot` gastam uma entrega.** SMS custa
  dinheiro, e um laço nesses dois é ao mesmo tempo uma conta a pagar e um jeito
  de encher de mensagens o telefone de outra pessoa.

## Por identificador **e** por IP

Os dois, porque cada um sozinho tem um furo grande:

- **Só por IP**: quem tem uma botnet ou uma lista de proxies tenta a mesma senha
  em mil contas, um endereço por tentativa, e nada dispara.
- **Só por conta**: qualquer pessoa tranca a sua conta de propósito. É um jeito
  de negar serviço com dez requisições.

## Espera crescente, e não conta trancada

Trancar a conta entrega ao atacante exatamente o que ele quer: você fora dela.
Aqui a conta nunca fica indisponível — o que cresce é a **espera** entre
tentativas, e ela desaparece sozinha. Cinco erros seguidos custam meio minuto;
insistir custa mais, até um teto. Quem errou a senha de verdade espera trinta
segundos uma vez; quem está varrendo senhas leva séculos.

O limite por IP é **muito** mais folgado que o por conta, e isso não é descuido:
celular em rede móvel compartilha um punhado de IPs entre milhares de pessoas
(NAT da operadora). Um limite por IP apertado tiraria do ar bairros inteiros por
causa de um vizinho que errou a senha.

## Sem sono do lado do servidor

A resposta é 429 com `Retry-After`, e **não** uma requisição que dorme. Dormir
seria dar ao atacante o que ele buscava: cada tentativa passaria a segurar uma
conexão e uma tarefa do servidor, e o limite viraria a própria arma.

## Na memória ou no Redis

Com um processo só, o contador vive nele, e reiniciar zera as contagens — o
que é aceitável porque reiniciar não está nas mãos de quem ataca.

Com a API em vários processos (`app.fatias`), cada pedido cai num processo
qualquer, e contar na memória de cada um daria a quem ataca uma tentativa a
mais por processo. Aí a conta vai para o Redis (`usar_redis`), com o mesmo
esquecimento: a chave some sozinha depois de `JANELA_SEGUNDOS` sem tentativa.
Se o Redis falhar, volta a contar na memória até ele voltar — um limite pela
metade é melhor que login fora do ar.
"""

import logging
import time
from dataclasses import dataclass, field

logger = logging.getLogger("deskside.limite")

#: O Redis compartilhado, quando a API roda em vários processos. Ver o topo.
_redis = None


def usar_redis(cliente) -> None:
    global _redis
    _redis = cliente

#: Erros seguidos que uma **conta** aguenta antes de a espera começar.
#:
#: Cinco porque errar a senha três ou quatro vezes é rotina de gente que tem
#: várias senhas parecidas, e punir isso seria punir o dono da conta.
LIMIAR_CONTA = 5

#: Erros seguidos vindos do **mesmo IP** antes de a espera começar.
#:
#: Muito mais alto, e de propósito: em rede móvel, milhares de pessoas
#: compartilham um punhado de endereços. Apertar aqui tiraria do ar quem nunca
#: errou nada.
LIMIAR_IP = 40

#: Depois de quanto tempo sem tentativa a contagem é esquecida.
#:
#: Sem esse esquecimento, um erro hoje somaria com um erro no mês que vem, e a
#: pessoa acabaria em espera longa sem ter feito nada de errado.
JANELA_SEGUNDOS = 15 * 60

#: A primeira espera, e o teto dela.
#:
#: Trinta segundos é o bastante para tornar a varredura inviável e curto o
#: bastante para quem só errou a senha não achar que o app travou. O teto existe
#: para a espera não crescer até virar, na prática, uma conta trancada.
ESPERA_INICIAL = 30
ESPERA_MAXIMA = 15 * 60


def espera_apos(falhas: int, limiar: int) -> int:
    """Quantos segundos esperar depois de `falhas` erros. Zero = pode tentar.

    Dobra a cada erro além do limiar. Dobrar e não somar porque a diferença
    aparece exatamente onde importa: somando, cem tentativas custariam meia hora
    ao atacante; dobrando, as primeiras dez já o levam ao teto e o resto do dia
    rende oito tentativas.
    """
    excedentes = falhas - limiar
    if excedentes < 0:
        return 0
    return min(ESPERA_INICIAL * 2**excedentes, ESPERA_MAXIMA)


@dataclass
class _Contagem:
    falhas: int = 0
    ultima: float = 0.0


@dataclass
class Limitador:
    """Conta falhas por chave e diz quanto falta esperar.

    O relógio entra por fora (`agora`) para os testes poderem viajar no tempo.
    Sem isso, verificar "a espera acaba depois de trinta segundos" exigiria um
    teste que dorme trinta segundos — e um teste lento é um teste que alguém
    desliga.
    """

    limiar: int
    #: O nome no Redis (`deskside:limite:<nome>:<chave>`).
    nome: str = ""
    #: Teto de chaves guardadas.
    #:
    #: Existe porque a chave vem de fora: mil e um e-mails inventados criariam
    #: mil e uma entradas, e o limite viraria um jeito de consumir a memória do
    #: servidor. Ao encher, o mais antigo sai.
    max_chaves: int = 10_000
    _contagens: dict[str, _Contagem] = field(default_factory=dict)

    def _chave_redis(self, chave: str) -> str:
        return f"deskside:limite:{self.nome}:{chave}"

    def _do_redis(self, chave: str) -> _Contagem | None:
        """A contagem guardada no Redis; `None` se não há. Levanta se ele falhar."""
        falhas, ultima = _redis.hmget(self._chave_redis(chave), "falhas", "ultima")
        if falhas is None or ultima is None:
            return None
        return _Contagem(falhas=int(falhas), ultima=float(ultima))

    def falta_esperar(self, chave: str, agora: float | None = None) -> int:
        """Segundos que ainda faltam para esta chave poder tentar. Zero = já pode."""
        if _redis is not None:
            # Relógio de parede, e não o monotônico: o Redis é lido por
            # processos diferentes, e o monotônico de cada um começa noutro
            # ponto.
            agora = time.time() if agora is None else agora
            try:
                c = self._do_redis(chave)
            except Exception:  # noqa: BLE001 - ver o topo
                logger.warning("limite sem Redis; contando na memória")
                c = self._contagens.get(chave)
        else:
            agora = time.monotonic() if agora is None else agora
            c = self._contagens.get(chave)
        if c is None or self._expirou(c, agora):
            return 0
        espera = espera_apos(c.falhas, self.limiar)
        if espera == 0:
            return 0
        restante = c.ultima + espera - agora
        # Arredonda para cima: devolver 0 quando ainda falta meio segundo diria
        # "pode tentar" para quem seria recusado no instante seguinte.
        return max(0, int(restante) + (1 if restante % 1 else 0))

    def registrar_falha(self, chave: str, agora: float | None = None) -> None:
        if _redis is not None:
            agora = time.time() if agora is None else agora
            try:
                c = self._do_redis(chave)
                if c is not None and self._expirou(c, agora):
                    c = None
                with _redis.pipeline(transaction=True) as p:
                    if c is None:
                        p.delete(self._chave_redis(chave))
                    p.hincrby(self._chave_redis(chave), "falhas", 1)
                    p.hset(self._chave_redis(chave), "ultima", agora)
                    p.expire(self._chave_redis(chave), JANELA_SEGUNDOS)
                    p.execute()
                return
            except Exception:  # noqa: BLE001 - ver o topo
                logger.warning("limite sem Redis; contando na memória")
        else:
            agora = time.monotonic() if agora is None else agora
        c = self._contagens.get(chave)
        if c is None or self._expirou(c, agora):
            c = _Contagem()
            self._contagens[chave] = c
        c.falhas += 1
        c.ultima = agora
        self._limpar(agora)

    def registrar_acerto(self, chave: str) -> None:
        """Esquece as falhas desta chave.

        Só o acerto zera, e é o que separa "errei a senha e acertei" de "estou
        varrendo senhas": quem acerta volta ao começo, quem só erra acumula.
        """
        self._contagens.pop(chave, None)
        if _redis is not None:
            try:
                _redis.delete(self._chave_redis(chave))
            except Exception:  # noqa: BLE001 - ver o topo
                logger.warning("limite sem Redis; o acerto ficou só na memória")

    def _expirou(self, c: _Contagem, agora: float) -> bool:
        return agora - c.ultima > JANELA_SEGUNDOS

    def _limpar(self, agora: float) -> None:
        """Joga fora o que expirou; se ainda estiver cheio, o mais antigo sai."""
        if len(self._contagens) <= self.max_chaves:
            return
        for chave in [k for k, c in self._contagens.items() if self._expirou(c, agora)]:
            del self._contagens[chave]
        while len(self._contagens) > self.max_chaves:
            mais_antiga = min(self._contagens, key=lambda k: self._contagens[k].ultima)
            del self._contagens[mais_antiga]


#: Os dois limitadores do processo. Um por dimensão, com limiares diferentes.
por_conta = Limitador(limiar=LIMIAR_CONTA, nome="conta")
por_ip = Limitador(limiar=LIMIAR_IP, nome="ip")


def zerar_tudo() -> None:
    """Esquece todas as contagens. Existe para os testes não vazarem um no outro."""
    por_conta._contagens.clear()
    por_ip._contagens.clear()
    por_ip_envio._contagens.clear()
    por_destino_envio._contagens.clear()


#: Entregas (SMS/e-mail) partindo do mesmo IP, antes de a espera começar.
#:
#: Separado dos outros dois porque a natureza é outra: em `/login` o que custa é
#: a **falha**, e acertar zera. Em `/signup/start` e `/password/forgot` **toda**
#: requisição custa uma entrega, dê ou não em conta criada — então o que se
#: conta aqui é a requisição, não o erro.
#:
#: Repetir para o *mesmo* destino já era barrado (`verificacao.pode_reenviar`, 60
#: segundos). O que faltava era o outro eixo: um IP varrendo mil telefones
#: diferentes, que é ao mesmo tempo uma conta a pagar e uma máquina de encher o
#: telefone de estranhos.
#:
#: Vinte é um meio: folgado para uma família atrás do mesmo IP, apertado para
#: quem está varrendo. Se algum dia o produto crescer numa rede corporativa, este
#: é o número que vai precisar subir.
LIMIAR_IP_ENVIO = 20

por_ip_envio = Limitador(limiar=LIMIAR_IP_ENVIO, nome="ip_envio")

#: Códigos mandados ao **mesmo endereço** antes de a espera começar.
#:
#: O limite por IP sozinho deixava um furo: quem tem muitos IPs (uma botnet,
#: uma lista de proxies) enche a caixa de uma vítima com códigos, um IP por
#: pedido, e a cada código novo ganha mais cinco palpites. Cinco envios em
#: quinze minutos é mais do que alguém precisa de verdade - o reenvio já
#: espera um minuto entre um e outro.
LIMIAR_DESTINO_ENVIO = 5

por_destino_envio = Limitador(limiar=LIMIAR_DESTINO_ENVIO, nome="destino_envio")


def ip_do_pedido(request) -> str:
    """O IP de quem pediu, atravessando o proxy.

    Atrás do Caddy, `request.client.host` é sempre o próprio contêiner — usar
    esse valor faria **todo mundo** compartilhar a mesma contagem, e o limite por
    IP viraria um limite global: o primeiro atacante tiraria o serviço do ar para
    todos os outros usuários.

    O endereço vem do `X-Real-IP`, que o **Caddy escreve** com o IP de quem
    conectou nele (`header_up` no Caddyfile), substituindo o que o cliente
    tenha mandado. Já foi o primeiro valor do `X-Forwarded-For`, e esse valor
    é do cliente: trocá-lo a cada pedido fugia do limite por IP. Por isso o
    `X-Forwarded-For` não é lido aqui de jeito nenhum.

    Sem o cabeçalho (testes, servidor local sem Caddy), vale a conexão.
    """
    real = (request.headers.get("x-real-ip") or "").strip()
    if real:
        return real
    return request.client.host if request.client else "desconhecido"


def _recusar(segundos: int):
    """O 429 com `Retry-After`.

    Cabeçalho **e** texto: o cabeçalho é o que um cliente bem-educado obedece
    sozinho, e o texto é o que a pessoa lê. Sem o texto, o app mostraria "erro
    429" e ninguém saberia que basta esperar.
    """
    from fastapi import HTTPException, status

    minutos = segundos // 60
    quando = f"{minutos} min" if minutos >= 1 else f"{segundos}s"
    return HTTPException(
        status_code=status.HTTP_429_TOO_MANY_REQUESTS,
        detail=f"Muitas tentativas. Tente de novo em {quando}.",
        headers={"Retry-After": str(segundos)},
    )


def cobrar_login(destino: str, ip: str) -> None:
    """Recusa a tentativa de login se ainda há espera pendente.

    A conta primeiro, o IP depois: a espera da conta é a que quase sempre
    dispara, e olhar a mais provável antes deixa a resposta mais direta.
    """
    for chave, limitador in ((destino, por_conta), (ip, por_ip)):
        falta = limitador.falta_esperar(chave)
        if falta > 0:
            raise _recusar(falta)


def punir_login(destino: str, ip: str) -> None:
    """Registra uma senha errada nas duas dimensões."""
    por_conta.registrar_falha(destino)
    por_ip.registrar_falha(ip)


def perdoar_login(destino: str, ip: str) -> None:
    """Zera a contagem da conta que acabou de entrar.

    **A conta, e não o IP.** Zerar o IP daria a quem tem uma conta válida um
    jeito de limpar o próprio orçamento entre rodadas: erra trinta vezes, entra
    na conta que é sua, erra trinta de novo. A conta zera porque quem acertou a
    senha provou ser o dono; o IP continua contando porque a máquina é a mesma.
    """
    por_conta.registrar_acerto(destino)


def cobrar_envio(ip: str, destino: str | None = None) -> None:
    """Recusa — e já contabiliza — um pedido que gasta SMS ou e-mail.

    Contabiliza na hora, e não depois, porque aqui não existe "deu errado": a
    entrega sai de qualquer forma. Esperar por um resultado que não vem deixaria
    o contador sempre em zero, e o limite existiria só no papel.

    Com `destino`, conta também por endereço: o IP limita quem pede, o destino
    protege quem recebe. Os dois são conferidos antes de qualquer um contar,
    para um pedido recusado não gastar o orçamento do outro.
    """
    pares = [(ip, por_ip_envio)]
    if destino:
        pares.insert(0, (destino.strip().lower(), por_destino_envio))
    for chave, limitador in pares:
        falta = limitador.falta_esperar(chave)
        if falta > 0:
            raise _recusar(falta)
    for chave, limitador in pares:
        limitador.registrar_falha(chave)


def cobrar_destino(destino: str) -> None:
    """Só a parte por endereço de `cobrar_envio`.

    Para as rotas que já cobraram o IP antes de saber o destino - cobrar o IP
    de novo contaria cada pedido duas vezes.
    """
    chave = destino.strip().lower()
    falta = por_destino_envio.falta_esperar(chave)
    if falta > 0:
        raise _recusar(falta)
    por_destino_envio.registrar_falha(chave)
