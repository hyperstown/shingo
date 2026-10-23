// This file is part of Shingo, a native Signal client.
#include "ui/timer_menu.h"

#include "ui/format.h"
#include "ui/widgets/popup_menu.h"

namespace Ui {
namespace {

constexpr auto kMinute = 60;
constexpr auto kHour = 60 * kMinute;
constexpr auto kDay = 24 * kHour;
constexpr auto kWeek = 7 * kDay;

} // namespace

void FillTimerMenu(
		not_null<PopupMenu*> menu,
		int current,
		Fn<void(int)> chosen) {
	const auto choices = {
		0,
		4 * kWeek,
		kWeek,
		kDay,
		8 * kHour,
		kHour,
		5 * kMinute,
		30,
	};
	for (const auto seconds : choices) {
		const auto text = seconds ? FormatDuration(seconds) : u"Off"_q;
		const auto mark = (seconds == current) ? u"  ✓"_q : QString();
		menu->addAction(text + mark, [=] {
			chosen(seconds);
		});
	}
}

} // namespace Ui
