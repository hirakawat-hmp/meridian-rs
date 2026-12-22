#!/bin/sh
# Makes target/dist/meridian-mcp.mcpb and the plugin that contains it.
# usage: plugin/package.sh <folder with meridian-mcp (Mac), meridian-mcp.exe (Windows) or both>
set -eu
binaries=$(cd "$1" && pwd)
cd "$(dirname "$0")/.."
version=$(cargo metadata --no-deps --format-version 1 | jq -r '.packages[] | select(.name == "meridian-mcp").version')
dist=$PWD/target/dist
rm -rf "$dist"
mkdir -p "$dist/mcpb/server" "$dist/plugin"

platforms='[]'
add() {
  [ -f "$binaries/$1" ] || return 0
  cp "$binaries/$1" "$dist/mcpb/server/"
  chmod +x "$dist/mcpb/server/$1" # GitHub Actions drops it between jobs.
  platforms=$(echo "$platforms" | jq -c --arg p "$2" '. + [$p]')
}
add meridian-mcp darwin
add meridian-mcp.exe win32
[ "$platforms" != '[]' ] || { echo "no binary in $binaries" >&2; exit 1; }
jq --arg v "$version" --argjson p "$platforms" '.version = $v | .compatibility.platforms = $p' \
  plugin/manifest.json > "$dist/mcpb/manifest.json"
cp LICENSE "$dist/mcpb/"
python3 plugin/licenses.py > "$dist/mcpb/THIRD_PARTY_LICENSES.txt"
(cd "$dist/mcpb" && zip -qrX ../meridian-mcp.mcpb .)

cp -R plugin/.claude-plugin plugin/skills LICENSE UPSTREAM.md "$dist/plugin/"
cp "$dist/meridian-mcp.mcpb" "$dist/plugin/"
jq --arg v "$version" '.version = $v | .mcpServers = "./meridian-mcp.mcpb"' \
  plugin/.claude-plugin/plugin.json > "$dist/plugin/.claude-plugin/plugin.json"
(cd "$dist/plugin" && zip -qrX ../meridian-mcp-plugin.zip . -x '*.DS_Store')
rm -r "$dist/mcpb"
echo "$dist: $platforms"
