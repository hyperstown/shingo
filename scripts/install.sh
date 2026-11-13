#!/usr/bin/env bash
# Installs a built Shingo for the current user, so it shows up in the
# application launcher with its icon. Needs no tools beyond coreutils.
# What scripts/build.sh makes is Shingo Nightly, with data of its own
# (core/flavor.h), so it goes in as shingo-nightly beside a release.
#
#   scripts/install.sh [Debug|Release]    install from build/<config>
#   scripts/install.sh uninstall          remove it again
#
# Installs under ~/.local unless PREFIX is set.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
prefix=${PREFIX:-$HOME/.local}
resources=$root/Shingo/Resources

name=shingo-nightly

uninstall() {
	rm -rf "$prefix/lib/$name"
	rm -f "$prefix/bin/$name" "$prefix/share/applications/$name.desktop"
}

case "${1:-Release}" in
	uninstall)
		uninstall
		;;
	Debug|Release|RelWithDebInfo)
		build=$root/build/$1
		if [[ ! -x "$build/shingo" ]]; then
			echo "No build in $build, run scripts/build.sh $1 first." >&2
			exit 1
		fi
		# The binary finds libshingocore.so and libshingocalls.so next to
		# itself.
		install -Dm755 "$build/shingo" "$prefix/lib/$name/shingo"
		install -Dm755 "$build/libshingocore.so" "$prefix/lib/$name/libshingocore.so"
		install -Dm755 "$build/libshingocalls.so" "$prefix/lib/$name/libshingocalls.so"
		mkdir -p "$prefix/bin"
		ln -sf "$prefix/lib/$name/shingo" "$prefix/bin/$name"
		# The icon is the same for a release.
		install -Dm644 "$resources/art/shingo.svg" \
			"$prefix/share/icons/hicolor/scalable/apps/shingo.svg"
		mkdir -p "$prefix/share/applications"
		sed -e "s|^Exec=shingo|Exec=$prefix/bin/$name|" \
			-e "s|^Name=Shingo|Name=Shingo Nightly|" \
			-e "s|^StartupWMClass=shingo|StartupWMClass=$name|" \
			"$resources/linux/shingo.desktop" \
			> "$prefix/share/applications/$name.desktop.tmp"
		mv "$prefix/share/applications/$name.desktop.tmp" \
			"$prefix/share/applications/$name.desktop"
		echo "Installed to $prefix. Start it from the launcher or with: $prefix/bin/$name"
		;;
	*)
		echo "usage: $0 [Debug|Release|RelWithDebInfo|uninstall]" >&2
		exit 1
		;;
esac
