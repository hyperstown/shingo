#!/usr/bin/env bash
# Cargo keeps every build it ever made of each crate, so a target directory
# only grows: by a copy of all dependencies when they or the compiler
# change, and a copy of ours with each version. Run in the build container
# before building: the target starts afresh when the compiler, the
# dependencies or the profiles change, and builds of our own crates and
# incremental caches go when they haven't been touched for a week.
#
#   scripts/prune-cargo.sh <target dir> <workspace dir>
set -euo pipefail

target=$1
workspace=$2

# Our own versions change at each release and rebuild only our crates.
stamp=$({
	rustc -vV
	sed '/^name = "shingo-/{n;d;}' "$workspace/Cargo.lock"
	sed -n '/^\[profile/,$p' "$workspace/Cargo.toml"
	cat "$workspace/.cargo/config.toml" 2>/dev/null || true
} | sha256sum | cut -d' ' -f1)

if [[ -d $target && $(cat "$target/shingo-stamp" 2>/dev/null) != "$stamp" ]]; then
	echo "Compiler or dependencies changed: building $target afresh."
	rm -rf "$target"
fi
mkdir -p "$target"
echo "$stamp" > "$target/shingo-stamp"

# Cargo builds again what's missing.
find "$target" -mindepth 3 -maxdepth 3 -mtime +7 \( \
	-path '*/incremental/*' -o -path '*/examples/*' -o -name '*shingo*' \
\) -exec rm -rf {} +
