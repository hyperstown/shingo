// This file is part of Shingo, a native Signal client.
#pragma once

namespace Core {

// UI preferences, kept next to the database in settings.ini.
[[nodiscard]] bool NightModeSetting();
void SetNightModeSetting(bool enabled);

} // namespace Core
