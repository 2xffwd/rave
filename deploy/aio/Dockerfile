# =============================================================================
# Rave all-in-one: Rave, Dovecot 2.4 and the chat (an internal Matrix
# homeserver and mautrix bridges, off until RAVE_CHAT=on) in one container,
# for Unraid, TrueNAS SCALE and other platforms where an app is a single image
# with a form of settings. See deploy/aio/README.md.
#
# Two variants, chosen with AIO_VARIANT:
#
#   default   Rave, Dovecot, the homeserver and the bridges in AIO_BRIDGES
#   full      the same with every bridge, plus Tika (attachment search) and
#             Gotenberg with LibreOffice (Office previews) inside
#
# Build from the repository root (this Dockerfile copies the stack's Dovecot
# config, its chat scripts and the LXC install's chat pins, so the installs
# never drift apart):
#
#   docker build -f deploy/aio/Dockerfile \
#     --build-arg RAVE_IMAGE=ghcr.io/henrikekblad/rave:0.14.0 -t rave-aio .
#   docker build -f deploy/aio/Dockerfile --build-arg AIO_VARIANT=full \
#     --build-arg RAVE_IMAGE=ghcr.io/henrikekblad/rave:0.14.0 -t rave-aio:full .
#
# RAVE_IMAGE (required, no default: never whatever latest is) is a published
# (or locally built) Rave image: only its binary, web app and OCR language data are taken, so
# nothing of Rave is compiled here. The release workflow (aio.yml) passes the
# release's own tag. DOVECOT_IMAGE, TIKA_IMAGE and GOTENBERG_IMAGE are the
# stack's pins (deploy/stack/docker-compose.yml, compose.tika.yml,
# compose.office.yml), each
# with the digest of that tag's multi-arch image, so a moved tag cannot
# change what is built (to update one: the new tag and the digest of
# `docker buildx imagetools inspect <image:tag>`); the chat binaries are
# deploy/lxc/rave-admin's (CHAT_PINS, which deploy/lxc/test.sh checks against
# the stack's images). test.sh and CI check the tags agree with the stack's
# and that the digests are there.
# =============================================================================

ARG RAVE_IMAGE
ARG DOVECOT_IMAGE=dovecot/dovecot:2.4.5-root@sha256:29d872466817e9f1bc5b4bb9a9702d16c4c56a42c934cfa32393b86ac4dbc2c2
ARG TIKA_IMAGE=apache/tika:3.4.0.0@sha256:9f3e5bb9da4229a971a4839416b3204499f20668ee834fa741a6a7504bbea7bf
ARG GOTENBERG_IMAGE=gotenberg/gotenberg:9.12.0-libreoffice@sha256:b0f364e7dbb06901a48d3663dbd332d0f87d7cdfb45c024a01bba5bb771fdb62
ARG AIO_VARIANT=default

FROM ${RAVE_IMAGE} AS rave
FROM ${TIKA_IMAGE} AS tika
FROM ${GOTENBERG_IMAGE} AS gotenberg

# ---------------------------------------------------------------------------
# Dovecot's image (Debian 13, Dovecot under /dovecot, tini, curl, nc) with
# Debian's security updates applied at build time (the weekly CI rebuild
# picks up new ones).
# ---------------------------------------------------------------------------
FROM ${DOVECOT_IMAGE} AS base

