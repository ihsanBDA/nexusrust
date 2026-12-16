#!/usr/bin/env bash
# Create the NexusRust web container on a Proxmox VE host and provision nginx
# + cloudflared inside it.
#
# Run as root ON THE PROXMOX NODE (not inside a container):
#   ./deploy/setup-proxmox-lxc.sh
#
# Overridable through the environment:
#   CTID=210                 container id
#   CT_HOSTNAME=nexusrust
#   CORES=2  MEMORY=1024  SWAP=512  DISK=40
#   STORAGE=local-lvm        rootfs storage
#   TEMPLATE_STORAGE=local   where the Debian template lives
#   BRIDGE=vmbr0
#   TEMPLATE=debian-12-standard_12.7-1_amd64.tar.zst   (default: newest 12)
#   CLOUDFLARE_TUNNEL_TOKEN=<token>   installs the tunnel service when set
#
# Defaults match the plan: unprivileged Debian 12, 2 vCPU, 1 GiB RAM,
# 40 GiB disk, vmbr0, nginx serving /var/www/nexusrust.

set -euo pipefail

CTID="${CTID:-210}"
CT_HOSTNAME="${CT_HOSTNAME:-nexusrust}"
CORES="${CORES:-2}"
MEMORY="${MEMORY:-1024}"
SWAP="${SWAP:-512}"
DISK="${DISK:-40}"
STORAGE="${STORAGE:-local-lvm}"
TEMPLATE_STORAGE="${TEMPLATE_STORAGE:-local}"
BRIDGE="${BRIDGE:-vmbr0}"
TEMPLATE="${TEMPLATE:-}"
CLOUDFLARE_TUNNEL_TOKEN="${CLOUDFLARE_TUNNEL_TOKEN:-}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
NGINX_CONF="$SCRIPT_DIR/nginx-nexusrust.conf"

say() { printf '\n==> %s\n' "$1"; }
die() { printf 'setup-proxmox-lxc: %s\n' "$1" >&2; exit 1; }

[ "$(id -u)" -eq 0 ] || die "run as root on the Proxmox node"
command -v pct >/dev/null || die "pct not found: this script runs on a Proxmox VE host"
command -v pveam >/dev/null || die "pveam not found"
[ -f "$NGINX_CONF" ] || die "missing $NGINX_CONF (run from the repo's deploy/ directory)"

if pct status "$CTID" >/dev/null 2>&1; then
  die "container $CTID already exists; pick another CTID or remove it first"
fi

# --- template --------------------------------------------------------------

if [ -z "$TEMPLATE" ]; then
  say "Looking up the newest Debian 12 template"
  pveam update >/dev/null
  TEMPLATE="$(pveam available --section system \
    | awk '/debian-12-standard/ {print $2}' | sort -V | tail -n 1)"
fi
[ -n "$TEMPLATE" ] || die "no debian-12-standard template available; pass TEMPLATE=<file>"

VOLID="$TEMPLATE_STORAGE:vztmpl/$TEMPLATE"
if ! pveam list "$TEMPLATE_STORAGE" | awk '{print $1}' | grep -qx "$VOLID"; then
  say "Downloading $TEMPLATE"
  pveam download "$TEMPLATE_STORAGE" "$TEMPLATE"
fi
TEMPLATE_PATH="$(pvesm path "$VOLID")"
[ -f "$TEMPLATE_PATH" ] || die "template path not found: $TEMPLATE_PATH"

# --- container -------------------------------------------------------------

say "Creating unprivileged LXC $CTID ($CT_HOSTNAME)"
pct create "$CTID" "$TEMPLATE_PATH" \
  --hostname "$CT_HOSTNAME" \
  --description "NexusRust website + release mirror (nexusrust.defortz.my.id)" \
  --cores "$CORES" \
  --memory "$MEMORY" \
  --swap "$SWAP" \
  --rootfs "$STORAGE:$DISK" \
  --net0 "name=eth0,bridge=$BRIDGE,ip=dhcp,firewall=1" \
  --unprivileged 1 \
  --onboot 1 \
  --tags "nexusrust,web"

pct start "$CTID"

say "Waiting for the container and its network"
ready=0
for _ in $(seq 1 30); do
  if pct exec "$CTID" -- bash -c 'getent hosts deb.debian.org >/dev/null 2>&1'; then
    ready=1
    break
  fi
  sleep 2
