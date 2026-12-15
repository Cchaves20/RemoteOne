# Migrar o banco do SQLite para o Postgres

> **Feito na A1 em 14/12/2026**, às 13:43 UTC: 24 contas, 7 computadores e o
> resto copiados e conferidos, sem órfãs; a última cópia do SQLite é
> `backups/deskside-20261214-134339.db.enc`, e o volume `apidata` continua lá.
> Este guia fica para uma reinstalação ou outro servidor.

Para quando o SQLite não der mais conta das gravações dos três processos da
API (login, cadastro, pareamento): no teste de carga de 14/12, o login piorou a
partir de 16 por segundo e a chegada de milhares de celulares juntos esbarrou
nas gravações (`docs/teste-de-carga.md`). Hoje o uso real está longe disso.

O código já está pronto: a suíte inteira roda nos dois bancos no CI (job
`test-postgres`), a cópia é conferida antes e depois
(`backend/app/migrar_para_postgres.py`) e o backup sabe fazer `pg_dump`
(`backend/app/backup.py`). O Postgres é o serviço `db` do
`deploy/docker-compose.lite.yml`, desligado até você ligar o perfil.

Todos os comandos são **no A1, na pasta `~/RemoteOne/deploy`**. A senha do
Postgres nasce lá e fica só no `.env`: não a mande para ninguém.

## 1. Preparar (com o servidor no ar)

Atualize o servidor (`scripts/atualizar.cmd` no Dell) e, no A1:

```bash
cd ~/RemoteOne/deploy
grep -q '^POSTGRES_PASSWORD=' .env || echo "POSTGRES_PASSWORD=$(openssl rand -hex 24)" >> .env
grep -q '^COMPOSE_PROFILES=' .env || echo "COMPOSE_PROFILES=postgres" >> .env
sudo docker compose -f docker-compose.lite.yml up -d db
sudo docker compose -f docker-compose.lite.yml ps db
```

O `db` tem de aparecer `healthy`. A API continua no SQLite: nada mudou para
quem usa.

Agora a conferência, que só lê o SQLite:

```bash
cd ~/RemoteOne/deploy
SENHA=$(grep '^POSTGRES_PASSWORD=' .env | cut -d= -f2)
sudo docker compose -f docker-compose.lite.yml run --rm --no-deps \
  -e DESKSIDE_POSTGRES_URL="postgresql://deskside:$SENHA@db:5432/deskside" \
  api python -m app.migrar_para_postgres conferir
```

- **`pode copiar`**: siga para o passo 2.
- **`TEXTO LONGO`**: uma coluna tem valor maior que o tamanho dela. Pare e
  mande a saída para revisão — a correção é no código, não no banco.
- **`ÓRFÃS`**: linhas que apontam para uma conta ou computador que não existe
  mais (o SQLite nunca conferiu isso). São lixo; no passo 2, use
  `copiar --descartar-orfaos`.

## 2. A janela (5 a 10 minutos fora do ar)

Numa hora de pouco uso. Os computadores e os celulares reconectam sozinhos
quando a API volta.

```bash
cd ~/RemoteOne/deploy
SENHA=$(grep '^POSTGRES_PASSWORD=' .env | cut -d= -f2)

# Uma cópia do SQLite antes de tudo, cifrada como as diárias.
bash backup.sh

# Ninguém gravando no SQLite durante a cópia.
sudo docker compose -f docker-compose.lite.yml stop api api-1 api-2

# A cópia (acrescente --descartar-orfaos se a conferência achou órfãs).
sudo docker compose -f docker-compose.lite.yml run --rm --no-deps \
  -e DESKSIDE_POSTGRES_URL="postgresql://deskside:$SENHA@db:5432/deskside" \
  api python -m app.migrar_para_postgres copiar

# A API passa a usar o Postgres.
echo "DESKSIDE_DATABASE_URL=postgresql://deskside:$SENHA@db:5432/deskside" >> .env
sudo docker compose -f docker-compose.lite.yml up -d
sudo docker compose -f docker-compose.lite.yml ps
```

A cópia termina com `copiado: users=..., devices=...` e `pronto`. Se ela parar
com erro, **nada foi escrito** no Postgres (é uma transação só): volte a API com
`sudo docker compose -f docker-compose.lite.yml start api api-1 api-2` e mande
a saída para revisão.

## 3. Conferir

- `api`, `api-1`, `api-2`, `db` e `redis` como `healthy` no `ps`.
- No celular: entrar, ver os computadores, abrir a tela de um.
- A primeira cópia de segurança do Postgres:

```bash
cd ~/RemoteOne/deploy && bash backup.sh && ls -l backups | tail -3
```

Ela sai como `deskside-AAAAMMDD-HHMMSS.pgdump.enc`. A tarefa diária do backup
continua a mesma (`backup.sh` percebe sozinho que o banco agora é o Postgres).

## Voltar atrás

Enquanto ninguém tiver usado o servidor depois da troca, voltar é apagar uma
linha:

```bash
cd ~/RemoteOne/deploy
sed -i '/^DESKSIDE_DATABASE_URL=postgresql/d' .env
sudo docker compose -f docker-compose.lite.yml up -d
```

A API volta ao SQLite exatamente como estava antes da janela: o arquivo não é
tocado pela cópia. **O que foi gravado no Postgres depois da troca não volta
junto** (contas criadas, pareamentos novos). Por isso, se for voltar, volte
cedo. Mantenha o SQLite (volume `apidata`) por algumas semanas antes de pensar
em apagá-lo.

## Restaurar uma cópia do Postgres

```bash
cd ~/RemoteOne/deploy
COPIA=deskside-AAAAMMDD-HHMMSS.pgdump          # o nome, sem o .enc
sudo docker compose -f docker-compose.lite.yml run --rm --no-deps api \
  python -m app.backup --abrir "/backups/$COPIA.enc"
sudo docker compose -f docker-compose.lite.yml stop api api-1 api-2
sudo docker compose -f docker-compose.lite.yml exec -T db \
  pg_restore -U deskside -d deskside --clean --if-exists --no-owner < "backups/$COPIA"
sudo rm -f "backups/$COPIA"
sudo docker compose -f docker-compose.lite.yml start api api-1 api-2
```
