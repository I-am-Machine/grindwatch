#!/bin/bash
# Installs or updates the market server on the Linux VM (docs/marktserver.md, "Auf der Linux-VM"):
# the program built here (`cargo build --release` in /root/grindwatch), the systemd service, the
# funnel watch and its timer, and a first data folder from /root/incoming when there is none yet
# (markt-kopie.sqlite.gz, release-basis.tar.gz, server-dateien.tar.gz, as tools/vm sends them).
# Run as root. Ends with the server's health answer.
set -eu
REPO=/root/grindwatch
HOME_DIR=/srv/grindwatch
IN=/root/incoming

install -m 755 "$REPO/target/release/grindwatch" /usr/local/bin/grindwatch
install -m 755 "$REPO/tools/vm/funnel-watch.sh" /usr/local/bin/funnel-watch.sh
install -m 644 "$REPO/tools/vm/grindwatch-server.service" /etc/systemd/system/grindwatch-server.service
install -m 644 "$REPO/tools/vm/funnel-watch.service" /etc/systemd/system/funnel-watch.service
install -m 644 "$REPO/tools/vm/funnel-watch.timer" /etc/systemd/system/funnel-watch.timer

id grindwatch >/dev/null 2>&1 || useradd --system --home-dir "$HOME_DIR" --create-home --shell /usr/sbin/nologin grindwatch
mkdir -p "$HOME_DIR"
[ -f "$HOME_DIR/config.json" ] || install -m 640 "$REPO/tools/vm/config.json" "$HOME_DIR/config.json"

# First data from the PC, only where nothing lies yet (a later, final copy of the database is put
# in by hand with the service stopped).
if [ ! -f "$HOME_DIR/markt.sqlite" ] && [ -f "$IN/markt-kopie.sqlite.gz" ]; then
  gunzip -c "$IN/markt-kopie.sqlite.gz" > "$HOME_DIR/markt.sqlite"
  echo "markt.sqlite eingespielt: $(stat -c %s "$HOME_DIR/markt.sqlite") Bytes"
fi
if [ ! -d "$HOME_DIR/release" ] && [ -f "$IN/release-basis.tar.gz" ]; then
  mkdir -p "$HOME_DIR/release"
  tar xzf "$IN/release-basis.tar.gz" -C "$HOME_DIR/release"
  echo "release eingespielt: $(cat "$HOME_DIR/release/version.txt")"
fi
if [ ! -f "$HOME_DIR/markt-weitergabe.json" ] && [ -f "$IN/server-dateien.tar.gz" ]; then
  tar xzf "$IN/server-dateien.tar.gz" -C "$HOME_DIR"
  echo "Konfiguration und Meldungen eingespielt"
fi
chown -R grindwatch:grindwatch "$HOME_DIR"
chmod 750 "$HOME_DIR"

systemctl daemon-reload
systemctl enable --now grindwatch-server.service >/dev/null
systemctl restart grindwatch-server.service
sleep 3
systemctl is-active grindwatch-server.service
curl -sS -m 10 http://127.0.0.1:8787/api/v1/health; echo
