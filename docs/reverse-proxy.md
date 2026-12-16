# Running Rave behind a reverse proxy

Rave speaks plain HTTP on port 3001. Put a reverse proxy with HTTPS in front of it: browsers
only allow the parts below on a secure origin.
Without a domain or an open port, [Reaching Rave from outside your home](remote-access.md)
covers Tailscale, VPNs and Cloudflare Tunnel.

| Needs HTTPS | Why |
|---|---|
| Installing Rave as an app (PWA) | Service workers only run on HTTPS (or `localhost`). |
| Push notifications | Web Push needs a service worker. |
| Passkeys | WebAuthn needs a secure origin that matches `WEBAUTHN_RP_ORIGIN`. |
| Session cookies | `Secure` over HTTPS (`COOKIE_SECURE=auto`: the proxy's `X-Forwarded-Proto: https`, the page's https `Origin`, or an https `WEBAUTHN_RP_ORIGIN`), so the browser never sends them over plain HTTP. See [cookies](configuration.md#cookies-over-http-and-https). |

What the proxy must do:

- forward `/api/ws` as a **WebSocket** (new mail, flag changes and folder counts arrive over it);
- pass `/api/badge/stream` (the unread count for app tokens, Server-Sent Events) on unbuffered and
  keep it open; Rave sends `X-Accel-Buffering: no`, which nginx honours, and a keep-alive every 30 s;
- keep that connection open for a long time (an hour or more, Rave sends pings);
- accept request bodies of at least **25 MB** (attachments are uploaded through the API); with
  [Files](files.md) on, at least `FILES_MAX_UPLOAD_MB` (2 GB by default), the largest
  file a user may upload;
- pass `Host`, `X-Forwarded-For` and `X-Forwarded-Proto`.

Set `TRUSTED_PROXIES` to the proxy's address or subnet, so the login rate limit sees the real
client and not the proxy. Make it as narrow as you can: the proxy's own address (`10.0.0.5/32`),
or the Docker network it reaches Rave through, rather than every private range. Anything in the
list may claim any client address in `X-Forwarded-For`, so with all of RFC 1918 trusted (the
Docker stack's default, and the LXC install's in proxy mode) a machine on your LAN that talks to
Rave directly can pick a new address for every guess and escape the per-source limits. Rave sets its own `Cache-Control` headers (pages `no-cache`, hashed
assets immutable), so the proxy needs no cache rules.

## The client's address

Rate limits and the two-step lockout count per client address, so the address must be one the
client cannot choose. Rave believes forwarded headers only from a proxy in `TRUSTED_PROXIES`, and
then reads `X-Forwarded-For` **from the right**: each proxy appends the address it saw, so the
entries to the left of the last one are whatever the client sent. The first address from the
right that is not a trusted proxy is the client. With several proxies in a row (a CDN in front
of nginx, say), list all of them in `TRUSTED_PROXIES`, or Rave stops at the first one it does not
know and counts everyone behind it as one client.

Entries with a port (`192.0.2.1:5678`, `[2001:db8::1]:443`) or an IPv6 address in brackets are
read as the address. A request from a trusted proxy with `X-Real-IP` but no usable
`X-Forwarded-For` is logged once as a warning: every client would count as the proxy, so have
the proxy set `X-Forwarded-For`, or set `CLIENT_IP_HEADER=X-Real-IP`.

`X-Real-IP` is not read unless `CLIENT_IP_HEADER=X-Real-IP` (or another header, such as
`CF-Connecting-IP`). Name a header there only if the proxy always **sets** it, replacing any the
client sent: a proxy that passes it on unchanged lets every request claim a new address. Up to
0.8 Rave read `X-Real-IP` first, and the bundled Caddy passed on the client's.

The examples below are safe with the default (no `CLIENT_IP_HEADER`): Caddy, Traefik and nginx's
`$proxy_add_x_forwarded_for` append the address they saw to `X-Forwarded-For`. The Caddy
examples also set `X-Real-IP` (replacing the client's) for other software that reads it; nginx's
`proxy_set_header X-Real-IP $remote_addr` does the same. Traefik drops `X-Forwarded-*` and
`X-Real-Ip` from clients it does not trust (`forwardedHeaders.trustedIPs`) and sets its own.

## Caddy

Caddy gets a certificate by itself and handles WebSockets without extra configuration.

```caddyfile
mail.example.com {
    # Files uploads (and Google Takeout archives) and WebDAV saves (/dav/) up to
    # FILES_MAX_UPLOAD_MB, 2 GB by default; everything else up to 50 MB as before. Caddy
    # streams request bodies to Rave and passes WebDAV's methods and headers as they are.
    @files path /api/files /api/files/* /dav/*
    request_body @files {
        max_size 2GB
    }
    @other not path /api/files /api/files/* /dav/*
    request_body @other {
        max_size 50MB
    }
    reverse_proxy 127.0.0.1:3001 {
        # Replaces any X-Real-IP the client sent (Caddy passes it on otherwise).
        header_up X-Real-IP {remote_host}
    }
}
```

## Traefik (Docker labels)

Drop the `ports:` mapping from `docker-compose.yml`, put Rave on the network Traefik uses, and
add labels. Traefik forwards WebSockets on its own. Set `TRUSTED_PROXIES` to that network's
subnet; if something else is in front of Traefik, list it in Traefik's
`entryPoints.<name>.forwardedHeaders.trustedIPs` and in `TRUSTED_PROXIES`, never
`forwardedHeaders.insecure`.

```yaml
services:
  rave:
    image: ghcr.io/henrikekblad/rave:latest
    env_file: .env
    volumes:
      - rave-data:/data
    networks:
      - proxy
    labels:
      - traefik.enable=true
      - traefik.http.routers.rave.rule=Host(`mail.example.com`)
      - traefik.http.routers.rave.entrypoints=websecure
      - traefik.http.routers.rave.tls.certresolver=letsencrypt
      - traefik.http.services.rave.loadbalancer.server.port=3001

networks:
  proxy:
    external: true

volumes:
  rave-data:
```

## nginx

`deploy/nginx-site.conf.in` is a complete server block (with `certbot --nginx` for the
certificate). `$proxy_add_x_forwarded_for` appends the client's address to what it sent, which
Rave reads from the right; `X-Real-IP $remote_addr` replaces the client's (Rave reads it only with
`CLIENT_IP_HEADER=X-Real-IP`). The important parts:

```nginx
map $http_upgrade $rav_connection_upgrade {
    default upgrade;
    ''      close;
}

server {
    server_name mail.example.com;
    client_max_body_size 50m;

    location / {
        proxy_pass http://127.0.0.1:3001;
        proxy_http_version 1.1;
        proxy_set_header Host              $host;
        proxy_set_header X-Real-IP         $remote_addr;
        proxy_set_header X-Forwarded-For   $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
    }

    # Files: uploads up to FILES_MAX_UPLOAD_MB (2 GB by default), streamed to Rave rather than
    # buffered on the proxy's disk; Rave may take a while to store a large file before it answers.
    location /api/files {
        proxy_pass http://127.0.0.1:3001;
        proxy_http_version 1.1;
        proxy_set_header Host              $host;
        proxy_set_header X-Real-IP         $remote_addr;
        proxy_set_header X-Forwarded-For   $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        client_max_body_size 2g;
        proxy_request_buffering off;
        proxy_read_timeout 10m;
    }

    # Files over WebDAV (/dav/files/): the same large, unbuffered bodies, every WebDAV method
    # (nginx passes them through as they come) and the WebDAV headers (Destination, Depth,
    # Overwrite, If, Lock-Token, Timeout; passed as they are). Destination is compared by path,
    # so a proxy that terminates TLS does not break MOVE and COPY.
    location /dav/ {
        proxy_pass http://127.0.0.1:3001;
        proxy_http_version 1.1;
        proxy_set_header Host              $host;
        proxy_set_header X-Real-IP         $remote_addr;
        proxy_set_header X-Forwarded-For   $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        client_max_body_size 2g;
        proxy_request_buffering off;
        proxy_read_timeout 10m;
    }

    location = /api/ws {
        proxy_pass http://127.0.0.1:3001;
        proxy_http_version 1.1;
        proxy_set_header Upgrade    $http_upgrade;
        proxy_set_header Connection $rav_connection_upgrade;
        proxy_set_header Host       $host;
        proxy_read_timeout 1h;
        proxy_send_timeout 1h;
        proxy_buffering off;
    }
}
```

## WebDAV (Files on your computer)

[Mounting Files](files.md#mount-on-your-computer-webdav) uses `/dav/files/` on Rave's own
address. A proxy in front must:

- pass the WebDAV methods (`PROPFIND`, `PROPPATCH`, `MKCOL`, `COPY`, `MOVE`, `LOCK`,
  `UNLOCK`, besides `OPTIONS`, `GET`, `HEAD`, `PUT`, `DELETE`); nginx, Caddy and Traefik do by
  default, a web application firewall or a "block unknown methods" rule may not;
- pass the headers `Authorization`, `Depth`, `Destination`, `Overwrite`, `If`, `Lock-Token` and
  `Timeout` unchanged (Rave compares `Destination` by its path, so a proxy that rewrites the
  scheme or host is fine);
- allow bodies up to `FILES_MAX_UPLOAD_MB` on `/dav/`, streamed rather than buffered (nginx:
  `client_max_body_size`, `proxy_request_buffering off`; see the examples above);
- serve it over https: clients send the app password with every request (Basic), and Windows
  refuses it over plain http.

Under a path (`BASE_PATH=/webmail`), the address is `/webmail/dav/files/`.

## The document editors

The optional [document editors](../deploy/office/README.md) need an address of their own, never
Rave's: best a subdomain such as `office.example.com` beside `mail.example.com`, proxied to the
`rave-office` container's editors (`127.0.0.1:3002` with the Docker stack's
`compose.editors.yml`). They serve static files only: no WebSockets and no large bodies. Caddy,
Traefik and Nginx Proxy Manager examples, and what to do without a new DNS record, are in
[the editors' address](../deploy/office/README.md#the-editors-address).

## Under a path (`/webmail`)

Rave can live under a path of an existing host. The path is built into the frontend, so build
the image yourself with the same value:

```bash
docker build --build-arg NEXT_PUBLIC_BASE_PATH=/webmail -t rave-local .
```

and set `BASE_PATH=/webmail` in `.env`. The proxy then forwards `/webmail/` (and `/webmail/api/ws` as a
WebSocket) without stripping the prefix.

## Checking it

- `https://mail.example.com/api/health` answers `{"status":"ok",...}`.
- After signing in, the browser's developer tools show `/api/ws` with status 101.
- Settings → Notifications → *Send test notification* arrives (push works end to end).
