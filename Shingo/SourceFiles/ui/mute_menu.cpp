// This file is part of Shingo, a native Signal client.
#include "ui/mute_menu.h"

#include "ui/widgets/popup_menu.h"

#include <QtCore/QDateTime>

namespace Ui {
namespace {

constexpr auto kHour = uint64(60 * 60 * 1000);
constexpr auto kMuteAlways = uint64(9007199254740991); // Number.MAX_SAFE_INTEGER

} // namespace

void FillMuteMenu(not_null<PopupMenu*> menu, Fn<void(uint64)> mute) {
	const auto add = [&](const QString &text, uint64 duration) {
		menu->addAction(text, [=] {
			const auto now = uint64(QDateTime::currentMSecsSinceEpoch());
			mute(duration ? (now + duration) : kMuteAlways);
		});
	};
	add(u"Mute for 1 hour"_q, kHour);
	add(u"Mute for 8 hours"_q, 8 * kHour);
	add(u"Mute for 1 day"_q, 24 * kHour);
	add(u"Mute for 1 week"_q, 7 * 24 * kHour);
	add(u"Mute always"_q, 0);
}

} // namespace Ui
