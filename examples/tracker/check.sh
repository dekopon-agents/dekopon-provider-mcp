#!/bin/sh
# From the repository root, check the README as printed, then enable the tracker login.
set -eu
umask 077
work=$(mktemp -d /tmp/mcp.XXXXXXXX)
trap 'rm -rf "$work"' EXIT
cp "${DEKOPON_PROVIDER_COMPONENT:?build the component first}" "$work/mcp-provider.wasm"
chmod 600 "$work/mcp-provider.wasm"

blocks() {
    awk -v lang="$1" '$0 == "```" lang { copy=1; next } $0 == "```" { copy=0 } copy' README.md
}

blocks yaml > "$work/public.yaml"
blocks cedar > "$work/policies.cedar"
dekopon-brokerd check "$work/public.yaml" --materialized

sed 's/# secret:/secret:/' "$work/public.yaml" > "$work/tracker.yaml"
cat examples/tracker/login.yaml >> "$work/tracker.yaml"
cat examples/tracker/login.cedar >> "$work/policies.cedar"
sed "s|/run/tracker/bearer|$work/bearer|" examples/tracker/secret-map.json > "$work/secret-map.json"
openssl rand -hex 24 > "$work/bearer"
dekopon-brokerd check "$work/tracker.yaml" --materialized
