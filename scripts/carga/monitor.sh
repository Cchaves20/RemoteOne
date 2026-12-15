#!/bin/bash
# Anota, a cada minuto, o que cada serviço da A1 gasta durante um teste de
# carga: processador e memória de cada contêiner, a memória livre da máquina,
# a carga e o tráfego da placa de rede.
#
# No A1, pasta ~/RemoteOne:
#
#   bash scripts/carga/monitor.sh iniciar     # roda em segundo plano
#   bash scripts/carga/monitor.sh resumo      # mostra o que foi anotado
#   bash scripts/carga/monitor.sh parar
#
# O arquivo fica em ~/carga-monitor.csv (o `iniciar` começa um novo).
set -u
ARQUIVO="$HOME/carga-monitor.csv"
PID="$HOME/carga-monitor.pid"
INTERVALO="${INTERVALO:-60}"

placa() { ip route show default | awk '{print $5; exit}'; }

bytes() { # bytes recebidos e enviados pela placa
  awk -v p="$(placa):" '$1==p {print $2, $10}' /proc/net/dev
}

anotar() {
  echo "hora,servico,cpu_pct,memoria_mb,livre_mb,carga1,rede_in_mbit,rede_out_mbit" > "$ARQUIVO"
  read -r in0 out0 < <(bytes)
  t0=$(date +%s)
  while true; do
    sleep "$INTERVALO"
    agora=$(date +%s)
    read -r in1 out1 < <(bytes)
    dt=$((agora - t0))
    rin=$(awk -v a="$in0" -v b="$in1" -v t="$dt" 'BEGIN{printf "%.1f", (b-a)*8/t/1e6}')
    rout=$(awk -v a="$out0" -v b="$out1" -v t="$dt" 'BEGIN{printf "%.1f", (b-a)*8/t/1e6}')
    in0=$in1; out0=$out1; t0=$agora
    livre=$(awk '/MemAvailable/ {printf "%d", $2/1024}' /proc/meminfo)
    carga=$(cut -d' ' -f1 /proc/loadavg)
    hora=$(date '+%Y-%m-%d %H:%M:%S')
    sudo docker stats --no-stream --format '{{.Name}};{{.CPUPerc}};{{.MemUsage}}' |
      while IFS=';' read -r nome cpu mem; do
        usado=${mem%% /*}
        mb=$(echo "$usado" | awk '
          /GiB/ {sub("GiB",""); printf "%.0f", $1*1024; next}
          /MiB/ {sub("MiB",""); printf "%.0f", $1; next}
          /KiB/ {sub("KiB",""); printf "%.1f", $1/1024; next}
          {printf "%s", $1}')
        echo "$hora,$nome,${cpu%\%},$mb,$livre,$carga,$rin,$rout" >> "$ARQUIVO"
      done
  done
}

resumo() {
  [ -f "$ARQUIVO" ] || { echo "nada anotado em $ARQUIVO"; exit 1; }
  echo "de $(sed -n 2p "$ARQUIVO" | cut -d, -f1) a $(tail -1 "$ARQUIVO" | cut -d, -f1)"
  awk -F, 'NR>1 {
      s=$2
      if (!(s in primeiro)) primeiro[s]=$4
      ultimo[s]=$4
      if ($4+0 > mmax[s]+0) mmax[s]=$4
      if ($3+0 > cmax[s]+0) cmax[s]=$3
      csoma[s]+=$3; n[s]++
      if (!livre_min || $5+0 < livre_min) livre_min=$5
      if ($6+0 > carga_max) carga_max=$6
      if ($7+0 > in_max) in_max=$7
      if ($8+0 > out_max) out_max=$8
    }
    END {
      printf "%-28s %10s %10s %10s %9s %9s\n", "serviço", "mem início", "mem fim", "mem máx", "cpu méd", "cpu máx"
      for (s in n) printf "%-28s %8s MB %8s MB %8s MB %8.1f%% %8.1f%%\n", s, primeiro[s], ultimo[s], mmax[s], csoma[s]/n[s], cmax[s]
      printf "\nmemória livre mínima: %s MB · carga máxima: %s · rede máx: %s Mbit/s entrando, %s saindo\n", livre_min, carga_max, in_max, out_max
    }' "$ARQUIVO"
}

case "${1:-}" in
  iniciar)
    if [ -f "$PID" ] && kill -0 "$(cat "$PID")" 2>/dev/null; then
      echo "já está anotando (processo $(cat "$PID"))"; exit 0
    fi
    sudo true || exit 1  # pede a senha do sudo agora, e não no meio do laço
    nohup bash "$0" _anotar > /dev/null 2>&1 &
    echo $! > "$PID"
    echo "anotando a cada ${INTERVALO}s em $ARQUIVO (processo $!)" ;;
  _anotar) anotar ;;
  resumo) resumo ;;
  parar)
    if [ -f "$PID" ]; then kill "$(cat "$PID")" 2>/dev/null; rm -f "$PID"; echo "parado"; else echo "não estava rodando"; fi ;;
  *) echo "uso: $0 iniciar | resumo | parar"; exit 2 ;;
esac
