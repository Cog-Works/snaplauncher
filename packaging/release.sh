#!/usr/bin/env bash
# Builds the setup for the version in Cargo.toml.
#   packaging/release.sh            build only
#   packaging/release.sh --publish  build, then publish it as GitHub release v<version>
set -euo pipefail
cd "$(dirname "$0")/.."

die() {
  echo "error: $*" >&2
  exit 1
}

publish=false
case "$#:${1-}" in
  0:) ;;
  1:--publish) publish=true ;;
  *) die "usage: packaging/release.sh [--publish]" ;;
esac

target=x86_64-pc-windows-gnu
for tool in cargo jq makensis x86_64-w64-mingw32-gcc; do
  command -v "$tool" >/dev/null || die "$tool is not installed"
done

version=$(cargo metadata --locked --no-deps --format-version 1 |
  jq -er '.packages[] | select(.name == "snaplauncher").version')
setup=target/$target/dist/SnapLauncher-Setup-$version.exe

if $publish; then
  commit=$(git rev-parse HEAD)
  [[ -z $(git status --porcelain) ]] || die "commit your changes first"
  tags=$(gh release list --limit 1000 --json tagName --jq '.[].tagName')
  if grep -qxF "v$version" <<< "$tags"; then
    die "v$version is already released: raise the version in Cargo.toml first"
  fi
  gh api "repos/{owner}/{repo}/commits/$commit" --silent || die "push $commit to GitHub first"
fi

cargo test --locked -p snap-core
cargo build --locked --profile dist --target "$target" -p snaplauncher
makensis -V2 "-DVERSION=$version" packaging/setup.nsi
echo "Built $setup"

if $publish; then
  gh release create "v$version" "$setup" --target "$commit" \
    --title "SnapLauncher $version" --generate-notes
fi
