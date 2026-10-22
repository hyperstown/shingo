// This file is part of Shingo, a native Signal client.
#include "core/settings.h"

#include "core/integrations.h"

#include <QtCore/QSettings>

namespace Core {
namespace {

[[nodiscard]] QSettings Settings() {
	return QSettings(WorkingDir() + u"settings.ini"_q, QSettings::IniFormat);
}

} // namespace

bool NightModeSetting() {
	return Settings().value(u"night_mode"_q, false).toBool();
}

void SetNightModeSetting(bool enabled) {
	Settings().setValue(u"night_mode"_q, enabled);
}

} // namespace Core
