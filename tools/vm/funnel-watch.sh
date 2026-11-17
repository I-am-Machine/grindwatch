#!/bin/bash
# The watch of the public path of Tailscale Funnel on the Linux VM, as the tracker's funnel::watch
# does it on Windows (docs/marktserver.md, "Tailscale Funnel"): the name's addresses come from
# the public DNS (not MagicDNS, which points at the node itself and hides an outage), each ingress
# address is asked for /api/v1/health with the public name in TLS and Host (curl --resolve).
# Reachable = at least one address answers 200. Unreachable twice (30 s apart): `tailscale funnel
# reset` and the same `funnel --bg` as at the start. Every change, attempt and outcome goes with
# the time to funnel-verlauf.txt in the data folder. Run by funnel-watch.timer every 10 minutes.
set -u
NAME="${FUNNEL_NAME:-simulatedworlds.tail54f3fd.ts.net}"
PORT="${FUNNEL_PORT:-8787}"
LOG="${FUNNEL_LOG:-/srv/grindwatch/funnel-verlauf.txt}"
STATE="${FUNNEL_STATE:-/run/funnel-watch.state}"

say() { echo "$(date '+%Y-%m-%d %H:%M:%S') $*" >> "$LOG"; }

addresses() {
  # IPv4 of the public name, by DNS over HTTPS at dns.google, else cloudflare-dns.com.
  local a
  a=$(curl -sS -m 10 -H 'accept: application/dns-json' "https://dns.google/resolve?name=$NAME&type=A" 2>/dev/null | python3 -c 'import json,sys; d=json.load(sys.stdin); print("\n".join(r["data"] for r in d.get("Answer",[]) if r.get("type")==1))' 2>/dev/null)
  if [ -z "$a" ]; then
    a=$(curl -sS -m 10 -H 'accept: application/dns-json' "https://cloudflare-dns.com/dns-query?name=$NAME&type=A" 2>/dev/null | python3 -c 'import json,sys; d=json.load(sys.stdin); print("\n".join(r["data"] for r in d.get("Answer",[]) if r.get("type")==1))' 2>/dev/null)
  fi
  echo "$a"
}

check() {
  local ips ip code
  ips=$(addresses)
  if [ -z "$ips" ]; then
    # No address: no public DNS at all (no net) is "unknown"; the name unknown counts as broken.
    if curl -sS -m 10 -o /dev/null https://dns.google/ 2>/dev/null || curl -sS -m 10 -o /dev/null https://cloudflare-dns.com/ 2>/dev/null; then
      echo "broken-no-name"
    else
      echo "unknown"
    fi
    return
  fi
  for ip in $ips; do
    code=$(curl -sS -m 20 -o /dev/null -w '%{http_code}' --resolve "$NAME:443:$ip" "https://$NAME/api/v1/health" 2>/dev/null)
    if [ "$code" = "200" ]; then
      echo "ok $ip"
      return
    fi
  done
  echo "broken $(echo $ips | tr '\n' ' ')"
}

last=$(cat "$STATE" 2>/dev/null || echo "")
r=$(check)
case "$r" in
  ok*)
    [ "$last" = "ok" ] || say "öffentlich erreichbar (${r#ok })"
    echo ok > "$STATE"
    exit 0
    ;;
  unknown)
    [ "$last" = "unknown" ] || say "nicht prüfbar: kein öffentliches DNS erreichbar"
    echo unknown > "$STATE"
    exit 0
    ;;
esac
# Broken: once more after 30 s, then set Funnel up again.
sleep 30
r2=$(check)
case "$r2" in
  ok*)
    say "kurz gestört, wieder erreichbar (${r2#ok })"
    echo ok > "$STATE"
    exit 0
    ;;
esac
say "öffentlich gestört ($r2): tailscale funnel reset und neu einrichten"
reset_out=$(tailscale funnel reset 2>&1)
apply_out=$(tailscale funnel --bg --https=443 "http://127.0.0.1:$PORT" 2>&1)
say "reset: ${reset_out:-ohne Ausgabe}"
say "funnel --bg: $(echo "$apply_out" | tr '\n' ' ')"
sleep 60
r3=$(check)
say "1 min nach dem Neueinrichten: $r3"
echo "${r3%% *}" > "$STATE"
