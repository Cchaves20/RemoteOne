#!/bin/bash
# Anota a cada 5 s, durante um teste de carga, o que as conexões do Postgres
# estão fazendo: quantas há, em que estado e esperando o quê. É para achar
# quem segura as conexões quando o estoque da API acaba ("QueuePool limit").
#
# No A1, pasta ~/RemoteOne:
#   bash scripts/carga/banco.sh iniciar    # antes do teste
#   bash scripts/carga/banco.sh parar      # depois; o arquivo é ~/carga-banco.txt
set -u
ARQUIVO="$HOME/carga-banco.txt"
PID="$HOME/carga-banco.pid"
COMPOSE="sudo docker compose -f $HOME/RemoteOne/deploy/docker-compose.lite.yml"

case "${1:-}" in
  iniciar)
    [ -f "$PID" ] && kill -0 "$(cat "$PID")" 2>/dev/null && { echo "já está anotando"; exit 0; }
    : > "$ARQUIVO"
    (
      while true; do
        {
          echo "== $(date -u '+%H:%M:%S')"
          $COMPOSE exec -T db psql -U deskside -d deskside -tA -F ' ' -c "
            SELECT count(*), state, coalesce(wait_event_type,'-'), coalesce(wait_event,'-'),
                   max(round(extract(epoch FROM now() - state_change)))::int AS seg_no_estado,
                   left(regexp_replace(coalesce(max(query),''), '\s+', ' ', 'g'), 80)
            FROM pg_stat_activity WHERE datname = 'deskside' AND pid <> pg_backend_pid()
            GROUP BY state, wait_event_type, wait_event ORDER BY 1 DESC" 2>&1
        } >> "$ARQUIVO"
        sleep 5
      done
    ) > /dev/null 2>&1 &
    echo $! > "$PID"
    echo "anotando em $ARQUIVO (processo $(cat "$PID"))" ;;
  parar)
    [ -f "$PID" ] && kill "$(cat "$PID")" 2>/dev/null; rm -f "$PID"; echo "parado: $ARQUIVO" ;;
  *) echo "uso: $0 iniciar|parar"; exit 1 ;;
esac
