// This file is part of Shingo, a native Signal client.
#pragma once

#include <QtCore/QDate>

namespace Ui {

// All take Signal timestamps: milliseconds since the epoch.
[[nodiscard]] QString FormatTime(uint64 timestamp);
[[nodiscard]] QString FormatDialogDate(uint64 timestamp);
[[nodiscard]] QString FormatDayTitle(uint64 timestamp);
[[nodiscard]] QDate TimestampDate(uint64 timestamp);

} // namespace Ui
