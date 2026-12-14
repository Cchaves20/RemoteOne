"""Copia o banco do SQLite para o Postgres, conferindo antes e depois.

Uso, dentro do contêiner da API, com a API parada (ver
docs/migrar-para-postgres.md):

    DESKSIDE_POSTGRES_URL=postgresql://... python -m app.migrar_para_postgres conferir
    DESKSIDE_POSTGRES_URL=postgresql://... python -m app.migrar_para_postgres copiar

A origem é o `DESKSIDE_DATABASE_URL` (o SQLite de sempre), aberta só para
leitura. O destino vem de `DESKSIDE_POSTGRES_URL`, e não da linha de comando:
a URL leva a senha, e a linha de comando fica no histórico do shell e na
lista de processos.

## O que pode dar errado, e o que este script faz

- **Texto maior que a coluna.** O SQLite ignora o tamanho declarado
  (`String(64)`) e o Postgres recusa. Uma linha assim faria a cópia parar no
  meio. `conferir` lista todas antes.
- **Linhas órfãs.** O SQLite não confere chave estrangeira (nunca ligamos o
  `PRAGMA foreign_keys`), então pode haver, por exemplo, um computador de uma
  conta que não existe mais. O Postgres recusa. `conferir` conta por tabela;
  `copiar --descartar-orfaos` as deixa para trás (e diz quantas).
- **Destino com dados.** Recusa: copiar por cima misturaria dois bancos.
- **Horários.** O SQLite devolve horários sem fuso, e o código sempre os tratou
  como UTC (`pairing._as_aware_utc`). Aqui eles entram marcados como UTC, para
  o Postgres não aplicar o fuso da sessão.
- **Contadores de id.** Inserir com o id de origem não avança a sequência do
  Postgres, e o primeiro cadastro depois da migração colidiria com o id 1. Cada
  sequência é posta no maior id copiado.

A cópia é uma transação só no destino: se qualquer coisa falhar, o Postgres
fica vazio como estava, e o SQLite nunca é tocado.
"""

from __future__ import annotations

import os
import sys
from datetime import UTC, datetime

from sqlalchemy import (
    DateTime,
    Integer,
    String,
    create_engine,
    func,
    inspect,
    select,
    text,
)
from sqlalchemy.engine import Engine

#: Linhas por ida ao destino.
LOTE = 1000


def _tabelas():
    """As tabelas da aplicação, na ordem das chaves estrangeiras (pais antes)."""
    from app import models  # noqa: F401  (registra as tabelas)
    from app.db import Base

    return Base.metadata.sorted_tables


def _motores() -> tuple[Engine, Engine]:
    from app.config import settings
    from app.db import _com_o_driver

    origem_url = settings.database_url
    if not origem_url.startswith("sqlite"):
        raise SystemExit(f"a origem precisa ser o SQLite (DESKSIDE_DATABASE_URL={origem_url})")
    destino_url = os.environ.get("DESKSIDE_POSTGRES_URL", "")
    if not destino_url.startswith(("postgresql://", "postgres://", "postgresql+")):
        raise SystemExit("defina DESKSIDE_POSTGRES_URL=postgresql://usuario:senha@db:5432/deskside")
    caminho = origem_url.split("///", 1)[-1]
    origem = create_engine(f"sqlite:///file:{caminho}?mode=ro&uri=true")
    destino = create_engine(_com_o_driver(destino_url))
    return origem, destino


def _textos_longos(origem: Engine) -> list[str]:
    problemas = []
    with origem.connect() as c:
        for tabela in _tabelas():
            for coluna in tabela.columns:
                if not isinstance(coluna.type, String) or not coluna.type.length:
                    continue
                n = c.scalar(
                    select(func.count())
                    .select_from(tabela)
                    .where(func.length(coluna) > coluna.type.length)
                )
                if n:
                    maior = c.scalar(select(func.max(func.length(coluna))))
                    problemas.append(
                        f"{tabela.name}.{coluna.name}: {n} linha(s) com mais de "
                        f"{coluna.type.length} caracteres (a maior tem {maior})"
                    )
    return problemas


def _condicao_de_orfa(tabela):
    """Onde uma linha aponta para um pai que não existe (por qualquer FK)."""
    from sqlalchemy import and_, exists, not_, or_

    condicoes = []
    for fk in tabela.foreign_keys:
        pai = fk.column.table
        condicoes.append(
            and_(
                fk.parent.is_not(None),
                not_(exists().where(fk.column == fk.parent).select_from(pai)),
            )
        )
    return or_(*condicoes) if condicoes else None


