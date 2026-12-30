#!/bin/sh
# From the repository root: check the example, then check it again with the tracker's login.
set -eu
umask 077
work=$(mktemp -d /tmp/mcp.XXXXXXXX)
trap 'rm -rf "$work"' EXIT
cp "${DEKOPON_PROVIDER_COMPONENT:-mcp-provider.wasm}" "$work/mcp-provider.wasm"
chmod 600 "$work/mcp-provider.wasm"

cp examples/tracker/broker.yaml "$work/public.yaml"
cat examples/tracker/open.cedar examples/tracker/named-tools.cedar > "$work/policies.cedar"
dekopon-brokerd check "$work/public.yaml" --materialized

sed 's/# secret:/secret:/' "$work/public.yaml" > "$work/tracker.yaml"
cat examples/tracker/login.yaml >> "$work/tracker.yaml"
cat examples/tracker/login.cedar >> "$work/policies.cedar"
sed "s|/run/tracker/bearer|$work/bearer|" examples/tracker/secret-map.json > "$work/secret-map.json"
openssl rand -hex 24 > "$work/bearer"
dekopon-brokerd check "$work/tracker.yaml" --materialized
