"""Modelos de dados (tabelas)."""

from datetime import UTC, date, datetime

from sqlalchemy import Date, DateTime, ForeignKey, Integer, String, Text
from sqlalchemy.orm import Mapped, mapped_column, relationship

from app.db import Base
from app.security import nova_chave_de_sessao


def _now() -> datetime:
    return datetime.now(UTC)


class User(Base):
    __tablename__ = "users"

    id: Mapped[int] = mapped_column(primary_key=True)
    #: **Um dos dois** identifica a conta: e-mail ou telefone. Por isso os dois
    #: são nulos no banco, e a regra "exatamente um" vive no cadastro em vez de
    #: numa restrição da tabela — a alternativa seria um `CHECK` que o SQLite e
    #: o Postgres escrevem diferente, para dizer o que o único caminho de
    #: criação já garante.
    #:
    #: Únicos, e por um motivo que não é organização: são eles que se digita
    #: para entrar. Dois cadastros com o mesmo e-mail seriam duas contas que a
    #: mesma pessoa não conseguiria distinguir na hora de logar.
    email: Mapped[str | None] = mapped_column(
        String(320), unique=True, index=True, nullable=True
    )
    #: Guardado em E.164 (`+5511987654321`), nunca como foi digitado. Sem isso,
    #: "(11) 98765-4321" e "11987654321" seriam duas contas.
    phone: Mapped[str | None] = mapped_column(
        String(20), unique=True, index=True, nullable=True
    )
    hashed_password: Mapped[str] = mapped_column(String(255))
    first_name: Mapped[str] = mapped_column(String(80), default="")
    last_name: Mapped[str] = mapped_column(String(80), default="")
    #: **Não é mais preenchida.** A data de nascimento serve para uma conta só
    #: - a idade mínima, conferida no início do cadastro - e guardá-la depois
    #: disso seria guardar sem finalidade (LGPD, art. 6º, III). A coluna fica
    #: porque o SQLite não remove coluna sem refazer a tabela; `db.py` apaga o
    #: que ficou de antes.
    birth_date: Mapped[date | None] = mapped_column(Date, nullable=True)
    #: Só o dia e o mês ("04-20"), sem o ano: é o que o app precisa para dar
    #: parabéns no dia, e nada além disso. Sai da data digitada no cadastro;
    #: quem tem conta de antes informa (ou apaga) nas configurações. Nulo =
    #: sem aniversário, e o app só mostra a saudação do horário.
    aniversario: Mapped[str | None] = mapped_column(String(5), nullable=True)
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)
    #: Qual versão dos termos e da privacidade a pessoa aceitou, e quando (ver
    #: `app/termos.py`). Vazio = nunca aceitou pelo app: conta de antes do
    #: aceite, que o app pede na próxima abertura.
    termos_versao: Mapped[str] = mapped_column(String(20), default="")
    termos_aceitos_em: Mapped[datetime | None] = mapped_column(
        DateTime(timezone=True), nullable=True
    )
    # Verificação em duas etapas (TOTP). O segredo fica pendente até o usuário
    # confirmar um código; só então `totp_enabled` vira verdadeiro.
    # 255, e não 64: o segredo é guardado cifrado (`app.cofre`, ~150
    # caracteres). O SQLite ignora o tamanho declarado e aceitava; o Postgres
    # recusa o que não cabe, e ligar o 2FA dava erro 500.
    totp_secret: Mapped[str | None] = mapped_column(String(255), nullable=True)
    totp_enabled: Mapped[bool] = mapped_column(default=False)
    #: O último passo de 30 s do autenticador já aceito (ver
    #: `app/segundo_fator.py`). Um código vale por um minuto e meio; sem isto,
    #: quem o visse por cima do ombro poderia usá-lo de novo nesse intervalo.
    totp_ultimo_passo: Mapped[int | None] = mapped_column(nullable=True)
    #: Os códigos de recuperação ainda não usados, como lista JSON de resumos.
    #: Nunca o código em si: ele só existe na tela, uma vez, quando é gerado.
    recovery_codes: Mapped[str] = mapped_column(Text, default="[]")

    #: "gratis" ou "pago". Ver `app/plano.py`.
    #:
    #: Nasce **pago**, com validade de 30 dias: toda conta começa conhecendo o
    #: produto inteiro e depois cai para o grátis — nunca para bloqueada.
    plano: Mapped[str] = mapped_column(String(16), default="pago")
    #: Até quando o plano vale. Nulo com plano pago significa **sem prazo**, que
    #: é como se liga uma conta à mão antes de existir cobrança automática.
    plano_ate: Mapped[datetime | None] = mapped_column(
        DateTime(timezone=True), nullable=True
    )
    #: Quando o aviso de "seu mês completo está acabando" foi enviado.
    #:
    #: Uma data e não um booleano: quando existir um segundo aviso, ou uma
    #: renovação que precise avisar de novo, a pergunta vai ser "avisado
    #: quando?" — e um booleano já teria jogado essa informação fora.
    aviso_fim_teste_em: Mapped[datetime | None] = mapped_column(
        DateTime(timezone=True), nullable=True
    )
    #: Chave de sessão. Todo token carrega a que valia quando foi emitido, e só
    #: vale enquanto for igual a esta. Trocar a senha sorteia outra, e **todo
    #: token já emitido morre na mesma hora**.
    #:
    #: Existe porque JWT não tem como ser cancelado: ele é uma assinatura que o
    #: servidor confere sozinho, sem consultar nada — é justamente isso que o
    #: torna barato. Sem esta chave, o refresh token dura os 30 dias
    #: configurados **mesmo depois** de a senha ter sido trocada, e quem tivesse
    #: entrado na conta continuaria dentro por um mês. Trocar a senha é o que se
    #: faz exatamente quando se suspeita disso, e era o único gesto que não
    #: resolvia.
    #:
    #: Uma chave por conta, e não uma lista de tokens revogados: a lista
    #: cresceria para sempre e custaria uma consulta a mais por requisição. Aqui
    #: a conferência é um campo da mesma linha que a rota já carregou.
    #:
    #: Sorteada, e não um contador a partir de zero — ver a explicação em
    #: `security.nova_chave_de_sessao`. É a mesma armadilha de id reaproveitado
    #: que as cascatas acima resolvem para os dados, agora para a sessão.
    token_key: Mapped[str] = mapped_column(String(32), default=nova_chave_de_sessao)

    # Tudo o que pertence à conta sai junto com ela. **Todas** as coleções
    # precisam estar aqui, e a que faltar não vira uma linha esquecida e
    # inofensiva no banco — vira a linha que aparece na conta seguinte.
    #
    # O SQLite reaproveita o identificador: com uma coluna `INTEGER PRIMARY
    # KEY`, apagar a conta 1 faz a próxima nascer como 1 de novo. O que ficou
    # para trás com `user_id = 1` passa a pertencer a outra pessoa, sem nada
    # avisar. Foi assim que perfis e computadores pareados de uma conta
    # excluída reapareceram numa conta recém-criada.
    #
    # Nada disso depende de chave estrangeira do banco: o SQLite não as força
    # por padrão, e quem apaga é o SQLAlchemy, por causa destas declarações.
    devices: Mapped[list["Device"]] = relationship(
        back_populates="user", cascade="all, delete-orphan"
    )
    profiles: Mapped[list["ControlProfile"]] = relationship(
        cascade="all, delete-orphan"
    )
    automations: Mapped[list["Automation"]] = relationship(
        cascade="all, delete-orphan"
    )
    profile_layout: Mapped["ProfileLayout | None"] = relationship(
        cascade="all, delete-orphan"
    )
    password_resets: Mapped[list["PasswordReset"]] = relationship(
        cascade="all, delete-orphan"
    )
    contact_change: Mapped["PendingContactChange | None"] = relationship(
        cascade="all, delete-orphan"
    )
    #: Compras feitas nas lojas. Entra nesta lista pelo mesmo motivo que as
    #: outras: uma assinatura deixada para trás com `user_id` de uma conta
    #: apagada é reivindicada pela próxima conta que nascer com aquele id — e
    #: aqui isso significa alguém ganhando plano pago que não comprou.
    assinaturas: Mapped[list["Assinatura"]] = relationship(
        cascade="all, delete-orphan"
    )
    #: O que o widget do celular mostra. Mesma regra: a conta que nascer com
    #: este id não pode herdar o widget de outra pessoa.
    widget: Mapped["WidgetConfig | None"] = relationship(
        cascade="all, delete-orphan"
    )
    #: Os aparelhos com sessão aberta. Mesma regra: uma sessão que sobrasse
    #: apareceria na lista de "aparelhos conectados" da conta seguinte.
    sessoes: Mapped[list["Sessao"]] = relationship(cascade="all, delete-orphan")


