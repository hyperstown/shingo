// This file is part of Shingo, a native Signal client.
#pragma once

#include <QtCore/QDate>

namespace Ui {

// All take Signal timestamps: milliseconds since the epoch.
[[nodiscard]] QString FormatTime(uint64 timestamp);
[[nodiscard]] QString FormatDialogDate(uint64 timestamp);
[[nodiscard]] QString FormatDayTitle(uint64 timestamp);
[[nodiscard]] QDate TimestampDate(uint64 timestamp);

// "today at 12:34", "yesterday at 12:34" or "12.10.26 at 12:34".
[[nodiscard]] QString FormatSeenTime(uint64 timestamp);

// "340 B", "1.2 MB" and so on.
[[nodiscard]] QString FormatSize(int64 bytes);

// "1 week", "8 hours", like the notices of timer changes.
[[nodiscard]] QString FormatDuration(int seconds);
// "1w", "8h", for the auto-delete button.
[[nodiscard]] QString FormatDurationShort(int seconds);
// "35 sec", "2 min 31 sec", "1 h 5 min", like Telegram's call messages.
[[nodiscard]] QString FormatCallDuration(int seconds);
// "0:05", "12:34", "1:02:03", like Signal-Desktop's
// durationToPlaybackText.
[[nodiscard]] QString FormatPlaybackTime(crl::time duration);

} // namespace Ui
