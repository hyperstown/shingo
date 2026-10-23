// This file is part of Shingo, a native Signal client.
#include "ui/button_icon.h"

#include "ui/widgets/buttons.h"
#include "ui/qt_object_factory.h"

namespace Ui {

void AddButtonIcon(not_null<SettingsButton*> button, const style::icon &icon) {
	const auto widget = CreateChild<RpWidget>(button.get());
	widget->setAttribute(Qt::WA_TransparentForMouseEvents);
	widget->resize(icon.size());
	widget->show();
	widget->paintRequest(
	) | rpl::on_next([=, &icon] {
		auto p = QPainter(widget);
		icon.paint(p, 0, 0, widget->width());
	}, widget->lifetime());
	button->heightValue(
	) | rpl::on_next([=](int height) {
		widget->moveToLeft(
			button->st().iconLeft,
			(height - widget->height()) / 2);
	}, widget->lifetime());
}

} // namespace Ui