class Sessao(Base):
    """Um aparelho com a conta aberta: o que a tela "Aparelhos conectados" lista.

    Todo token carrega o `id` daqui (`sid`), e só vale enquanto a sessão
    existir e não tiver sido encerrada. É o que permite tirar **um** aparelho
    sem derrubar os outros — a `token_key` da conta só sabe derrubar todos.

    ## A geração do refresh

    O refresh token muda a cada renovação, e cada um leva a `geracao` em que
    foi emitido. Só o da geração atual renova. Um da geração anterior chegando
    depois é sinal de cópia: o dono e quem copiou estão usando o mesmo token, e
    não há como saber qual é qual — então a sessão cai para os dois e o dono é
    avisado. A exceção é a renovação repetida em poucos segundos (ver
    `auth.FOLGA_DA_RENOVACAO`), que é rede ruim e não roubo.

    Encerrada fica marcada em vez de apagada pelo mesmo motivo do token antigo
    (`legado`): apagar deixaria o próximo pedido daquele token criar uma sessão
    nova no lugar.
    """

    __tablename__ = "sessoes"

    id: Mapped[str] = mapped_column(String(32), primary_key=True)
    user_id: Mapped[int] = mapped_column(ForeignKey("users.id"), index=True)
    #: Como o app se descreve ("iPhone · iOS 18.1"). Vazio no app antigo.
    aparelho: Mapped[str] = mapped_column(String(80), default="")
    criada_em: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)
    #: Atualizado no login e a cada renovação (de 15 em 15 minutos de uso), e
    #: não a cada pedido: uma escrita no banco por toque na tela seria caro
    #: demais para uma informação que se lê em "há 3 dias".
    ultimo_uso: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)
    geracao: Mapped[int] = mapped_column(Integer, default=0)
    geracao_em: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)
    encerrada_em: Mapped[datetime | None] = mapped_column(
        DateTime(timezone=True), nullable=True
    )
    #: Resumo do refresh token de antes das sessões, que não traz `sid`. É
    #: como o login de um app antigo continua valendo e aparece na lista.
    legado: Mapped[str | None] = mapped_column(String(64), nullable=True, index=True)


