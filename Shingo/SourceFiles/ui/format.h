// This file is part of Shingo, a native Signal client.
#pragma once

#include <QtCore/QDate>

namespace Ui {

// All take Signal timestamps: milliseconds since the epoch.
[[nodiscard]] QString FormatTime(uint64 timestamp);
[[nodiscard]] QString FormatDialogDate(uint64 timestamp);
[[nodiscard]] QString FormatDayTitle(uint64 timestamp);
[[nodiscard]] QDate TimestampDate(uint64 timestamp);

// "340 B", "1.2 MB" and so on.
[[nodiscard]] QString FormatSize(int64 bytes);

} // namespace Ui
