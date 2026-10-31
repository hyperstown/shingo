// This file is part of Shingo, a native Signal client.
// Mirrors Telegram Desktop's calls/ui/calls_device_menu.cpp.
#include "calls/calls_device_menu.h"

#include "calls/calls_devices.h"
#include "ui/qt_object_factory.h"
#include "ui/widgets/checkbox.h"
#include "ui/widgets/labels.h"
#include "ui/widgets/menu/menu_item_base.h"
#include "ui/widgets/popup_menu.h"
#include "ui/widgets/scroll_area.h"
#include "ui/wrap/vertical_layout.h"
#include "styles/style_calls.h"

namespace Calls {
namespace {

// More than this many devices scroll, with half of one more showing.
constexpr auto kMaxShownDevices = 5;

struct Selection {
	QString title;
	std::vector<QString> names;
	int chosen = 0;
	Fn<void(int index)> choose;
};

class Subsection final : public Ui::Menu::ItemBase {
public:
	Subsection(
		not_null<Ui::Menu::Menu*> parent,
		const style::Menu &st,
		const QString &text);

	not_null<QAction*> action() const override;
	bool isEnabled() const override;

private:
	int contentHeight() const override;

	const style::Menu &_st;
	const base::unique_qptr<Ui::FlatLabel> _text;
	const not_null<QAction*> _dummyAction;

};

class Selector final : public Ui::Menu::ItemBase {
public:
	Selector(
		not_null<Ui::Menu::Menu*> parent,
		const style::Menu &st,
		Selection selection);

	not_null<QAction*> action() const override;
	bool isEnabled() const override;

private:
	int contentHeight() const override;

	const base::unique_qptr<Ui::ScrollArea> _scroll;
	const not_null<Ui::VerticalLayout*> _list;
	const not_null<QAction*> _dummyAction;

};

Subsection::Subsection(
	not_null<Ui::Menu::Menu*> parent,
	const style::Menu &st,
	const QString &text)
: Ui::Menu::ItemBase(parent, st)
, _st(st)
, _text(base::make_unique_q<Ui::FlatLabel>(
	this,
	text,
	st::callDeviceSelectionLabel))
, _dummyAction(Ui::CreateChild<QAction>(parent.get())) {
	setPointerCursor(false);
	fitToMenuWidth();
	_text->resizeToWidth(st::callDeviceSelectionLabel.minWidth);
	_text->moveToLeft(st.itemPadding.left(), st.itemPadding.top());
}

not_null<QAction*> Subsection::action() const {
	return _dummyAction;
}

bool Subsection::isEnabled() const {
	return false;
}

int Subsection::contentHeight() const {
	return _st.itemPadding.top()
		+ _text->height()
		+ _st.itemPadding.bottom();
}

Selector::Selector(
	not_null<Ui::Menu::Menu*> parent,
	const style::Menu &st,
	Selection selection)
: Ui::Menu::ItemBase(parent, st)
, _scroll(base::make_unique_q<Ui::ScrollArea>(this))
, _list(_scroll->setOwnedWidget(object_ptr<Ui::VerticalLayout>(this)))
, _dummyAction(Ui::CreateChild<QAction>(parent.get())) {
	setPointerCursor(false);
	fitToMenuWidth();

	const auto padding = st.itemPadding;
	const auto group = std::make_shared<Ui::RadiobuttonGroup>(
		selection.chosen);
	group->setChangedCallback(std::move(selection.choose));
	if (selection.names.empty()) {
		const auto none = _list->add(
			object_ptr<Ui::Radiobutton>(
				_list.get(),
				std::make_shared<Ui::RadiobuttonGroup>(),
				0,
				u"No devices available"_q,
				st::groupCallCheckbox,
				st::groupCallRadio),
			padding);
		none->setDisabled(true);
	}
	for (auto i = 0; i != int(selection.names.size()); ++i) {
		_list->add(
			object_ptr<Ui::Radiobutton>(
				_list.get(),
				group,
				i,
				selection.names[i],
				st::groupCallCheckbox,
				st::groupCallRadio),
			padding);
	}
	resize(width(), contentHeight());
}

not_null<QAction*> Selector::action() const {
	return _dummyAction;
}

bool Selector::isEnabled() const {
	return false;
}

int Selector::contentHeight() const {
	_list->resizeToWidth(width());
	const auto count = _list->count();
	if (count <= kMaxShownDevices) {
		_scroll->resize(width(), _list->height());
	} else {
		const auto row = _list->height() / count;
		_scroll->resize(width(), row * kMaxShownDevices + row / 2);
	}
	return _scroll->height();
}

[[nodiscard]] std::vector<Selection> Selections(
		not_null<Devices*> devices,
		bool camera) {
	if (camera) {
		return { {
			.title = u"Camera"_q,
			.names = devices->cameras(),
			.chosen = devices->camera(),
			.choose = [=](int index) { devices->chooseCamera(index); },
		} };
	}
	return {
		{
			.title = u"Speakers"_q,
			.names = devices->speakers(),
			.chosen = devices->speaker(),
			.choose = [=](int index) { devices->chooseSpeaker(index); },
		},
		{
			.title = u"Microphone"_q,
			.names = devices->microphones(),
			.chosen = devices->microphone(),
			.choose = [=](int index) { devices->chooseMicrophone(index); },
		},
	};
}

} // namespace

base::unique_qptr<Ui::PopupMenu> ShowDevicesMenu(
		not_null<QWidget*> button,
		not_null<Devices*> devices,
		bool camera) {
	auto result = base::make_unique_q<Ui::PopupMenu>(
		button->window(),
		st::callDeviceSelectionMenu);
	const auto raw = result.get();
	for (auto &selection : Selections(devices, camera)) {
		if (!raw->empty()) {
			raw->addSeparator();
		}
		raw->addAction(base::make_unique_q<Subsection>(
			raw->menu(),
			raw->st().menu,
			selection.title));
		raw->addAction(base::make_unique_q<Selector>(
			raw->menu(),
			raw->st().menu,
			std::move(selection)));
	}
	raw->setForcedVerticalOrigin(Ui::PopupMenu::VerticalOrigin::Bottom);
	raw->popup(button->mapToGlobal(QPoint())
		- QPoint(st::callDeviceSelectionMenu.menu.widthMin / 2, 0));
	return result;
}

} // namespace Calls