class PendingSignup(Base):
    """Um cadastro preenchido e ainda não confirmado pelo código.

    **A conta só nasce depois do código**, e é por isso que esta tabela existe
    em vez de um campo `verificado` no `User`. Duas razões, e a segunda decide:

    - Um `User` não verificado ocuparia o e-mail na restrição de unicidade. Bastaria
      alguém digitar o endereço de outra pessoa para **bloquear o cadastro dela**
      — sem nunca provar que o endereço é seu.
    - Uma conta pela metade é uma conta: apareceria em contagens, em consultas,
      e um dia em algum lugar que não esperava o `None`.

    A senha já vem com hash: entre o preenchimento e a confirmação passam
    minutos, e guardar a senha em claro nesse intervalo seria guardar em claro.
    """

    __tablename__ = "pending_signups"

    id: Mapped[int] = mapped_column(primary_key=True)
    #: O que a pessoa recebe o código: e-mail ou E.164. É a chave do fluxo, e
    #: por isso é único — dois cadastros pendentes para o mesmo destino
    #: significariam dois códigos válidos, e o segundo confundiria quem esperava
    #: o primeiro. Recomeçar substitui o anterior.
    destino: Mapped[str] = mapped_column(String(320), unique=True, index=True)
    #: "email" ou "phone". Diz por onde mandar e em qual coluna gravar no fim.
    canal: Mapped[str] = mapped_column(String(8))
    hashed_password: Mapped[str] = mapped_column(String(255))
    first_name: Mapped[str] = mapped_column(String(80))
    last_name: Mapped[str] = mapped_column(String(80))
    #: Não é mais preenchida: a idade é conferida antes de este registro nascer.
    birth_date: Mapped[date | None] = mapped_column(Date, nullable=True)
    #: Dia e mês do aniversário, que passam para a conta na confirmação.
    aniversario: Mapped[str | None] = mapped_column(String(5), nullable=True)
    #: O aceite dado no formulário, que passa para a conta na confirmação.
    termos_versao: Mapped[str] = mapped_column(String(20), default="")
    termos_aceitos_em: Mapped[datetime | None] = mapped_column(
        DateTime(timezone=True), nullable=True
    )
    #: O código também com hash. Contra quem lê o banco, um hash de seis
    #: dígitos vale pouco — são um milhão de tentativas. Vale mesmo assim: o
    #: custo é zero e tira o código de qualquer despejo acidental de tabela.
    hashed_code: Mapped[str] = mapped_column(String(255))
    expires_at: Mapped[datetime] = mapped_column(DateTime(timezone=True))
    #: Tentativas erradas. Sem este contador, seis dígitos são adivinháveis por
    #: força bruta em minutos.
    attempts: Mapped[int] = mapped_column(Integer, default=0)
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)
    #: Quando o último código saiu. Segura o "reenviar" apertado repetidamente,
    #: que em SMS é dinheiro indo embora.
    last_sent_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)


