#!/usr/bin/env bash
# Builds the AppImage for GitHub releases in the podman release image:
# Shingo with its own Qt, built on a C library old enough to run on the
# current distributions.
#
#   scripts/release.sh          build build/AppImage/Shingo-<version>-x86_64.AppImage
#   scripts/release.sh shell    open a shell in the release container
#   scripts/release.sh image    (re)build the release image
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
image=localhost/shingo-release:latest
version=$(sed -n 's/^    VERSION \([0-9.]*\)$/\1/p' "$root/CMakeLists.txt")

build_image() {
	podman build --pull=newer -t "$image" \
		-f "$root/podman/Containerfile.release" "$root/podman"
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

case "${1:-build}" in
	image)
		build_image
		;;
	shell)
		run bash
		;;
	build)
		podman image exists "$image" || build_image
		dir=build/AppImage
		run bash -c "
			set -e
			source /opt/rh/gcc-toolset-14/enable
			scripts/prune-cargo.sh $dir/build/cargo core
			scripts/prune-cargo.sh $dir/build/calls-cargo calls
			# OpenGL as libGL.so.1, like Qt's own libraries: GLVND's
			# libOpenGL.so.0 is missing from many installations. Configured
			# each time, so a build from before is Shingo rather than
			# Shingo Nightly too.
			cmake -S . -B $dir/build -G Ninja \
				-DCMAKE_BUILD_TYPE=Release \
				-DCMAKE_PREFIX_PATH=\$QT_DIR \
				-DOpenGL_GL_PREFERENCE=LEGACY \
				-DSHINGO_RELEASE=ON
			cmake --build $dir/build

			# The AppDir is made anew each time from the build.
			rm -rf $dir/AppDir $dir/icon
			install -Dm755 $dir/build/shingo $dir/AppDir/usr/bin/shingo
			mkdir $dir/icon
			rsvg-convert -w 256 -h 256 -o $dir/icon/shingo.png \
				Shingo/Resources/art/shingo.svg
			cd $dir
			export QMAKE=\$QT_DIR/bin/qmake
			export EXTRA_PLATFORM_PLUGINS='libqwayland.so;libqoffscreen.so'
			export LD_LIBRARY_PATH=$root/$dir/build

			# Qt's TLS backend loads libssl itself; it comes along with
			# the libcrypto the rest links, as distributions are moving
			# on to OpenSSL 4.
			linuxdeploy-x86_64.AppImage \
				--appdir AppDir \
				--executable AppDir/usr/bin/shingo \
				--library /usr/lib64/libssl.so.3 \
				--desktop-file $root/Shingo/Resources/linux/shingo.desktop \
				--icon-file $root/Shingo/Resources/art/shingo.svg \
				--icon-file icon/shingo.png \
				--plugin qt

			# linuxdeploy puts the SVG on top, but the AppImage's own icon
			# must be a PNG.
			ln -s usr/share/icons/hicolor/256x256/apps/shingo.png AppDir/.DirIcon
			VERSION=$version linuxdeploy-x86_64.AppImage \
				--appdir AppDir \
				--output appimage
		"
		echo "Built: $root/build/AppImage/Shingo-$version-x86_64.AppImage"
		;;
	*)
		sed -n '2,8p' "$0"
		exit 1
		;;
esac
