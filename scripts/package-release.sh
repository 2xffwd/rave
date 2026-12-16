#!/usr/bin/env bash
# Package a built Rave server and its static web app as a release tarball:
#
#   rave_<version>_linux_<arch>.tar.gz
#     rave-<version>/bin/rav-email-server
#     rave-<version>/bin/rave-office-convert   (Office previews, with --office-convert)
#     rave-<version>/share/rave/web/...        (Next.js static export, STATIC_DIR)
#     rave-<version>/share/rave/tessdata/...   (OCR language data, with --tessdata)
#     rave-<version>/LICENSE
#     rave-<version>/README-INSTALL.txt
#     rave-<version>/VERSION                  (version, commit, target)
#
# Database migrations are compiled into the binary (refinery), so none are shipped.
# The archive is reproducible: sorted entries, fixed mtimes (SOURCE_DATE_EPOCH,
# default the HEAD commit's time), root:root owners, gzip without a timestamp.
#
# Usage:
#   scripts/package-release.sh --bin PATH --web DIR --arch amd64|arm64 [--tessdata DIR]
#       [--office-convert PATH] [--version X.Y.Z] [--out DIR]
#
# CI exports the binaries and web app from the Docker build (target release-artifacts)
# and runs this per architecture. rave-office-convert (deploy/office/convert) is
# what the LXC install's Office previews run (deploy/lxc: rave-admin office). Locally:
#   (cd frontend && bun run build) && (cd backend && cargo build --release)
#   scripts/package-release.sh --bin backend/target/release/rav-email-server \
#       --web frontend/out --arch amd64 --out dist
set -euo pipefail

cd "$(dirname "$0")/.."

bin="" web="" arch="" version="" out="dist" tessdata="" office_convert=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --bin) bin=$2; shift 2 ;;
        --web) web=$2; shift 2 ;;
        --tessdata) tessdata=$2; shift 2 ;;
        --office-convert) office_convert=$2; shift 2 ;;
        --arch) arch=$2; shift 2 ;;
        --version) version=$2; shift 2 ;;
        --out) out=$2; shift 2 ;;
        -h|--help) sed -n '2,26p' "$0"; exit 0 ;;
        *) echo "error: unknown argument $1" >&2; exit 2 ;;
    esac
done

die() { echo "error: $*" >&2; exit 1; }

[[ -n "$bin" && -n "$web" && -n "$arch" ]] || die "--bin, --web and --arch are required (see --help)"
[[ -f "$bin" && -x "$bin" ]] || die "binary $bin missing or not executable"
[[ -z "$office_convert" || ( -f "$office_convert" && -x "$office_convert" ) ]] || die "converter $office_convert missing or not executable"
[[ -z "$tessdata" ]] || compgen -G "$tessdata/*.traineddata" >/dev/null || die "no .traineddata files in $tessdata"
[[ -f "$web/index.html" ]] || die "$web/index.html missing: is $web the frontend's static export (frontend/out)?"
case "$arch" in
    amd64) elf_machine="X86-64" ;;
    arm64) elf_machine="AArch64" ;;
    *) die "--arch must be amd64 or arm64" ;;
esac
# Catch a binary built for the wrong architecture before it ships.
if command -v readelf >/dev/null; then
    for b in "$bin" ${office_convert:+"$office_convert"}; do
        grep -q "Machine:.*${elf_machine}" <<<"$(readelf -h "$b")" || die "$b is not a ${elf_machine} binary"
    done
fi

[[ -n "$version" ]] || version=$(sed -n 's/^version = "\(.*\)"/\1/p' backend/Cargo.toml | head -1)
version=${version#v}
[[ -n "$version" ]] || die "no version (pass --version or check backend/Cargo.toml)"

commit=$(git rev-parse HEAD 2>/dev/null || echo unknown)
epoch=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct 2>/dev/null || echo 0)}

name="rave-${version}"
tarball="rave_${version}_linux_${arch}.tar.gz"
mkdir -p "$out"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
root="$stage/$name"

install -d "$root/bin" "$root/share/rave/web"
install -m 0755 "$bin" "$root/bin/rav-email-server"
[[ -z "$office_convert" ]] || install -m 0755 "$office_convert" "$root/bin/rave-office-convert"
cp -R "$web/." "$root/share/rave/web/"
if [[ -n "$tessdata" ]]; then
    install -d "$root/share/rave/tessdata"
    install -m 0644 "$tessdata"/*.traineddata "$root/share/rave/tessdata/"
fi
install -m 0644 LICENSE "$root/LICENSE"
printf 'version=%s\ncommit=%s\ntarget=linux/%s\n' "$version" "$commit" "$arch" > "$root/VERSION"

cat > "$root/README-INSTALL.txt" <<EOF
Rave ${version} for Linux (${arch})
==============================

Contents
  bin/rav-email-server   the server (HTTP API and web app in one process)
  bin/rave-office-convert  Word, Excel, PowerPoint, OpenDocument text and
                         spreadsheet, and RTF to PDF for
                         previews (OFFICE_CLI_URL), with ArtCraft's command-line
                         tools (not included; deploy/lxc's rave-admin office sets
                         it all up)
  share/rave/web/        the web app (static files; point STATIC_DIR here)
  share/rave/tessdata/   OCR language data (Rave's 12 interface languages; found by itself)
  VERSION                version, git commit and target of this build
  LICENSE

Requirements
  64-bit Linux with glibc 2.36 or newer (Debian 12 bookworm, Debian 13 trixie,
  Ubuntu 22.04+), OpenSSL 3 (libssl.so.3), the C++ runtime (libstdc++6, for
  the built-in OCR) and CA certificates:
    apt install ca-certificates libssl3 libstdc++6   # Debian 13: libssl3t64
  An IMAP server (and an SMTP server for sending). Rave reads attachment
  text itself; optional helpers such as Tika or Gotenberg are configured as
  in the Docker setup.

Install (example layout)
  tar -xzf rave_${version}_linux_${arch}.tar.gz -C /opt
  ln -sfn /opt/rave-${version} /opt/rave        # upgrades: extract, move the link
  useradd --system --home-dir /var/lib/rave --create-home rave

Run (all configuration is environment variables; docs/configuration.md)
  STATIC_DIR=/opt/rave/share/rave/web \\
  DATA_DIR=/var/lib/rave \\
  IMAP_HOST=mail.example.com SMTP_HOST=mail.example.com \\
  HOST=127.0.0.1 PORT=3001 ENVIRONMENT=production \\
    /opt/rave/bin/rav-email-server

  DATA_DIR must be writable by the service user (the default /data is the
  Docker volume). ENVIRONMENT=production needs HTTPS in front (reverse proxy);
  see docs/reverse-proxy.md. Health check: GET /api/health.

  The web app is built for serving at the site root. Serving under a sub-path
  (BASE_PATH) needs a frontend built with NEXT_PUBLIC_BASE_PATH set.

  Migrations are built into the binary and run on start.

Documentation: https://github.com/henrikekblad/rave
EOF

# Fixed mtimes and modes so the same inputs give the same archive.
find "$root" -exec touch -h -d "@${epoch}" {} +
chmod -R u=rwX,go=rX "$root"
chmod 0755 "$root/bin/"*

tar --sort=name --mtime="@${epoch}" --owner=0 --group=0 --numeric-owner \
    --format=gnu -C "$stage" -cf - "$name" | gzip -9n > "$out/$tarball"

echo "$out/$tarball"