class PasswordReset(Base):
    """Um pedido de "esqueci minha senha" esperando o código.

    Tabela própria, e não o `PendingSignup` reaproveitado, por um motivo
    concreto: lá o `destino` é único, e uma pessoa que pede recuperação enquanto
    existe um cadastro pendente para o mesmo endereço derrubaria o cadastro do
    outro. São dois fluxos que podem coexistir no mesmo contato.

    Aponta para o `user_id` e não para o contato: se a pessoa trocar o e-mail
    entre pedir o código e usá-lo, o pedido continua valendo para **a conta**,
    que é o que ela quis recuperar.
    """

    __tablename__ = "password_resets"

    id: Mapped[int] = mapped_column(primary_key=True)
    user_id: Mapped[int] = mapped_column(ForeignKey("users.id"), index=True)
    #: Para onde o código foi. Guardado para a tela poder mostrar e para o
    #: `reset` achar o pedido sem expor o `user_id` ao app.
    destino: Mapped[str] = mapped_column(String(320), unique=True, index=True)
    canal: Mapped[str] = mapped_column(String(8))
    hashed_code: Mapped[str] = mapped_column(String(255))
    expires_at: Mapped[datetime] = mapped_column(DateTime(timezone=True))
    attempts: Mapped[int] = mapped_column(Integer, default=0)
    last_sent_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)


