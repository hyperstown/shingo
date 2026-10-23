// This file is part of Shingo, a native Signal client.
#include "window/session_widget.h"

#include "data/data_session.h"
#include "dialogs/dialogs_widget.h"
#include "history/history_widget.h"
#include "ui/layers/box_content.h"
#include "ui/qt_object_factory.h"
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_dialogs.h"

namespace Window {

SessionWidget::SessionWidget(
	QWidget *parent,
	not_null<Core::Service*> service,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox)
: RpWidget(parent)
, _session(std::make_unique<Data::Session>(service)) {
	const auto dialogs = Ui::CreateChild<Dialogs::Widget>(
		this,
		_session.get());
	const auto history = Ui::CreateChild<History::Widget>(
		this,
		_session.get(),
		std::move(showBox));
	const auto separator = Ui::CreateChild<Ui::RpWidget>(this);
	separator->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		QPainter(separator).fillRect(clip, st::shadowFg);
	}, separator->lifetime());

	dialogs->mainMenuRequests(
	) | rpl::start_to_stream(_mainMenuRequests, dialogs->lifetime());

	dialogs->chosen(
	) | rpl::on_next([=](const QString &id) {
		dialogs->setActive(id);
		history->showConversation(id);
	}, dialogs->lifetime());

	sizeValue(
	) | rpl::on_next([=](QSize size) {
		const auto left = std::min(st::dialogsWidth, size.width() / 2);
		dialogs->setGeometry(0, 0, left, size.height());
		separator->setGeometry(left, 0, st::lineWidth, size.height());
		history->setGeometry(
			left + st::lineWidth,
			0,
			size.width() - left - st::lineWidth,
			size.height());
	}, lifetime());
}

SessionWidget::~SessionWidget() = default;

rpl::producer<> SessionWidget::mainMenuRequests() const {
	return _mainMenuRequests.events();
}

} // namespace Window
