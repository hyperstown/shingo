#!/usr/bin/env bash
# Builds Shingo inside the podman build image; the binary runs on the host.
#
#   scripts/build.sh [Debug|Release]    configure (first time) and build
#   scripts/build.sh shell              open a shell in the build container
#   scripts/build.sh image              (re)build the container image
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
image=localhost/shingo-build:latest

build_image() {
	# Without the cache: the packages layer never changes, so it would keep
	# the Qt it was first built with.
	podman build --pull=newer --no-cache -t "$image" \
		-f "$root/podman/Containerfile" "$root/podman"
}

run() {
	local tty=()
	[[ -t 0 && -t 1 ]] && tty=(-it)
	podman run --rm "${tty[@]}" \
		-v "$root:$root" \
		-v shingo-cargo-registry:/opt/cargo/registry \
		-v shingo-cargo-git:/opt/cargo/git \
		-w "$root" \
		"$image" "$@"
}

check_qt() {
	local host container
	host=$(pacman -Q qt6-base | cut -d' ' -f2)
	container=$(podman run --rm "$image" pacman -Q qt6-base | cut -d' ' -f2)
	if [[ "$host" != "$container" ]]; then
		echo "Qt mismatch: host has qt6-base $host, build image has $container." >&2
		echo "lib_ui uses Qt private APIs, so they must match exactly." >&2
		echo "Update the host (pacman -Syu) or rebuild the image: $0 image" >&2
		exit 1
	fi
}

case "${1:-Debug}" in
	image)
		build_image
		;;
	shell)
		run bash
		;;
	Debug|Release|RelWithDebInfo)
		podman image exists "$image" || build_image
		check_qt
		config=${1:-Debug}
		dir="build/$config"
		run bash -c "
			set -e
			scripts/prune-cargo.sh $dir/cargo core
			scripts/prune-cargo.sh $dir/calls-cargo calls
			[[ -f $dir/build.ninja ]] || cmake -S . -B $dir -G Ninja \
				-DCMAKE_BUILD_TYPE=$config \
				-DCMAKE_EXPORT_COMPILE_COMMANDS=ON
			cmake --build $dir
		"
		ln -sfn "$dir/compile_commands.json" "$root/compile_commands.json"
		echo "Built: $root/$dir/shingo"
		;;
	*)
		sed -n '2,7p' "$0"
		exit 1
		;;
esac