class PendingContactChange(Base):
    """Uma troca de e-mail ou telefone esperando o código.

    Existe pelo mesmo motivo do `PendingSignup`: **o contato novo só entra na
    conta depois de provado**. Antes disso a troca era imediata, e isso abria
    dois buracos de uma vez — apontar a conta para um endereço que não é seu
    (perdendo a conta na hora) e, de quebra, **ocupar aquele contato** na
    restrição de unicidade, impedindo que o dono real se cadastrasse. É
    exatamente o que o cadastro em duas etapas já fechava do outro lado.

    A chave é o `user_id`, e é única: uma troca pendente por conta. Começar
    outra substitui a anterior, e quem confirma já está autenticado — então o
    código não precisa dizer a que troca pertence, ao contrário do cadastro,
    onde não há sessão nenhuma para consultar.

    O `destino` **não** é único, de propósito. Duas pessoas podem ter uma troca
    pendente para o mesmo endereço sem que nenhuma tenha provado nada; quem
    confirmar primeiro fica com ele, e a outra recebe 409 na confirmação. Com
    unicidade aqui, bastaria começar uma troca para um endereço alheio para
    travar a troca da outra pessoa — o buraco de novo, um degrau acima.
    """

    __tablename__ = "pending_contact_changes"

    id: Mapped[int] = mapped_column(primary_key=True)
    user_id: Mapped[int] = mapped_column(
        ForeignKey("users.id"), unique=True, index=True
    )
    #: O contato novo, já normalizado (e-mail em minúsculas, telefone em E.164).
    destino: Mapped[str] = mapped_column(String(320), index=True)
    #: "email" ou "phone". Diz por onde mandar e em qual coluna gravar no fim.
    canal: Mapped[str] = mapped_column(String(8))
    hashed_code: Mapped[str] = mapped_column(String(255))
    expires_at: Mapped[datetime] = mapped_column(DateTime(timezone=True))
    attempts: Mapped[int] = mapped_column(Integer, default=0)
    last_sent_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)


class Device(Base):
    """Computador pareado, vinculado a uma conta de usuário (Etapa 5)."""

    __tablename__ = "devices"

    id: Mapped[int] = mapped_column(primary_key=True)
    device_id: Mapped[str] = mapped_column(String(64), unique=True, index=True)
    # Indexada: é por ela que se acham os computadores de uma conta. Em banco
    # antigo, o índice entra pelo `db._criar_indices`.
    user_id: Mapped[int] = mapped_column(ForeignKey("users.id"), index=True)
    name: Mapped[str] = mapped_column(String(120))
    os: Mapped[str] = mapped_column(String(32))
    hostname: Mapped[str] = mapped_column(String(120))
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)
    #: O segredo que o agente apresenta para provar que é este computador.
    #:
    #: Antes disto, o `device_id` fazia esse papel sozinho — sem nunca ter sido
    #: tratado como segredo: ele aparece no diário do servidor, no banco, em
    #: todo backup, e no caminho da URL do canal de tela. Uma linha de log
    #: vazada bastava para alguém se passar pelo computador de outra pessoa.
    #:
    #: Nasce no pareamento e morre com ele: desparear apaga a linha inteira, e
    #: parear de novo sorteia outro. É o que faz "desparear" significar alguma
    #: coisa — antes, não havia o que invalidar.
    #: **O resumo**, não o segredo. Ver `pairing.resumo_de_segredo`.
    agent_secret: Mapped[str | None] = mapped_column(String(64), nullable=True)
    #: O segredo em texto puro, **só até o agente provar que recebeu**.
    #:
    #: Existe por causa de uma janela real: quem pareia é o aplicativo, e o
    #: agente pode estar desligado nesse instante. O segredo precisa esperar por
    #: ele em algum lugar, e não dá para esperar como resumo — resumo não se
    #: reverte.
    #:
    #: É apagado na primeira conexão em que o agente apresenta o segredo certo,
    #: e não no envio: se a entrega falhar no meio, o valor continua aqui para a
    #: próxima tentativa. Apagar no envio trocaria uma exposição de segundos por
    #: um computador trancado para fora da própria conta, sem nada explicando.
    agent_secret_pendente: Mapped[str | None] = mapped_column(
        String(64), nullable=True
    )
    #: Resumo (SHA-256) do `MachineGuid` do Windows, que o agente manda ao
    #: conectar. Nunca o valor: ele sai do computador já resumido.
    #:
    #: É o que amarra o teste de 30 dias ao **computador**, e não só à conta
    #: (ver `app/teste.py`). Nulo para agente antigo, que não sabe mandá-lo — e
    #: nulo não corta o teste de ninguém.
    maquina: Mapped[str | None] = mapped_column(String(64), nullable=True)

    user: Mapped[User] = relationship(back_populates="devices")