done
[ "$ready" -eq 1 ] || die "container $CTID has no DNS/network after 60s"

# --- packages --------------------------------------------------------------

say "Installing nginx, rsync and the Cloudflare repository"
pct exec "$CTID" -- bash -c '
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
for attempt in 1 2 3 4 5; do
  apt-get update && break
  echo "apt-get update failed, retry $attempt/5"
  sleep 3
done
apt-get install -y --no-install-recommends \
  nginx rsync curl ca-certificates gnupg lsb-release
install -d -m 0755 /usr/share/keyrings
curl -fsSL https://pkg.cloudflare.com/cloudflare-main.gpg \
  -o /usr/share/keyrings/cloudflare-main.gpg
echo "deb [signed-by=/usr/share/keyrings/cloudflare-main.gpg] https://pkg.cloudflare.com/cloudflared $(lsb_release -cs) main" \
  > /etc/apt/sources.list.d/cloudflared.list
apt-get update
apt-get install -y --no-install-recommends cloudflared
cloudflared --version
'

# --- layout ----------------------------------------------------------------

say "Creating /var/www/nexusrust"
pct exec "$CTID" -- bash -c '
set -euo pipefail
install -d -o root -g www-data -m 0755 /var/www/nexusrust
install -d -o root -g www-data -m 0755 /var/www/nexusrust/public
install -d -o root -g www-data -m 0755 /var/www/nexusrust/releases
if [ ! -f /var/www/nexusrust/public/index.html ]; then
  cat > /var/www/nexusrust/public/index.html <<HTML
<!doctype html><meta charset="utf-8"><title>NexusRust</title>
<h1>NexusRust deployment pending</h1>
<p>Container is ready. Run deploy/deploy-web.sh to publish the site.</p>
HTML
  chown root:www-data /var/www/nexusrust/public/index.html
fi
'

# --- nginx vhost -----------------------------------------------------------

say "Installing the NexusRust vhost"
pct push "$CTID" "$NGINX_CONF" /etc/nginx/sites-available/nexusrust.conf --perms 0644
pct exec "$CTID" -- bash -c '
set -euo pipefail
ln -sf /etc/nginx/sites-available/nexusrust.conf /etc/nginx/sites-enabled/nexusrust.conf
rm -f /etc/nginx/sites-enabled/default
nginx -t
systemctl enable nginx
systemctl restart nginx
'

# --- cloudflare tunnel -----------------------------------------------------

if [ -n "$CLOUDFLARE_TUNNEL_TOKEN" ]; then
  say "Installing the Cloudflare Tunnel service"
  pct exec "$CTID" -- cloudflared service install "$CLOUDFLARE_TUNNEL_TOKEN"
  pct exec "$CTID" -- bash -c 'systemctl enable --now cloudflared && systemctl --no-pager --lines=5 status cloudflared || true'
else
  say "Cloudflare Tunnel not installed (no CLOUDFLARE_TUNNEL_TOKEN)"
  cat <<HINT
Create a tunnel in the Cloudflare dashboard (Networks -> Tunnels), add a
public hostname:

    nexusrust.defortz.my.id  ->  HTTP  ->  localhost:80

Copy the tunnel token, then run on this node:

    pct exec $CTID -- cloudflared service install <TOKEN>
    pct exec $CTID -- systemctl enable --now cloudflared

HINT
fi

ip="$(pct exec "$CTID" -- hostname -I 2>/dev/null | awk '{print $1}')"

cat <<EOF

Container ready: $CTID ($CT_HOSTNAME), ${CORES} vCPU, ${MEMORY} MiB RAM, ${DISK} GiB on ${STORAGE}
Address: ${ip:-dhcp pending}

Next:
  1. install the tunnel service (above) and point the hostname at localhost:80
  2. publish the site from the repo checkout:
       ./deploy/deploy-web.sh --root /var/www/nexusrust     # inside the container
     or copy the repo there and run it there
  3. add a release, then re-run the deploy script to refresh latest.json

Verify:
  pct exec $CTID -- nginx -t
  pct exec $CTID -- curl -sI http://127.0.0.1/ | head -n 1
  curl -sI https://nexusrust.defortz.my.id/ | head -n 1
EOF
