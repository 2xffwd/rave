# rave-office (issue #79): the document editors for Rave's Files and the
# converter for Word/PowerPoint/Excel previews, one image with two roles (see
# README.md):
#
#   (default)  nginx on :8080 serving ArtCraft's web builds (WordCraft,
#              GridCraft, DeckCraft, PdfCraft, PhotoCraft) and Rave's
#              bridge.html; only RAVE_ORIGIN may frame them
#   convert    rave-office-convert on :3000: doc/docx/odt/rtf, ppt/pptx and
#              xlsx/xlsm/xltx/xltm/ods to PDF with wordcraft-cli /
#              deckcraft-cli / gridcraft-cli, Gotenberg's route
#              (OFFICE_CLI_URL); run it without network access
#
# Every ArtCraft download is pinned: SHA256SUMS.txt must carry a good
# signature by the release key (pinned fingerprint), and the file must match
# both that list and the sha256 pinned here. Upgrading: README.md, "Upgrading
# ArtCraft". Two exceptions for now: WordCraft's web build (WORDCRAFT_WEB, W9)
# and gridcraft-cli (GRIDCRAFT_CLI, W10).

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
# W9 (README, "Upstream workarounds"): WordCraft's web build is not the signed
# zip of WORDCRAFT above but a rebuild of it with the font box fix, from a
# release in the fork henrikekblad/wordcraft: v0.21.0 with
# storytold/wordcraft#8611 and storytold/craft-libs#9143, built with the
# official release's inputs. In 0.21.0 the font box never gets past "Loading
# fonts…" on the web (storytold/wordcraft#10441). That zip has no ArtCraft
# signature, so the sha256 here is its only check. It is served under its own
# version (0.21.0-fonts1), so no browser mixes it with cached 0.21.0 files.
# The CLI still comes from WORDCRAFT's signed release. Switch back (delete
# this ARG and its branch below) once a WordCraft release has #8611 and #9143.
# Empty: the signed WORDCRAFT zip. repo:tag:served-as:sha256 of wordcraft-web-<version>.zip
ARG WORDCRAFT_WEB=henrikekblad/wordcraft:rave-0.21.0-fonts1:0.21.0-fonts1:cbd6cd49d1f581b1b829e07bfce5692f20a56192a99d682da574ec4d3fde097d
# Command-line tools (Linux, glibc): <app>-<version>-linux-<arch>.tar.gz, from
# the same releases as the web builds above.
ARG WORDCRAFT_CLI_AMD64=c2528a92a18eed37bd19439323cf86fb67d05088b5c9ef925a5105c2e9b5dde7
ARG WORDCRAFT_CLI_ARM64=ccc5fe7b0b705c13dd7ab136f16a62689f58a7abbd85f3f98da9735488b3b0be
ARG DECKCRAFT_CLI_AMD64=3ba276cb994b598aa20dfc3d32aaa39a025deeac59aeaba2c55c120b07d920c8
ARG DECKCRAFT_CLI_ARM64=f0a66c96490484d99cdcd1c2079ee378551e45171f12e1e54beb3b8387b8fea4
# W10 (README, "Upstream workarounds"): gridcraft-cli for spreadsheet previews
# is not from GRIDCRAFT's signed release but from the release
# rave-0.20.0-printrange1 of the fork henrikekblad/gridcraft: GridCraft main
# 0a714912 with storytold/gridcraft#5445, built by the fork's Actions with the
# official Linux job's inputs. In 0.20.0 cells that only carry formatting
# count towards the print range, so printing every sheet makes hundreds of
# blank pages (storytold/gridcraft#3367). No ArtCraft signature: the sha256s
# here are its only check. Switch back (take the CLI from GRIDCRAFT's release
# like the others) once a GridCraft release has #5445.
# repo:tag:version, then the sha256 of gridcraft-<version>-linux-<arch>.tar.gz
ARG GRIDCRAFT_CLI=henrikekblad/gridcraft:rave-0.20.0-printrange1:0.20.0-main.0a714912.printrange1
ARG GRIDCRAFT_CLI_AMD64=c15604f91663d5922f8b77a7d6c9c0e945887eccab562cbfbf8fd8b35dd53e0b
ARG GRIDCRAFT_CLI_ARM64=73f7bedd11b888b38894d0d4cc83c378c5e186d519c2f764bdcde4499ddae6fa
WORKDIR /w
COPY bridge.html link-guard.mjs save-plan.mjs font-feed.mjs formats.json /w/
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
      app=${spec%%:*}; rest=${spec#*:}; tag=${rest%%:*}; rest=${rest#*:}; ver=${rest%%:*}; sum=${rest#*:}; served=$ver; \
      if [ "$app" = wordcraft ] && [ -n "$WORDCRAFT_WEB" ]; then \
        # W9: the fork's release, checked against the sha256 in WORDCRAFT_WEB only.
        repo=${WORDCRAFT_WEB%%:*}; rest=${WORDCRAFT_WEB#*:}; ftag=${rest%%:*}; rest=${rest#*:}; served=${rest%%:*}; fsum=${rest#*:}; \
        mkdir -p "dl/$app"; curl -fsSLo "dl/$app/$app-web-$ver.zip" "https://github.com/$repo/releases/download/$ftag/$app-web-$ver.zip"; \
        echo "$fsum  dl/$app/$app-web-$ver.zip" | sha256sum -c -; \
      else \
        fetch "$app" "$tag" "$app-web-$ver.zip" "$sum"; \
      fi; \
      unzip -q "dl/$app/$app-web-$ver.zip" -d "dl/$app"; \
      mkdir -p "out/html/$app"; mv "dl/$app/$app-web-$ver" "out/html/$app/$served"; \
      versions="$versions\"$app\": \"$served\", "; \
    done; \
    # W5 (README, "Upstream workarounds"): PhotoCraft's app/ glue imports ./snippets/, but its zip ships snippets/
    # at the root only (storytold/photocraft#10017, #22387).
    p=out/html/photocraft/${PHOTOCRAFT#*:}; p=${p%%:*}; \
    if [ ! -d "$p/app/snippets" ]; then cp -r "$p/snippets" "$p/app/"; fi; \
    # Stored gzipped only; nginx serves them with gzip_static (and gunzip).
    find out/html -name '*.wasm' -o -name '*.js' -o -name '*.mjs' | xargs gzip -9; \
    sed "s#/\* @VERSIONS@ \*/#$versions#" bridge.html > out/html/bridge.html; \
    cp link-guard.mjs save-plan.mjs font-feed.mjs formats.json out/html/; \
    grep -q '"wordcraft": "' out/html/bridge.html
RUN set -e; case "$TARGETARCH" in \
      amd64|"") arch=x86_64; w=$WORDCRAFT_CLI_AMD64; d=$DECKCRAFT_CLI_AMD64; g=$GRIDCRAFT_CLI_AMD64 ;; \
      arm64) arch=aarch64; w=$WORDCRAFT_CLI_ARM64; d=$DECKCRAFT_CLI_ARM64; g=$GRIDCRAFT_CLI_ARM64 ;; \
      *) echo "no ArtCraft CLIs for $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    mkdir -p out/bin; \
    for spec in "wordcraft:$WORDCRAFT:$w" "deckcraft:$DECKCRAFT:$d"; do \
      app=${spec%%:*}; rest=${spec#*:}; tag=${rest%%:*}; rest=${rest#*:}; ver=${rest%%:*}; sum=${spec##*:}; \
      file=$app-$ver-linux-$arch.tar.gz; \
      fetch "$app" "$tag" "$file" "$sum"; \
      tar xzf "dl/$app/$file" -C "dl/$app" "$app-$ver-linux-$arch/bin/$app-cli"; \
      mv "dl/$app/$app-$ver-linux-$arch/bin/$app-cli" out/bin/; \
    done; \
    # W10: gridcraft-cli from the fork's release, checked against the sha256 above only.
    repo=${GRIDCRAFT_CLI%%:*}; rest=${GRIDCRAFT_CLI#*:}; tag=${rest%%:*}; ver=${rest#*:}; \
    file=gridcraft-$ver-linux-$arch.tar.gz; mkdir -p dl/gridcraft-cli; \
    curl -fsSLo "dl/gridcraft-cli/$file" "https://github.com/$repo/releases/download/$tag/$file"; \
    echo "$g  dl/gridcraft-cli/$file" | sha256sum -c -; \
    tar xzf "dl/gridcraft-cli/$file" -C dl/gridcraft-cli "gridcraft-$ver-linux-$arch/bin/gridcraft-cli"; \
    mv "dl/gridcraft-cli/gridcraft-$ver-linux-$arch/bin/gridcraft-cli" out/bin/

FROM ${RUST_IMAGE} AS convert
WORKDIR /src
COPY convert/Cargo.toml convert/Cargo.lock ./
COPY convert/src ./src
RUN cargo build --release --locked && cp target/release/rave-office-convert /rave-office-convert

# Noto Sans and Noto Serif (Latin, Greek, Cyrillic; four styles each) for the
# editors' bundled fonts (fonts.json), without the rest of fonts-noto-core.
FROM ${DEBIAN_IMAGE} AS noto
RUN apt-get update \
 && apt-get install -y --no-install-recommends fonts-noto-core \
 && mkdir /out \
 && for f in NotoSans NotoSerif; do for s in Regular Bold Italic BoldItalic; do cp "/usr/share/fonts/truetype/noto/$f-$s.ttf" /out/; done; done \
 && cp /usr/share/doc/fonts-noto-core/copyright /out/fonts-noto-core.copyright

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
COPY --from=noto /out /usr/share/rave-office/noto
COPY fonts.json NOTICE.txt /usr/share/rave-office/
# W8 (README, "Bundled fonts"): the fonts fonts.json names, served from
# /fonts/<hash>/ (the hash of the files and the list, so the URLs can be kept a
# year) with their licences. Liberation, Carlito and Caladea are the CLIs' own
# files, linked rather than copied; Noto comes from the stage above.
RUN set -e; d=/usr/share/nginx/html/fonts; new=$d/.new; mkdir -p "$new/LICENSES"; \
    for f in $(grep -o '"[A-Za-z0-9._-]*\.ttf"' /usr/share/rave-office/fonts.json | tr -d '"'); do \
      p=$(find /usr/share/fonts /usr/share/rave-office/noto -name "$f" -type f | head -n 1); \
      [ -n "$p" ] || { echo "fonts.json: $f is in no package" >&2; exit 1; }; \
      ln -s "$p" "$new/$f"; \
    done; \
    for pkg in fonts-liberation2 fonts-crosextra-carlito fonts-crosextra-caladea; do cp "/usr/share/doc/$pkg/copyright" "$new/LICENSES/$pkg.txt"; done; \
    cp /usr/share/rave-office/noto/fonts-noto-core.copyright "$new/LICENSES/fonts-noto-core.txt"; \
    cp /usr/share/rave-office/fonts.json /usr/share/rave-office/NOTICE.txt "$new/"; \
    hash=$(cd "$new" && cat fonts.json *.ttf | sha256sum | cut -c1-16); \
    mv "$new" "$d/$hash"; \
    sed -i "s#@FONTS_DIR@#./fonts/$hash/#" /usr/share/nginx/html/bridge.html; \
    grep -q "'./fonts/$hash/'" /usr/share/nginx/html/bridge.html
COPY --from=convert /rave-office-convert /usr/local/bin/rave-office-convert
COPY nginx.conf default.conf.template /etc/nginx/rave-office/
COPY rave-office-entry /usr/local/bin/rave-office-entry
USER office
EXPOSE 8080 3000
ENTRYPOINT ["/usr/local/bin/rave-office-entry"]
