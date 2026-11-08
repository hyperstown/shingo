// This file is part of Shingo, a native Signal client.
#include "ui/format.h"

#include <QtCore/QDateTime>
#include <QtCore/QLocale>

namespace Ui {
namespace {

constexpr auto kWeekDays = 6;

struct DurationUnit {
	int seconds = 0;
	QString name;
	QString letter;
};

// The largest unit the duration is a whole number of.
[[nodiscard]] std::pair<int, DurationUnit> SplitDuration(int seconds) {
	const auto units = std::array{
		DurationUnit{ 7 * 24 * 60 * 60, u"week"_q, u"w"_q },
		DurationUnit{ 24 * 60 * 60, u"day"_q, u"d"_q },
		DurationUnit{ 60 * 60, u"hour"_q, u"h"_q },
		DurationUnit{ 60, u"minute"_q, u"m"_q },
		DurationUnit{ 1, u"second"_q, u"s"_q },
	};
	for (const auto &unit : units) {
		if (seconds % unit.seconds == 0) {
			return { seconds / unit.seconds, unit };
		}
	}
	return { seconds, units.back() };
}

[[nodiscard]] QDateTime ToDateTime(uint64 timestamp) {
	return QDateTime::fromMSecsSinceEpoch(qint64(timestamp));
}

} // namespace

QString FormatTime(uint64 timestamp) {
	return QLocale().toString(ToDateTime(timestamp).time(), QLocale::ShortFormat);
}

QString FormatDialogDate(uint64 timestamp) {
	const auto date = TimestampDate(timestamp);
	const auto today = QDate::currentDate();
	if (date == today) {
		return FormatTime(timestamp);
	} else if (date.daysTo(today) <= kWeekDays && date <= today) {
		return QLocale().dayName(date.dayOfWeek(), QLocale::ShortFormat);
	}
	return QLocale().toString(date, QLocale::ShortFormat);
}

QString FormatDayTitle(uint64 timestamp) {
	const auto date = TimestampDate(timestamp);
	const auto today = QDate::currentDate();
	if (date == today) {
		return u"Today"_q;
	} else if (date == today.addDays(-1)) {
		return u"Yesterday"_q;
	} else if (date.year() == today.year()) {
		return QLocale().toString(date, u"MMMM d"_q);
	}
	return QLocale().toString(date, u"MMMM d, yyyy"_q);
}

QDate TimestampDate(uint64 timestamp) {
	return ToDateTime(timestamp).date();
}

QString FormatSeenTime(uint64 timestamp) {
	const auto date = TimestampDate(timestamp);
	const auto today = QDate::currentDate();
	const auto day = (date == today)
		? u"today"_q
		: (date == today.addDays(-1))
		? u"yesterday"_q
		: QLocale().toString(date, QLocale::ShortFormat);
	return u"%1 at %2"_q.arg(day, FormatTime(timestamp));
}

QString FormatSize(int64 bytes) {
	constexpr auto kUnit = 1024.;
	if (bytes < kUnit) {
		return u"%1 B"_q.arg(bytes);
	}
	const auto units = { u"KB"_q, u"MB"_q, u"GB"_q };
	auto value = bytes / kUnit;
	for (const auto &unit : units) {
		if (value < kUnit || unit == u"GB"_q) {
			return u"%1 %2"_q.arg(
				QString::number(value, 'f', (value < 10.) ? 1 : 0),
				unit);
		}
		value /= kUnit;
	}
	return QString();
}

QString FormatDuration(int seconds) {
	const auto [count, unit] = SplitDuration(seconds);
	return (count == 1)
		? (u"1 "_q + unit.name)
		: u"%1 %2s"_q.arg(count).arg(unit.name);
}

QString FormatDurationShort(int seconds) {
	const auto [count, unit] = SplitDuration(seconds);
	return QString::number(count) + unit.letter;
}

QString FormatCallDuration(int seconds) {
	if (seconds >= 3600) {
		return u"%1 h %2 min"_q.arg(seconds / 3600).arg((seconds % 3600) / 60);
	} else if (seconds >= 60) {
		return u"%1 min %2 sec"_q.arg(seconds / 60).arg(seconds % 60);
	}
	return u"%1 sec"_q.arg(seconds);
}

QString FormatPlaybackTime(crl::time duration) {
	const auto seconds = int(std::max(duration, crl::time(0)) / 1000);
	const auto two = [](int value) {
		return u"%1"_q.arg(value, 2, 10, QChar('0'));
	};
	return (seconds >= 3600)
		? u"%1:%2:%3"_q.arg(seconds / 3600)
			.arg(two((seconds / 60) % 60))
			.arg(two(seconds % 60))
		: u"%1:%2"_q.arg(seconds / 60).arg(two(seconds % 60));
}

} // namespace Ui