RUN apt-get update \
    && apt-get -y upgrade \
    && apt-get install -y --no-install-recommends ca-certificates \
    && apt-get clean \
    && rm -rf /var/lib/apt/lists/*

# ---------------------------------------------------------------------------
# ffmpeg for the bridges (voice messages, GIFs, stickers, video), as in their
# own images. Debian's ffmpeg package brings about 380 MB of libraries (X11,
# Vulkan, SDL, Tesseract, ...); this is Debian's own source of it (with
# Debian's patches, so the weekly rebuild brings its security fixes), built
# with what the bridges use: every built-in codec, container and filter, plus
# Opus, x264, VP8/VP9 and WebP, and lavfi (the X bridge makes a video of a
# voice message over a generated picture). No network protocols, other
# devices or hardware acceleration.
# ---------------------------------------------------------------------------
FROM base AS ffmpeg

RUN find / -xdev \( -name '*.so' -o -name '*.so.*' \) -printf '%f\n' 2>/dev/null | sort -u >/tmp/base-libs \
    && sed -i 's/^Types: deb$/Types: deb deb-src/' /etc/apt/sources.list.d/debian.sources \
    && apt-get update \
    && apt-get install -y --no-install-recommends build-essential dpkg-dev nasm pkg-config \
       libopus-dev libx264-dev libvpx-dev libwebp-dev zlib1g-dev \
    && mkdir -p /src \
    && cd /src \
    && apt-get source -q ffmpeg \
    && cd /src/ffmpeg-*/ \
    && ./configure --prefix=/opt/ffmpeg --enable-gpl --enable-shared --disable-static \
       --disable-doc --disable-debug --disable-ffplay --disable-autodetect \
       --disable-network --disable-devices --enable-indev=lavfi --disable-hwaccels \
       --enable-zlib --enable-libopus --enable-libx264 --enable-libvpx --enable-libwebp \
       --extra-ldflags=-Wl,--disable-new-dtags,-rpath,/opt/ffmpeg/lib \
    && make -j"$(nproc)" \
    && make install \
    && rm -rf /opt/ffmpeg/include /opt/ffmpeg/lib/pkgconfig /opt/ffmpeg/share \
    && strip --strip-unneeded /opt/ffmpeg/bin/* /opt/ffmpeg/lib/*.so.* \
    && for lib in $(ldd /opt/ffmpeg/bin/ffmpeg /opt/ffmpeg/bin/ffprobe | awk '$2 == "=>" && $3 ~ /^\// {print $3}' | sort -u); do \
         case $lib in /opt/ffmpeg/*) continue ;; esac; \
         grep -qxF "$(basename "$lib")" /tmp/base-libs || cp -L "$lib" /opt/ffmpeg/lib/; \
       done \
    && echo "ffmpeg $(dpkg-parsechangelog -l /src/ffmpeg-*/debian/changelog -S Version)" >/opt/ffmpeg/VERSION \
    && /opt/ffmpeg/bin/ffmpeg -hide_banner -version | head -n 1

# ---------------------------------------------------------------------------
# The variants' bases. full adds Tika (its jar from the pinned apache/tika
# image, on Debian's OpenJDK 21) and Gotenberg (its binaries from the pinned
# image, on the LibreOffice from trixie-backports that image installs, with
# its fonts).
# ---------------------------------------------------------------------------
FROM base AS base-default

RUN mkdir -p /usr/local/lib/rave-aio && : >/usr/local/lib/rave-aio/versions

FROM base AS base-full

ARG TIKA_IMAGE
ARG GOTENBERG_IMAGE

