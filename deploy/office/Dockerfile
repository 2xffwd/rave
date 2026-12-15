# rave-office (issue #79): the document editors for Rave's Files and the
# converter for Word/PowerPoint previews, one image with two roles (see
# README.md):
#
#   (default)  nginx on :8080 serving ArtCraft's web builds (WordCraft,
#              GridCraft, DeckCraft, PdfCraft, PhotoCraft) and Rave's
#              bridge.html; only RAVE_ORIGIN may frame them
#   convert    rave-office-convert on :3000: doc/docx/ppt/pptx to PDF with
#              wordcraft-cli / deckcraft-cli, Gotenberg's route
#              (OFFICE_CLI_URL); run it without network access
#
# Every ArtCraft download is pinned: SHA256SUMS.txt must carry a good
# signature by the release key (pinned fingerprint), and the file must match
# both that list and the sha256 pinned here. Upgrading: README.md, "Upgrading
# ArtCraft".

ARG DEBIAN_IMAGE=debian:trixie-slim
ARG RUST_IMAGE=rust:1.100-slim-trixie

FROM alpine:3.22 AS artcraft
RUN apk add --no-cache curl unzip gnupg gzip
ARG TARGETARCH
ARG ARTCRAFT_KEY_FPR=2B76741B414AAD6CD33E631213A005C0B9D7C3ED
# Web builds (any architecture): app=tag:version:sha256 of <app>-web-<version>.zip
ARG WORDCRAFT=v0.21.0:0.21.0:56bb1f196094694004d5439115df44375d40f852d810f1506e2b443fa4451b3f
ARG GRIDCRAFT=v0.20.0:0.20.0:0ae1cc078775c692fcdb1f034367024d56f41cd143d9e47086f1b63796f07e4e
ARG DECKCRAFT=v0.20.0:0.20.0:43df09982a8472b7abf3519b9018c049f3b5024e77f7983ed7fd9644860e0551
ARG PDFCRAFT=v0.23.2:0.23.2:b5e754838b000e4ad1633cfe9f73b268a3a1dc905ffcfbfdbadd530c9358dedb
ARG PHOTOCRAFT=v0.24.6:0.24.6:70021a1f6c209a2aed6f408faa65baafe6c84981c2ad9200513ebeefaa9348d8
# Command-line tools (Linux, glibc): <app>-<version>-linux-<arch>.tar.gz, from
# the same releases as the web builds above.
ARG WORDCRAFT_CLI_AMD64=c2528a92a18eed37bd19439323cf86fb67d05088b5c9ef925a5105c2e9b5dde7
ARG WORDCRAFT_CLI_ARM64=ccc5fe7b0b705c13dd7ab136f16a62689f58a7abbd85f3f98da9735488b3b0be
ARG DECKCRAFT_CLI_AMD64=3ba276cb994b598aa20dfc3d32aaa39a025deeac59aeaba2c55c120b07d920c8
ARG DECKCRAFT_CLI_ARM64=f0a66c96490484d99cdcd1c2079ee378551e45171f12e1e54beb3b8387b8fea4
WORKDIR /w
COPY bridge.html link-guard.mjs save-plan.mjs formats.json /w/
# fetch <app> <tag> <file> <sha256>: download into dl/<app>/ and verify.
RUN cat > /usr/local/bin/fetch <<'EOF' && chmod +x /usr/local/bin/fetch
#!/bin/sh
set -eu
app=$1 tag=$2 file=$3 sum=$4
base=https://github.com/storytold/$app/releases/download/$tag
mkdir -p "/w/dl/$app" && cd "/w/dl/$app"
for f in release-signing-key.asc SHA256SUMS.txt SHA256SUMS.txt.asc; do [ -f "$f" ] || curl -fsSLO "$base/$f"; done
curl -fsSLO "$base/$file"
GNUPGHOME=$(mktemp -d); export GNUPGHOME
gpg -q --import release-signing-key.asc
gpg --with-colons --fingerprint | grep -q "^fpr:::::::::$ARTCRAFT_KEY_FPR:" || { echo "$app: release key is not $ARTCRAFT_KEY_FPR" >&2; exit 1; }
gpg -q --verify SHA256SUMS.txt.asc SHA256SUMS.txt
grep " $file\$" SHA256SUMS.txt | sha256sum -c -
echo "$sum  $file" | sha256sum -c -
EOF
RUN set -e; versions=""; \
    for spec in "wordcraft:$WORDCRAFT" "gridcraft:$GRIDCRAFT" "deckcraft:$DECKCRAFT" "pdfcraft:$PDFCRAFT" "photocraft:$PHOTOCRAFT"; do \
      app=${spec%%:*}; rest=${spec#*:}; tag=${rest%%:*}; rest=${rest#*:}; ver=${rest%%:*}; sum=${rest#*:}; \
      fetch "$app" "$tag" "$app-web-$ver.zip" "$sum"; \
      unzip -q "dl/$app/$app-web-$ver.zip" -d "dl/$app"; \
      mkdir -p "out/html/$app"; mv "dl/$app/$app-web-$ver" "out/html/$app/$ver"; \
      versions="$versions\"$app\": \"$ver\", "; \
    done; \
    # W5 (README, "Upstream workarounds"): PhotoCraft's app/ glue imports ./snippets/, but its zip ships snippets/
    # at the root only (storytold/photocraft#10017, #22387).
    p=out/html/photocraft/${PHOTOCRAFT#*:}; p=${p%%:*}; \
    if [ ! -d "$p/app/snippets" ]; then cp -r "$p/snippets" "$p/app/"; fi; \
    # Stored gzipped only; nginx serves them with gzip_static (and gunzip).
    find out/html -name '*.wasm' -o -name '*.js' -o -name '*.mjs' | xargs gzip -9; \
    sed "s#/\* @VERSIONS@ \*/#$versions#" bridge.html > out/html/bridge.html; \
    cp link-guard.mjs save-plan.mjs formats.json out/html/; \
    grep -q '"wordcraft": "' out/html/bridge.html
RUN set -e; case "$TARGETARCH" in \
      amd64|"") arch=x86_64; w=$WORDCRAFT_CLI_AMD64; d=$DECKCRAFT_CLI_AMD64 ;; \
      arm64) arch=aarch64; w=$WORDCRAFT_CLI_ARM64; d=$DECKCRAFT_CLI_ARM64 ;; \
      *) echo "no ArtCraft CLIs for $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    mkdir -p out/bin; \
    for spec in "wordcraft:$WORDCRAFT:$w" "deckcraft:$DECKCRAFT:$d"; do \
      app=${spec%%:*}; rest=${spec#*:}; tag=${rest%%:*}; rest=${rest#*:}; ver=${rest%%:*}; sum=${spec##*:}; \
      file=$app-$ver-linux-$arch.tar.gz; \
      fetch "$app" "$tag" "$file" "$sum"; \
      tar xzf "dl/$app/$file" -C "dl/$app" "$app-$ver-linux-$arch/bin/$app-cli"; \
      mv "dl/$app/$app-$ver-linux-$arch/bin/$app-cli" out/bin/; \
    done