def _orfas(origem: Engine) -> dict[str, int]:
    contagem = {}
    with origem.connect() as c:
        for tabela in _tabelas():
            condicao = _condicao_de_orfa(tabela)
            if condicao is None:
                continue
            n = c.scalar(select(func.count()).select_from(tabela).where(condicao))
            if n:
                contagem[tabela.name] = n
    return contagem


def _como_utc(linha: dict, colunas_de_hora: list[str]) -> dict:
    for nome in colunas_de_hora:
        valor = linha.get(nome)
        if isinstance(valor, datetime) and valor.tzinfo is None:
            linha[nome] = valor.replace(tzinfo=UTC)
    return linha


def conferir(origem: Engine, destino: Engine) -> bool:
    ok = True
    longos = _textos_longos(origem)
    for p in longos:
        print("TEXTO LONGO:", p)
    if longos:
        ok = False
    orfas = _orfas(origem)
    for tabela, n in orfas.items():
        print(f"ÓRFÃS: {tabela}: {n} linha(s) apontando para quem não existe mais")
    if orfas:
        print("  (`copiar --descartar-orfaos` as deixa para trás)")
    nomes_destino = set(inspect(destino).get_table_names())
    with destino.connect() as c:
        cheias = [
            t.name for t in _tabelas()
            if t.name in nomes_destino
            and c.scalar(select(func.count()).select_from(t))
        ]
    if cheias:
        print("DESTINO COM DADOS:", ", ".join(cheias))
        ok = False
    with origem.connect() as c:
        total = {t.name: c.scalar(select(func.count()).select_from(t)) for t in _tabelas()}
    print("origem:", ", ".join(f"{k}={v}" for k, v in total.items() if v))
    print("pode copiar" if ok else "NÃO copie ainda: resolva o que está acima")
    return ok


def copiar(origem: Engine, destino: Engine, descartar_orfaos: bool) -> None:
    if not conferir(origem, destino):
        raise SystemExit(1)
    orfas = _orfas(origem)
    if orfas and not descartar_orfaos:
        raise SystemExit("há linhas órfãs: rode com --descartar-orfaos para deixá-las para trás")

    from app.db import Base

    Base.metadata.create_all(destino)
    copiadas: dict[str, int] = {}
    deixadas: dict[str, int] = {}
    with origem.connect() as o, destino.begin() as d:
        for tabela in _tabelas():
            horas = [c.name for c in tabela.columns if isinstance(c.type, DateTime)]
            consulta = select(tabela)
            condicao = _condicao_de_orfa(tabela)
            if condicao is not None and descartar_orfaos:
                deixadas[tabela.name] = o.scalar(
                    select(func.count()).select_from(tabela).where(condicao)
                )
                consulta = consulta.where(~condicao)
            pk = list(tabela.primary_key.columns)
            if pk:
                consulta = consulta.order_by(*pk)
            n = 0
            lote = []
            for linha in o.execute(consulta).mappings():
                lote.append(_como_utc(dict(linha), horas))
                if len(lote) >= LOTE:
                    d.execute(tabela.insert(), lote)
                    n += len(lote)
                    lote = []
            if lote:
                d.execute(tabela.insert(), lote)
                n += len(lote)
            copiadas[tabela.name] = n
            # A sequência do id, para o próximo cadastro não colidir.
            for coluna in pk:
                if isinstance(coluna.type, Integer) and coluna.autoincrement in (True, "auto"):
                    d.execute(
                        text(
                            "SELECT setval(pg_get_serial_sequence(:t, :c), "
                            f"COALESCE((SELECT MAX({coluna.name}) FROM {tabela.name}), 0) + 1, "
                            "false)"
                        ),
                        {"t": tabela.name, "c": coluna.name},
                    )
        # A conferência final, ainda dentro da transação: não bateu, nada fica.
        for tabela in _tabelas():
            esperado = copiadas[tabela.name]
            achado = d.scalar(select(func.count()).select_from(tabela))
            if achado != esperado:
                raise SystemExit(
                    f"{tabela.name}: copiei {esperado} e o destino tem {achado}; desfeito"
                )
    print("copiado:", ", ".join(f"{k}={v}" for k, v in copiadas.items() if v))
    if any(deixadas.values()):
        print("órfãs deixadas para trás:", ", ".join(f"{k}={v}" for k, v in deixadas.items() if v))
    print("pronto: confira, troque o DESKSIDE_DATABASE_URL e suba a API")


def main() -> None:
    acao = sys.argv[1] if len(sys.argv) > 1 else ""
    origem, destino = _motores()
    if acao == "conferir":
        raise SystemExit(0 if conferir(origem, destino) else 1)
    if acao == "copiar":
        copiar(origem, destino, "--descartar-orfaos" in sys.argv)
        return
    raise SystemExit("uso: python -m app.migrar_para_postgres conferir|copiar [--descartar-orfaos]")


if __name__ == "__main__":
    main()