RUN echo 'deb http://deb.debian.org/debian trixie-backports main' >/etc/apt/sources.list.d/backports.list \
    && apt-get update \
    && mkdir -p /usr/share/man/man1 \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
       openjdk-21-jre-headless \
       fonts-crosextra-carlito fonts-crosextra-caladea fonts-liberation fonts-liberation2 fonts-dejavu \
       fonts-noto-cjk fonts-noto-color-emoji fonts-noto-core fonts-urw-base35 \
       hyphen-de hyphen-en-gb hyphen-en-us hyphen-es hyphen-fr hyphen-it hyphen-nl hyphen-pl hyphen-pt-br \
       hyphen-pt-pt hyphen-ru hyphen-sv hyphen-da hyphen-no hyphen-cs hyphen-hu \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends -t trixie-backports \
       libreoffice-writer libreoffice-calc libreoffice-impress libreoffice-draw libreoffice-math \
    && apt-get clean \
    && rm -rf /var/lib/apt/lists/* /tmp/* /var/tmp/*

COPY --from=tika /tika-server-standard-*.jar /opt/tika/
COPY --from=gotenberg /usr/bin/gotenberg /usr/bin/lok /usr/bin/
COPY --from=gotenberg /etc/fonts/conf.d/100-gotenberg.conf /etc/fonts/conf.d/100-gotenberg.conf
COPY --from=gotenberg /opt/gotenberg/capture-version.sh /opt/gotenberg/capture-version.sh
COPY deploy/stack/tika/tika-config.xml /usr/local/lib/rave-aio/tika-config.xml

RUN mkdir -p /usr/local/lib/rave-aio \
    && jar=$(ls /opt/tika/tika-server-standard-*.jar) \
    && mv "$jar" /opt/tika/tika-server.jar \
    && mkdir -p /opt/tika/extras \
    && bash /opt/gotenberg/capture-version.sh /opt/gotenberg/versions libreoffice-api /usr/lib/libreoffice/program/soffice.bin --version \
    && bash /opt/gotenberg/capture-version.sh /opt/gotenberg/versions lok /usr/bin/lok --version \
    && tika=${TIKA_IMAGE%@*} && gotenberg=${GOTENBERG_IMAGE%@*} \
    && { echo "tika ${tika##*:}"; \
         echo "gotenberg ${gotenberg##*:}"; \
         echo "libreoffice $(cat /opt/gotenberg/versions/libreoffice-api)"; \
         echo "java $(java -version 2>&1 | head -n 1)"; } >/usr/local/lib/rave-aio/versions \
    && cat /usr/local/lib/rave-aio/versions

# ---------------------------------------------------------------------------
# The file system: the variant's base plus the chat binaries, ffmpeg, Rave
# and the scripts.
# ---------------------------------------------------------------------------
FROM base-${AIO_VARIANT} AS rootfs

ARG AIO_VARIANT
ARG TARGETARCH
# The bridges of the default image (full has every one the stack knows).
# Each is 20-60 MB; deploy/aio/README.md lists the sizes.
ARG AIO_BRIDGES="whatsapp signal telegram gmessages"

COPY deploy/aio/fetch-chat.sh deploy/lxc/rave-admin /tmp/chat-build/
RUN set -e; \
    if [ "$AIO_VARIANT" = full ]; then \
      bridges=$(sed -n 's/^mautrix-\([a-z]*\)|.*/\1/p' /tmp/chat-build/rave-admin); \
    else \
      bridges=$AIO_BRIDGES; \
    fi; \
    bash /tmp/chat-build/fetch-chat.sh /tmp/chat-build/rave-admin /opt/rave-chat/bin "${TARGETARCH:-amd64}" \
      continuwuity yq $(for b in $bridges; do printf 'mautrix-%s ' "$b"; done); \
    rm -rf /tmp/chat-build

COPY --from=ffmpeg /opt/ffmpeg /opt/ffmpeg
COPY --from=rave /app /app
# The built-in OCR's language data (Rave 0.18 and later).
COPY --from=rave /usr/share/rave/tessdata /usr/share/rave/tessdata

# The stack's Dovecot configuration and start script, and its chat scripts,
# unchanged; dovecot-aio.conf, included at the end of dovecot.conf, binds
# everything but IMAPS to 127.0.0.1.
COPY deploy/stack/dovecot/dovecot.conf /etc/dovecot/dovecot.conf
COPY deploy/aio/dovecot-aio.conf /etc/dovecot/aio.conf
COPY deploy/stack/dovecot/start.sh /usr/local/lib/rave-aio/dovecot-start.sh
COPY deploy/stack/chat/init.sh deploy/stack/chat/bridge-start.sh /usr/local/lib/rave-aio/chat/
COPY deploy/aio/rave-aio /usr/local/bin/rave-aio