class PairingRequest(Base):
    """Código de pareamento pendente, ligado a um device_id até ser reivindicado."""

    __tablename__ = "pairing_requests"

    id: Mapped[int] = mapped_column(primary_key=True)
    code: Mapped[str] = mapped_column(String(16), unique=True, index=True)
    device_id: Mapped[str] = mapped_column(String(64), index=True)
    hostname: Mapped[str] = mapped_column(String(120))
    os: Mapped[str] = mapped_column(String(32))
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)
    expires_at: Mapped[datetime] = mapped_column(DateTime(timezone=True))
    #: O resumo da máquina, guardado aqui entre o agente se apresentar e alguém
    #: digitar o código — é o único lugar onde ele existe nesse intervalo.
    maquina: Mapped[str | None] = mapped_column(String(64), nullable=True)


class TesteConcedido(Base):
    """Uma pessoa (e, às vezes, um computador) que já teve os 30 dias de teste.

    **Sem chave estrangeira para `users`, de propósito**: o registro precisa
    sobreviver à exclusão da conta, ou bastaria excluir e recriar para ganhar
    outro teste. Por isso só guarda resumos — nada daqui leva a um e-mail ou a
    um computador sem já se saber qual é. Ver `app/teste.py`.

    Duas formas de linha:

    - `maquina` nula: "esta pessoa teve teste", anotada no cadastro;
    - `maquina` preenchida: "esta pessoa teve teste **neste** computador",
      anotada quando uma conta em teste pareia um PC.
    """

    __tablename__ = "testes_concedidos"

    id: Mapped[int] = mapped_column(primary_key=True)
    #: SHA-256 da identidade canônica (e-mail sem `+sufixo`, ou telefone).
    conta: Mapped[str] = mapped_column(String(64), index=True)
    maquina: Mapped[str | None] = mapped_column(String(64), nullable=True, index=True)
    criado_em: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)


class ControlProfile(Base):
    """Um perfil de controle montado pelo usuário.

    Os cinco perfis que vêm com o app continuam no app: eles são código
    (atalhos de teclado), não dado. O que mora aqui são os que o usuário criou,
    e o que eles guardam é uma lista de programas para abrir.

    Fica no servidor, e não no telefone, por duas razões concretas: a conta é
    usada em mais de um aparelho (iPhone e iPad veem a mesma lista), e o app
    instalado por sideload é reinstalado com frequência — perfil guardado só no
    aparelho seria perdido junto.
    """

    __tablename__ = "control_profiles"

    id: Mapped[int] = mapped_column(primary_key=True)
    #: Identificador que o app usa. Gerado no servidor, estável para sempre.
    profile_id: Mapped[str] = mapped_column(String(64), unique=True, index=True)
    user_id: Mapped[int] = mapped_column(ForeignKey("users.id"), index=True)
    name: Mapped[str] = mapped_column(String(60))
    #: Chave de um ícone do app ("movie", "work"). Só chave: o desenho é do app,
    #: que sabe o tema e a densidade da tela.
    icon: Mapped[str] = mapped_column(String(32), default="tune")
    position: Mapped[int] = mapped_column(Integer, default=0)
    #: Programas a abrir, em JSON: `[{"name": ..., "path": ...}]`.
    #:
    #: JSON e não tabela filha porque isto é uma lista curta que só se lê
    #: inteira, nunca consultada por campo. Uma tabela custaria um join e uma
    #: migração para não ganhar nada.
    apps: Mapped[str] = mapped_column(Text, default="[]")
    #: Computadores a que o perfil se aplica, em JSON. Lista vazia = todos.
    devices: Mapped[str] = mapped_column(Text, default="[]")
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)


