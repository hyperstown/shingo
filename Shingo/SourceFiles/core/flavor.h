// This file is part of Shingo, a native Signal client.
#pragma once

namespace Core {

// Builds made while developing are Shingo Nightly, with their own data
// folder, launcher entry and window class, so they never touch a
// release's; release builds (SHINGO_RELEASE, from scripts/release.sh)
// are Shingo.
#ifdef SHINGO_RELEASE
inline constexpr auto kNightly = false;
#else
inline constexpr auto kNightly = true;
#endif

// The name people see.
[[nodiscard]] inline QString AppName() {
	return kNightly ? u"Shingo Nightly"_q : u"Shingo"_q;
}

// The desktop entry, window class and app id.
[[nodiscard]] inline QString AppId() {
	return kNightly ? u"shingo-nightly"_q : u"shingo"_q;
}

// Qt's application name, which names the data folder: ~/.local/share/Shingo
// for releases, ~/.local/share/shingo-nightly while developing.
[[nodiscard]] inline QString DataName() {
	return kNightly ? u"shingo-nightly"_q : u"Shingo"_q;
}

} // namespace Core