# dovecot.conf reads the user list from /etc/dovecot/auth, and the IMAPS
# certificate from /etc/dovecot/ssl: both live on the data volume. The
# image's own certificate is the same in every copy of the image, so it is
# never used (rave-aio makes one per install on the first start).
#
# Rave, the homeserver, each bridge, Tika and Gotenberg run as users of their
# own, with fixed ids so that the files in /data keep their owners from one
# image to the next: none of the others can read Rave's keys, the mail or
# another bridge's sign-ins.
RUN chmod 0755 /usr/local/bin/rave-aio \
    && printf '\n# The all-in-one image: 127.0.0.1 only, but for IMAPS.\n!include /etc/dovecot/aio.conf\n' >>/etc/dovecot/dovecot.conf \
    && rm -rf /etc/dovecot/auth /etc/dovecot/ssl \
    && ln -s /data/auth /etc/dovecot/auth \
    && ln -s /data/ssl /etc/dovecot/ssl \
    && mkdir -p /data \
    && ln -s /opt/ffmpeg/bin/ffmpeg /opt/ffmpeg/bin/ffprobe /usr/local/bin/ \
    && ln -s /opt/rave-chat/bin/yq /usr/local/bin/yq \
    && add_user() { groupadd --system --gid "$2" "$1" \
         && useradd --system --uid "$2" --gid "$2" --home-dir /nonexistent --no-create-home --shell /usr/sbin/nologin "$1"; } \
    && add_user rave 61000 \
    && add_user rave-tika 61010 \
    && add_user gotenberg 61011 \
    && add_user continuwuity 61100 \
    && i=61101 \
    && for b in whatsapp signal telegram gmessages facebook instagram slack linkedin bluesky twitter; do \
         add_user "mautrix-$b" "$i"; i=$((i + 1)); \
       done \
    && { cat /opt/rave-chat/bin/VERSIONS /opt/ffmpeg/VERSION; } >>/usr/local/lib/rave-aio/versions \
    && /opt/rave-chat/bin/continuwuity --version \
    && /opt/rave-chat/bin/yq --version \
    && ffmpeg -hide_banner -encoders | grep -qw libopus \
    && ffmpeg -v error -f lavfi -i sine=d=0.2 -c:a libopus -f ogg -y /dev/null \
    && for b in /opt/rave-chat/bin/mautrix-*; do "$b" --version; done

# ---------------------------------------------------------------------------
# The image: one flat copy of that file system. Starting from scratch drops
# the Dovecot image's VOLUME /srv/vmail, which would give every container an
# anonymous volume of its own (on Unraid inside docker.img, and a new one on
# each Edit/Apply). All data is on the one /data mount instead.
# ---------------------------------------------------------------------------
FROM scratch

COPY --from=rootfs / /

ARG AIO_VARIANT
ARG RAVE_VERSION=unknown
ARG DOVECOT_VERSION=2.4.5
LABEL org.opencontainers.image.title="rave-aio" \
      org.opencontainers.image.description="Rave webmail with its Dovecot mail store and its chat (a Matrix homeserver and bridges) in one container: one data folder, settings as environment variables. The full variant has attachment search (Tika) and Office previews (Gotenberg) inside too." \
      org.opencontainers.image.source="https://github.com/henrikekblad/rave" \
      org.opencontainers.image.url="https://rave.sensnology.se" \
      org.opencontainers.image.documentation="https://github.com/henrikekblad/rave/blob/main/deploy/aio/README.md" \
      org.opencontainers.image.version="${RAVE_VERSION}" \
      se.sensnology.rave.version="${RAVE_VERSION}" \
      se.sensnology.rave.dovecot-version="${DOVECOT_VERSION}" \
      se.sensnology.rave.aio-variant="${AIO_VARIANT}"

ENV PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/dovecot/bin:/dovecot/sbin \
    LC_ALL=C.UTF-8 \
    TZ=UTC \
    RAVE_AIO_VERSION=${RAVE_VERSION} \
    RAVE_AIO_DOVECOT_VERSION=${DOVECOT_VERSION} \
    RAVE_AIO_VARIANT=${AIO_VARIANT}

# 3001: the web app (plain http; HTTPS from a reverse proxy).
# 993: IMAPS for other mail apps, only when published. Plain IMAP (143),
# LMTP, ManageSieve, the doveadm API, the homeserver, the bridges, Tika and
# Gotenberg listen on 127.0.0.1 only.
EXPOSE 3001 993

# Rave's /api/health, and Dovecot's IMAP port when it is built in.
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --retries=3 \
    CMD ["/usr/local/bin/rave-aio", "health"]

# tini reaps and passes SIGTERM to rave-aio, which stops Rave, then the
# chat and the converters, then Dovecot.
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/rave-aio"]
CMD ["start"]