class Automation(Base):
    """Uma automação: a sequência de passos que um toque executa.

    Mora ao lado do `ControlProfile` e **não** dentro dele, apesar de as duas
    coisas se parecerem no editor. A diferença é uma só e aparece no uso: num
    perfil a ordem não significa nada (são botões lado a lado, e você toca no
    que quiser), enquanto numa automação a ordem é o recurso inteiro.

    Guardar as duas no mesmo objeto faria todo perfil carregar uma sequência que
    talvez não queira ter, e obrigaria o editor a explicar a diferença antes de
    servir para alguma coisa.
    """

    __tablename__ = "automations"

    id: Mapped[int] = mapped_column(primary_key=True)
    #: Identificador que o app usa. Gerado no servidor, estável para sempre.
    automation_id: Mapped[str] = mapped_column(String(64), unique=True, index=True)
    user_id: Mapped[int] = mapped_column(ForeignKey("users.id"), index=True)
    name: Mapped[str] = mapped_column(String(60))
    icon: Mapped[str] = mapped_column(String(32), default="tune")
    position: Mapped[int] = mapped_column(Integer, default=0)
    #: Os passos, em JSON. Mesmo raciocínio dos programas de um perfil: é uma
    #: lista curta que só se lê inteira, nunca consultada por campo. Uma tabela
    #: filha custaria um join e uma migração para não ganhar nada - e este
    #: projeto ainda não tem Alembic.
    steps: Mapped[str] = mapped_column(Text, default="[]")
    #: Hora do dia em que ela roda sozinha, "HH:MM". Vazio = só no toque.
    #:
    #: Texto e não `Time` porque o que se guarda é **hora local do
    #: computador**, não um instante: "18:00" significa dezoito horas onde a
    #: máquina está, e continua significando isso se ela mudar de fuso ou entrar
    #: no horário de verão. Um `Time` com fuso guardaria a resposta errada para
    #: a pergunta certa.
    schedule_time: Mapped[str] = mapped_column(String(5), default="")
    #: Dias da semana, em JSON: `[0,1,2,3,4]` (segunda=0). Vazio com hora
    #: preenchida = todos os dias.
    schedule_days: Mapped[str] = mapped_column(Text, default="[]")
    #: O dia em que ela roda **uma vez só**, "2026-12-27" no relógio do
    #: computador. Vazio = se repete. Depois de rodar, a linha é apagada.
    schedule_date: Mapped[str] = mapped_column(String(10), default="")
    #: O computador estava desligado (ou suspenso) na hora da única vez.
    schedule_missed: Mapped[bool] = mapped_column(default=False)
    #: Em qual computador ela roda. Vazio = pergunta na hora.
    #:
    #: Singular, ao contrário do perfil: um perfil é um punhado de atalhos que
    #: vale em várias máquinas, mas uma automação abre programas *daquele*
    #: computador e pode terminar suspendendo *aquela* máquina.
    device_id: Mapped[str] = mapped_column(String(64), default="")
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)


class ProfileLayout(Base):
    """A ordem dos perfis na barra, escolhida pelo usuário.

    Guarda a lista inteira de identificadores — os de fábrica junto com os
    criados —, porque a ordem é uma só. Guardar apenas a posição dos criados
    não diria onde eles entram no meio dos outros.
    """

    __tablename__ = "profile_layouts"

    user_id: Mapped[int] = mapped_column(ForeignKey("users.id"), primary_key=True)
    #: JSON com a lista de ids, na ordem.
    order: Mapped[str] = mapped_column(Text, default="[]")


