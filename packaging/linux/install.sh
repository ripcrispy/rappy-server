#!/bin/sh
# Install or update rappy-server as a systemd service. Run as root from the unpacked release archive:
#   sudo ./install.sh
# Creates the `rappy` system user, installs the program to /usr/local/bin and the service, and on first install a
# config at /var/lib/rappy-server/rappy.toml (from the example). An existing config, data and content are kept.
# It does not start the server, open firewall ports or touch DNS.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
home=/var/lib/rappy-server

if [ "$(id -u)" -ne 0 ]; then
  echo "install.sh: run it as root (sudo ./install.sh)" >&2
  exit 1
fi
for f in rappy-server rappy-server.service rappy.example.toml; do
  if [ ! -f "$here/$f" ]; then
    echo "install.sh: $f is missing next to install.sh (run it from the unpacked release archive)" >&2
    exit 1
  fi
done

if ! id rappy >/dev/null 2>&1; then
  useradd --system --home-dir "$home" --no-create-home --shell /usr/sbin/nologin rappy
fi
install -d -o rappy -g rappy -m 0750 "$home"

# Stop a running copy so the program file can be replaced; it is started again below.
was_running=no
if systemctl is-active --quiet rappy-server; then
  was_running=yes
  systemctl stop rappy-server
fi
install -m 0755 "$here/rappy-server" /usr/local/bin/rappy-server
install -m 0644 "$here/rappy-server.service" /etc/systemd/system/rappy-server.service

if [ ! -e "$home/rappy.toml" ]; then
  # The example's paths point out of the repository's config/ folder; here data and content sit next to it.
  sed -e 's|^data_dir = "../data"|data_dir = "data"|' -e 's|^content_dir = "../content"|content_dir = "content"|' \
    "$here/rappy.example.toml" > "$home/rappy.toml"
  chown rappy:rappy "$home/rappy.toml"
  chmod 0640 "$home/rappy.toml"
  echo "Wrote $home/rappy.toml: edit it before the first start (see LINUX.md)."
fi

systemctl daemon-reload
if [ "$was_running" = yes ]; then
  systemctl start rappy-server
  echo "Updated and restarted rappy-server."
else
  echo "Installed. Start it with: sudo systemctl enable --now rappy-server"
fi
