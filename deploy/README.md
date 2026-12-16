# Deployment — nexusrust.defortz.my.id

Static site + release mirror in an unprivileged Debian 12 LXC on Proxmox VE,
served by nginx, published through a Cloudflare Tunnel.

```text
visitor ──TLS──> Cloudflare edge ──tunnel──> cloudflared (LXC)
                                                   │ 127.0.0.1:80
                                                   ▼
                                                 nginx
                                      /var/www/nexusrust/public      site
                                      /var/www/nexusrust/releases    builds + latest.json
```

No inbound port is opened on the Proxmox host. `cloudflared` makes an outbound
connection, so the container needs no public IP and no router change.

## 1. Create the container

From the repo checkout on the Proxmox node, as root:

```sh
./deploy/setup-proxmox-lxc.sh
```

Defaults: CTID `210`, hostname `nexusrust`, 2 vCPU, 1024 MiB RAM, 512 MiB swap,
40 GiB on `local-lvm`, bridge `vmbr0`, DHCP, unprivileged, Debian 12 template
(newest `debian-12-standard`), nginx and cloudflared installed. Override with
environment variables, for example:

```sh
CTID=231 STORAGE=ssd-vm BRIDGE=vmbr0 ./deploy/setup-proxmox-lxc.sh
```

If the template is not cached, the script downloads it with `pveam`.

## 2. Tunnel and DNS

Create the tunnel in the Cloudflare dashboard: **Networks → Tunnels → Create**,
then add a public hostname:

| Public hostname | Service |
| --- | --- |
| `nexusrust.defortz.my.id` | `HTTP` → `localhost:80` |

Copy the tunnel token and install the service:

```sh
pct exec 210 -- cloudflared service install <TOKEN>
pct exec 210 -- systemctl enable --now cloudflared
pct exec 210 -- systemctl status cloudflared --no-pager
```

DNS is created by the tunnel hostname (a CNAME to `<tunnel-id>.cfargotunnel.com`,
proxied). Do not also point an A record at the Proxmox host; that path is not
opened.

Passing `CLOUDFLARE_TUNNEL_TOKEN` to `setup-proxmox-lxc.sh` does these two steps
for you.

## 3. Publish the site

Run inside the container, with the repo available there:

```sh
# on the Proxmox node
pct push 210 /root/nexusrust.tar.gz /root/nexusrust.tar.gz
pct exec 210 -- bash -c 'mkdir -p /root/NexusRust && tar -xzf /root/nexusrust.tar.gz -C /root/NexusRust'
pct exec 210 -- /root/NexusRust/deploy/deploy-web.sh
```

Or from a checkout already inside the container:

```sh
./deploy/deploy-web.sh
```

The script rsyncs `website/` to `/var/www/nexusrust/public`, regenerates
`latest.json` when release artefacts exist, runs `nginx -t`, reloads nginx and
ends with a local HTTP 200 check. `--skip-nginx` runs everything except the
reload, for a laptop dry run.

## 4. Add a release

The layout the manifest script expects:

```text
/var/www/nexusrust/releases/
  latest.json
  v0.1.0/
    NexusRust-0.1.0-x86_64.msi
    NexusRust-0.1.0-x86_64-portable.zip
    NexusRust-0.1.0-universal.dmg
    NexusRust-0.1.0-x86_64.AppImage
    NexusRust-0.1.0-amd64.deb
    NexusRust-0.1.0-x86_64.rpm
    SHA256SUMS              # written by the generator
```

Copy the artefacts from the GitHub release into `v<version>/`, then:

```sh
./deploy/deploy-web.sh          # regenerates latest.json and reloads nginx
```

Only the manifest needs regenerating; the binaries are served straight from
disk with a 30-day cache.

## 5. Verify

```sh
# headers: cache, security, content type
curl -sI https://nexusrust.defortz.my.id/ | sed -n '1,20p'
curl -sI https://nexusrust.defortz.my.id/releases/latest.json | grep -i cache-control
curl -sI https://nexusrust.defortz.my.id/releases/v0.1.0/NexusRust-0.1.0-x86_64.AppImage \
  | grep -Ei 'content-type|accept-ranges|cache-control'

# resume support: must answer 206 with a Content-Range header
curl -s -o /dev/null -D - -r 0-1023 \
  https://nexusrust.defortz.my.id/releases/v0.1.0/NexusRust-0.1.0-x86_64.AppImage \
  | grep -Ei 'HTTP/|content-range|content-length'
```

Expected: `206 Partial Content`, `Accept-Ranges: bytes`,
`Cache-Control: max-age=2592000` on the binary, `no-cache` on `latest.json`,
`X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, and a
`Content-Security-Policy` that allows only same-origin scripts and styles.

## Operations notes

- **Directories**: `/var/www/nexusrust/public` is replaced on every deploy;
  `/var/www/nexusrust/releases` is only appended to. Never put hand-edited files
  in `public/`.
- **Logs**: `/var/log/nginx/nexusrust.access.log` and `nexusrust.error.log`.
  `$remote_addr` is the visitor IP because nginx trusts `CF-Connecting-IP` from
  the Cloudflare ranges listed in the vhost.
- **Cache**: `latest.json` is `no-cache`, so a new release is visible at once.
  HTML revalidates after 10 minutes; `/assets/` is cached 7 days. If you change
  a stylesheet and need it instantly, purge Cloudflare's cache for that path.
- **Deleting a release file needs a purge.** Cloudflare caches `/releases/*`
  binaries for 30 days at the edge (`Cache-Control: max-age=2592000`), so a file
  removed from disk keeps being served from cache. Normal releases never hit
  this: every version lives in its own folder. Only a wrong upload or a deleted
  version needs a purge (Cloudflare dashboard → Caching → Purge by URL).
- **HSTS**: the vhost sends `max-age=31536000`. Cloudflare terminates TLS, so the
  header is only meaningful once the hostname is proxied. Remove it before a
  temporary plain-HTTP experiment; browsers will refuse to downgrade.
- **Security headers** are declared once at server level on purpose. A location
  that adds its own `add_header` would silently drop the inherited set — use
  `expires` inside locations instead.

## Troubleshooting

| Symptom | Check |
| --- | --- |
| Cloudflare 502/1033 | `systemctl status cloudflared` in the CT; tunnel must target `localhost:80` |
| 404 on site, nginx works locally | `try_files` root is `/var/www/nexusrust/public`; run `deploy-web.sh` |
| 403 on release files | permissions: dirs 755, files 644, `root:www-data` |
| `latest.json` 404 | no release published yet; the download page shows its empty state by design |
| Old manifest after release | re-run `deploy-web.sh`, then purge `/releases/latest.json` in Cloudflare |
| nginx fails to start | `nginx -t`; a duplicate `listen 80 default_server` in another vhost is the usual cause |