class WidgetConfig(Base):
    """O que o widget do celular mostra: um computador e três botões.

    No servidor, e não no aparelho, por dois motivos. O widget do iPhone é um
    programa à parte do app, e compartilhar dados entre os dois pelo aparelho
    exigiria configurar um "App Group" à mão no portal da Apple. E a mesma
    escolha passa a valer no iPhone e no Android da mesma conta.

    Guarda também quais automações aparecem ao segurar o ícone do app.
    """

    __tablename__ = "widget_configs"

    user_id: Mapped[int] = mapped_column(ForeignKey("users.id"), primary_key=True)
    #: JSON: `{"device_id": ..., "botoes": [...], "atalhos": [...]}`.
    dados: Mapped[str] = mapped_column(Text, default="{}")


class Assinatura(Base):
    """Uma assinatura comprada na App Store ou na Play Store.

    ## Por que existe, se `User.plano` já diz se a conta é paga

    Porque `User.plano` diz **o quê** e esta tabela diz **por quê**. Sem ela,
    uma conta paga por compra na loja seria indistinguível de uma ligada à mão,
    e não haveria como responder à notificação de renovação do mês seguinte —
    ela chega identificando a transação da loja, não o e-mail de ninguém.

    A conta continua sendo a fonte da verdade para "pode usar isto?": as rotas
    perguntam ao `cobranca.plano_de`, não a esta tabela. Aqui é o registro que
    permite manter aquele campo em dia sozinho.

    ## O que **não** está guardado aqui, e é o ponto mais importante

    Nada de cartão. Nem número, nem bandeira, nem os quatro últimos dígitos, nem
    titular, nem CVV, nem endereço de cobrança. Quem cobra é a Apple ou o
    Google; o Deskside nunca vê o meio de pagamento, e por isso não há o que
    vazar daqui. Se um dia alguém propuser guardar "só os últimos quatro para
    facilitar o suporte", esta é a linha que responde não.

    ## Por que o identificador da loja vai como resumo, e não em texto

    `id_hash` é o SHA-256 de `loja:identificador`. Precisamos dele para **casar**
    uma notificação com uma conta, e casar exige só comparar — nunca reproduzir.
    Guardar o valor original daria a quem lesse uma cópia do banco um
    identificador consultável nas APIs das lojas, e no caso do Google o token de
    compra é credencial de fato. Resumo custa o mesmo e não entrega nada.

    O efeito colateral é bom: nenhuma consulta de suporte, nenhum log e nenhum
    despejo de tabela expõe a transação de ninguém.
    """

    __tablename__ = "assinaturas"

    id: Mapped[int] = mapped_column(primary_key=True)
    user_id: Mapped[int] = mapped_column(ForeignKey("users.id"), index=True)

    #: "apple" ou "google". Ver `app/assinatura.py`.
    loja: Mapped[str] = mapped_column(String(16))
    #: SHA-256 de `loja:id_original`. **Único**: é o que impede um comprovante
    #: de valer em duas contas. Sem esta restrição, bastaria uma pessoa assinar
    #: uma vez e passar o comprovante adiante para liberar quantas contas
    #: quisesse — a fraude mais barata que existe contra compra em loja.
    id_hash: Mapped[str] = mapped_column(String(64), unique=True, index=True)

    product_id: Mapped[str] = mapped_column(String(120))
    #: Ver `assinatura.Estado`.
    estado: Mapped[str] = mapped_column(String(16))
    #: "producao" ou "sandbox". Guardado, e não só conferido na hora, para uma
    #: conta liberada por engano em sandbox poder ser encontrada depois com uma
    #: consulta em vez de uma auditoria.
    ambiente: Mapped[str] = mapped_column(String(16), default="producao")

    expira_em: Mapped[datetime | None] = mapped_column(
        DateTime(timezone=True), nullable=True
    )
    #: O carimbo **da loja** do último evento aplicado. É o que descarta
    #: notificação repetida e fora de ordem — ver `assinatura.deve_aplicar`.
    visto_em: Mapped[datetime | None] = mapped_column(
        DateTime(timezone=True), nullable=True
    )

    criada_em: Mapped[datetime] = mapped_column(DateTime(timezone=True), default=_now)
    atualizada_em: Mapped[datetime] = mapped_column(
        DateTime(timezone=True), default=_now, onupdate=_now
    )
