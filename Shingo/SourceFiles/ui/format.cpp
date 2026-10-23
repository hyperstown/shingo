// This file is part of Shingo, a native Signal client.
#include "ui/format.h"

#include <QtCore/QDateTime>
#include <QtCore/QLocale>

namespace Ui {
namespace {

constexpr auto kWeekDays = 6;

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

} // namespace Ui
