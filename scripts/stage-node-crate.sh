#!/usr/bin/env bash
# Copy the files the node embeds from outside node/ into node/staged/, so
# `cargo package -p tracon` (and `cargo publish`) carries them. A build from the
# package reads them there; a build in the repository keeps reading the
# originals (see assets_root in node/build.rs).
#
# Needs the interface built first (`just spa`): a crate carrying the
# "SPA not built" placeholder would install a node with no interface.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
staged="$root/node/staged"

index="$root/spa/dist/index.html"
if [ ! -f "$index" ] || grep -q 'SPA not built' "$index"; then
    echo "spa/dist is not built; run \`just spa\` first" >&2
    exit 1
fi

rm -rf "$staged"
mkdir -p "$staged/spa" "$staged/deploy/kubernetes" "$staged/containers/browser" "$staged/containers/do-sandbox"
cp -R "$root/spa/dist" "$staged/spa/dist"
cp -R "$root/deploy/systemd" "$root/deploy/launchd" "$staged/deploy/"
cp -R "$root/deploy/kubernetes/base" "$staged/deploy/kubernetes/base"
cp "$root/containers/browser/Containerfile" "$staged/containers/browser/Containerfile"
cp "$root/containers/do-sandbox/Containerfile" "$staged/containers/do-sandbox/Containerfile"
echo "staged $(find "$staged" -type f | wc -l | tr -d ' ') files in node/staged"
