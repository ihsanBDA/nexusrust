# Test origins

Two servers, both started from the Linux build host, both reachable from the Mac
and the Windows VM over the LAN (`192.168.18.100`) or Tailscale
(`100.67.24.122`).

```sh
cd /root/NexusRust

# Static pages: index, page2, page3 (ad image), article, login, cookies, fp, video
setsid python3 -m http.server 18080 --bind 0.0.0.0 \
  --directory tests/fixtures/site > /tmp/opencode/http.log 2>&1 < /dev/null &

# 1 MiB attachment with byte ranges and Content-Disposition
cargo build --release -p nexus-net --example attachment_server
ATT_BIND=0.0.0.0 setsid ./target/release/examples/attachment_server 18082 \
  > /tmp/opencode/att.log 2>&1 < /dev/null &
```

Check both before running an agent:

```sh
curl -sI http://192.168.18.100:18080/index.html | head -1   # HTTP/1.0 200 OK
curl -sI http://192.168.18.100:18082/blob.bin | head -1     # HTTP/1.1 200 OK
```

Stop them:

```sh
fuser -k 18080/tcp 18082/tcp
```

The attachment's SHA-256, used by the download checks in both briefs:

```
631b84027d6b9e52b539c4e8373622d23032dfadc64d60af87339c9037e4f769
```

Fixtures live in `tests/fixtures/site/` in the repository, so the origins can be
restarted after a reboot. `attachment_server` is a Rust example under
`crates/nexus-net/examples/`; it exists because `python -m http.server` is
single-threaded and wedges when a browser holds a keep-alive connection.