FROM ${RUST_IMAGE} AS convert
WORKDIR /src
COPY convert/Cargo.toml convert/Cargo.lock ./
COPY convert/src ./src
RUN cargo build --release --locked && cp target/release/rave-office-convert /rave-office-convert

FROM ${DEBIAN_IMAGE}
# nginx (with gzip_static and gunzip), envsubst, and fonts for the CLIs'
# PDFs: Carlito and Caladea are metric-compatible with Calibri and Cambria,
# Liberation with Arial, Times New Roman and Courier New.
RUN apt-get update \
 && apt-get install -y --no-install-recommends nginx gettext-base fonts-dejavu-core fonts-liberation2 fonts-crosextra-carlito fonts-crosextra-caladea \
 && rm -rf /var/lib/apt/lists/* /etc/nginx/sites-enabled /etc/nginx/conf.d /var/www/html /usr/share/nginx/html \
 && useradd --system --uid 10101 --home-dir /nonexistent --shell /usr/sbin/nologin office
COPY --from=artcraft /w/out/html /usr/share/nginx/html
COPY --from=artcraft /w/out/bin /opt/artcraft/bin
COPY --from=convert /rave-office-convert /usr/local/bin/rave-office-convert
COPY nginx.conf default.conf.template /etc/nginx/rave-office/
COPY rave-office-entry /usr/local/bin/rave-office-entry
USER office
EXPOSE 8080 3000
ENTRYPOINT ["/usr/local/bin/rave-office-entry"]
