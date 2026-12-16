#!/usr/bin/env bash
# Run the browser service bundle the way a sandbox's supervisor runs it, on
# the stock base's own base image, and fail unless it answers CDP on loopback
# and listens nowhere else.
#
#   containers/browser/bundle-smoke.sh <bundle-dir>
#
# <bundle-dir> is one <version>/<arch> of scripts/browser-bundle.sh, for this
# host's architecture. The image is the FROM line of
# containers/sandbox-base/Containerfile: Ubuntu with nothing added, so a
# library the bundle forgot shows here rather than being found in the base.
# Then it drives a page with the `rodney` the stock base pins (its
# Containerfile's RODNEY_* ARGs), as a session does: connect, open, click,
# read text and screenshot. So a bump of either pin, the base's Rodney or the
# bundle's Chrome, that leaves them unable to work together fails here and not
# in a session.
# The container mirrors a sandbox: the bundle read-only at
# /opt/tracon-services/browser, no capabilities, no new privileges, the base's
# unprivileged user. SMOKE_PREFIX (default `tracon-`) starts the container's
# name.
set -euo pipefail

bundle=${1:?usage: bundle-smoke.sh <bundle-dir>}
bundle=$(cd "$bundle" && pwd)
root=$(cd "$(dirname "$0")/../.." && pwd)
image=$(sed -nE 's|^FROM ([^ ]+@sha256:[0-9a-f]{64}).*|\1|p' "$root/containers/sandbox-base/Containerfile")
[[ -n $image ]] || { echo "no pinned FROM line in containers/sandbox-base/Containerfile" >&2; exit 1; }
name=${SMOKE_PREFIX:-tracon-}browser-bundle-smoke-$$
port=9222
timeout=60

# Rodney, from the wheel and digest the stock base pins for this architecture.
containerfile="$root/containers/sandbox-base/Containerfile"
arg() { sed -n "s/^ARG $1=//p" "$containerfile"; }
case $(uname -m) in
  x86_64) platform=manylinux_2_17_x86_64; digest=$(arg RODNEY_LINUX_X64_SHA256) ;;
  aarch64 | arm64) platform=manylinux_2_17_aarch64; digest=$(arg RODNEY_LINUX_ARM64_SHA256) ;;
  *) echo "no Rodney pin for $(uname -m)" >&2; exit 1 ;;
esac
rodney_version=$(arg RODNEY_VERSION)
[[ -n $rodney_version && -n $digest ]] || { echo "no Rodney pin in $containerfile" >&2; exit 1; }
work=$(mktemp -d)
wheel="rodney-$rodney_version-py3-none-$platform.whl"
curl -fsSL -o "$work/$wheel" "https://files.pythonhosted.org/packages/py3/r/rodney/$wheel"
echo "$digest  $work/$wheel" | sha256sum -c - >/dev/null
mkdir -p "$work/bin" "$work/page"
unzip -q -j "$work/$wheel" rodney/bin/rodney -d "$work/bin"
chmod 0755 "$work/bin/rodney"
# A page whose text changes on a click, so a click that did nothing shows.
cat >"$work/page/index.html" <<'HTML'
<!doctype html><title>Trial</title>
<h1 id="h">Count: 0</h1>
<button id="b" onclick="document.getElementById('h').textContent = 'Count: 1'">Add</button>
HTML
chmod -R a+rX "$work"

cleanup() {
  podman rm -f -t 0 --ignore "$name" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

podman run -d --rm --name "$name" \
  --network none \
  --cap-drop=ALL --security-opt=no-new-privileges \
  --user 65532:65532 -e HOME=/tmp \
  --mount "type=bind,src=$bundle,dst=/opt/tracon-services/browser,ro,relabel=shared" \
  --mount "type=bind,src=$work/bin,dst=/opt/rodney,ro,relabel=shared" \
  --mount "type=bind,src=$work/page,dst=/srv/page,ro,relabel=shared" \
  "$image" /opt/tracon-services/browser/run >/dev/null

# Bash's /dev/tcp in the container itself: the base has bash and no curl.
in_sandbox() { podman exec "$name" bash -c "$1"; }
get() {
  in_sandbox "exec 3<>/dev/tcp/127.0.0.1/$port &&
    printf '$1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n' >&3 && { timeout 5 cat <&3 || true; }"
}

version=
for _ in $(seq "$timeout"); do
  if response=$(get 'GET /json/version' 2>/dev/null) && [[ $response == "HTTP/1.1 200"* ]]; then
    version=$(grep -o '"Browser": *"[^"]*"' <<<"$response" || true)
    break
  fi
  if [[ -z $(podman ps -q --filter "name=^$name\$") ]]; then
    echo "the browser exited before it was ready" >&2
    podman logs "$name" >&2 || true
    exit 1
  fi
  sleep 1
done
if [[ -z $version ]]; then
  echo "no CDP answer on 127.0.0.1:$port within ${timeout}s" >&2
  podman logs "$name" >&2 || true
  exit 1
fi
echo "ready: $version"

get 'PUT /json/new?about:blank' | grep -q '"type": *"page"' \
  || { echo "could not open a page over CDP" >&2; podman logs "$name" >&2; exit 1; }
echo "opened a page"

# shellcheck disable=SC2016 # expanded by the bash inside the container
listeners=$(in_sandbox 'for f in /proc/net/tcp /proc/net/tcp6; do
  while read -r _ local _ state _; do [ "$state" = 0A ] && echo "$local"; done < <(tail -n +2 "$f"); done')
exposed=$(grep -vE '^(0100007F|00000000000000000000000001000000):' <<<"$listeners" || true)
if [[ -n $exposed ]]; then
  echo "listening beyond loopback (hex address:port from /proc/net):" >&2
  echo "$exposed" >&2
  exit 1
fi
echo "listening on loopback only: $(tr '\n' ' ' <<<"$listeners")"

uid=$(in_sandbox 'id -u')
[[ $uid != 0 ]] || { echo "the browser runs as root" >&2; exit 1; }
echo "runs as uid $uid"

# Rodney against the running bundle, from inside the sandbox as a session runs it.
rodney() { podman exec "$name" /opt/rodney/rodney "$@"; }
rodney --version | grep -qxF "$rodney_version" \
  || { echo "rodney --version is not $rodney_version" >&2; exit 1; }
rodney connect "127.0.0.1:$port"
rodney open file:///srv/page/index.html
rodney click '#b'
text=$(rodney text '#h')
[[ $text == "Count: 1" ]] || { echo "after the click the heading reads ${text@Q}, not 'Count: 1'" >&2; exit 1; }
rodney screenshot -w 800 -h 400 /tmp/shot.png
size=$(in_sandbox 'stat -c %s /tmp/shot.png')
(( size > 1024 )) || { echo "the screenshot is $size bytes" >&2; exit 1; }
in_sandbox 'head -c 8 /tmp/shot.png | od -An -tx1' | grep -q '89 50 4e 47 0d 0a 1a 0a' \
  || { echo "the screenshot is not a PNG" >&2; exit 1; }
echo "rodney $rodney_version drove the page: clicked, read '$text', screenshot $size bytes"
