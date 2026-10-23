// This file is part of Shingo, a native Signal client.
#include "history/history_widget.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "history/history_list.h"
#include "media/media_prepare.h"
#include "media/media_viewer.h"
#include "window/window_theme.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/labels.h"
#include "ui/widgets/scroll_area.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include <QtCore/QMimeData>
#include <QtWidgets/QFileDialog>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_history.h"
#include "styles/style_widgets.h"

namespace History {
namespace {

[[nodiscard]] QString Status(const Data::Conversation &conversation) {
	if (conversation.group) {
		if (conversation.left) {
			return u"You are not a member"_q;
		}
		return (conversation.members == 1)
			? u"1 member"_q
			: u"%1 members"_q.arg(conversation.members);
	}
	return (conversation.phone != conversation.title)
		? conversation.phone
		: QString();
}

} // namespace

Widget::Widget(QWidget *parent, not_null<Data::Session*> session)
: RpWidget(parent)
, _session(session)
, _topBar(Ui::CreateChild<Ui::RpWidget>(this))
, _title(Ui::CreateChild<Ui::FlatLabel>(
	_topBar.get(),
	QString(),
	st::historyTopBarTitle))
, _status(Ui::CreateChild<Ui::FlatLabel>(
	_topBar.get(),
	QString(),
	st::historyTopBarStatus))
, _scroll(Ui::CreateChild<Ui::ScrollArea>(this))
, _composer(Ui::CreateChild<Ui::RpWidget>(this))
, _attach(Ui::CreateChild<Ui::IconButton>(_composer.get(), st::historyAttach))
, _field(Ui::CreateChild<Ui::InputField>(
	_composer.get(),
	st::historyComposeField,
	Ui::InputField::Mode::MultiLine,
	rpl::single(u"Message"_q)))
, _send(Ui::CreateChild<Ui::IconButton>(_composer.get(), st::historySend))
, _background(Window::Theme::ChatBackground()) {
	style::PaletteChanged(
	) | rpl::on_next([=] {
		_background = Window::Theme::ChatBackground();
		update();
	}, lifetime());

	setupTopBar();
	setupComposer();

	_session->conversationUpdated(
	) | rpl::filter([=](const Data::Conversation &conversation) {
		return (conversation.id == _id);
	}) | rpl::on_next([=] {
		updateTitle();
	}, lifetime());

	_scroll->scrollTopValue(
	) | rpl::on_next([=](int top) {
		if (_list) {
			_list->setVisibleTopBottom(top, top + _scroll->height());
		}
	}, lifetime());

	sizeValue(
	) | rpl::on_next([=] {
		updateGeometry();
	}, lifetime());

	showConversation(QString());
}

void Widget::setupTopBar() {
	_topBar->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		auto p = QPainter(_topBar);
		p.fillRect(clip, st::topBarBg);
		p.fillRect(
			0,
			_topBar->height() - st::lineWidth,
			_topBar->width(),
			st::lineWidth,
			st::shadowFg);
	}, _topBar->lifetime());
}

void Widget::setupComposer() {
	_composer->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		auto p = QPainter(_composer);
		p.fillRect(clip, st::historyComposeAreaBg);
		p.fillRect(0, 0, _composer->width(), st::lineWidth, st::shadowFg);
		if (!canSend()) {
			p.setFont(st::normalFont);
			p.setPen(st::historyComposeAreaFgService);
			p.drawText(
				_composer->rect(),
				u"You can't send messages to this group because you're no longer a member."_q,
				QTextOption(Qt::AlignCenter));
		}
	}, _composer->lifetime());

	_field->setSubmitSettings(Ui::InputField::SubmitSettings::Enter);
	_field->submits(
	) | rpl::on_next([=] {
		send();
	}, _field->lifetime());
	_field->heightChanges(
	) | rpl::on_next([=] {
		updateGeometry();
	}, _field->lifetime());
	_send->setClickedCallback([=] {
		send();
	});
	_attach->setClickedCallback([=] {
		chooseFiles();
	});
	_field->setMimeDataHook([=](
			not_null<const QMimeData*> data,
			Ui::InputField::MimeAction action) {
		const auto files = data->hasImage() || ranges::any_of(
			data->urls(),
			&QUrl::isLocalFile);
		if (action == Ui::InputField::MimeAction::Check) {
			return files;
		}
		return files && sendMimeData(data);
	});
	setAcceptDrops(true);
}

void Widget::chooseFiles() {
	if (!canSend() || _id.isEmpty()) {
		return;
	}
	const auto paths = QFileDialog::getOpenFileNames(
		window(),
		u"Choose Files"_q);
	if (!paths.isEmpty()) {
		sendFiles([=] { return Media::PrepareFiles(paths); });
	}
}

bool Widget::sendMimeData(not_null<const QMimeData*> data) {
	auto paths = QStringList();
	for (const auto &url : data->urls()) {
		if (url.isLocalFile()) {
			paths.push_back(url.toLocalFile());
		}
	}
	if (!paths.isEmpty()) {
		sendFiles([=] { return Media::PrepareFiles(paths); });
		return true;
	}
	if (data->hasImage()) {
		const auto image = qvariant_cast<QImage>(data->imageData());
		sendFiles([=] {
			auto result = std::vector<Data::OutgoingFile>();
			if (auto file = Media::PrepareImage(image)) {
				result.push_back(std::move(*file));
			}
			return result;
		});
		return true;
	}
	return false;
}

void Widget::sendFiles(Fn<std::vector<Data::OutgoingFile>()> prepare) {
	if (!canSend() || _id.isEmpty()) {
		return;
	}
	const auto id = _id;
	const auto caption = _field->getLastText().trimmed();
	_field->clear();
	_scroll->scrollToY(_scroll->scrollTopMax());

	// Re-encoding big photos takes a moment, so it runs off the UI thread.
	const auto service = _session->service();
	crl::async([=] {
		auto files = prepare();
		crl::on_main(service, [=, files = std::move(files)] {
			if (!files.empty()) {
				service->sendFiles(id, caption, files);
			}
		});
	});
}

void Widget::showMedia(const Data::Attachment &attachment) {
	Ui::CreateChild<Media::Viewer>(window(), attachment);
}

void Widget::dragEnterEvent(QDragEnterEvent *e) {
	const auto files = !_id.isEmpty()
		&& canSend()
		&& ranges::any_of(e->mimeData()->urls(), &QUrl::isLocalFile);
	if (files) {
		e->acceptProposedAction();
	}
}

void Widget::dragMoveEvent(QDragMoveEvent *e) {
	e->acceptProposedAction();
}

void Widget::dropEvent(QDropEvent *e) {
	if (sendMimeData(e->mimeData())) {
		e->acceptProposedAction();
	}
}

void Widget::showConversation(const QString &id) {
	_id = id;
	const auto shown = !_id.isEmpty();
	_topBar->setVisible(shown);
	_scroll->setVisible(shown);
	_composer->setVisible(shown);
	_list = nullptr;
	if (!shown) {
		_scroll->setOwnedWidget(object_ptr<Ui::RpWidget>(_scroll.get()));
		update();
		return;
	}

	_list = _scroll->setOwnedWidget(object_ptr<ListWidget>(
		_scroll.get(),
		_session,
		_id)).data();
	_list->heightValue(
	) | rpl::combine_previous(
	) | rpl::on_next([=](int previous, int now) {
		// Stay at the newest message when it was in view.
		if (_scroll->scrollTop() + _scroll->height() >= previous) {
			_scroll->scrollToY(now - _scroll->height());
		}
	}, _list->lifetime());
	_list->mediaOpenRequests(
	) | rpl::on_next([=](const Data::Attachment &attachment) {
		showMedia(attachment);
	}, _list->lifetime());
	_list->heightAddedAbove(
	) | rpl::on_next([=](int added) {
		_scroll->scrollToY(_scroll->scrollTop() + added);
	}, _list->lifetime());
	_list->incomingAdded(
	) | rpl::filter([=] {
		return window()->isActiveWindow();
	}) | rpl::on_next([=] {
		markRead();
	}, _list->lifetime());
	_list->heightValue(
	) | rpl::on_next([=] {
		const auto top = _scroll->scrollTop();
		_list->setVisibleTopBottom(top, top + _scroll->height());
	}, _list->lifetime());

	updateTitle();
	updateGeometry();
	markRead();
	_field->clear();
	_field->setFocus();
	update();
}

void Widget::updateTitle() {
	const auto conversation = _session->conversation(_id);
	_title->setText(conversation ? conversation->title : QString());
	_status->setText(conversation ? Status(*conversation) : QString());
	const auto sending = canSend();
	_field->setVisible(sending);
	_send->setVisible(sending);
	_attach->setVisible(sending);
	_composer->update();
	updateGeometry();
}

bool Widget::canSend() const {
	const auto conversation = _session->conversation(_id);
	return !conversation || !conversation->left;
}

void Widget::markRead() {
	const auto conversation = _session->conversation(_id);
	if (conversation && conversation->unread > 0) {
		_session->service()->markRead(_id);
	}
}

void Widget::send() {
	const auto text = _field->getLastText().trimmed();
	if (_id.isEmpty() || text.isEmpty() || !canSend()) {
		return;
	}
	_session->service()->sendText(_id, text);
	_field->clear();
	_scroll->scrollToY(_scroll->scrollTopMax());
}

int Widget::composerHeight() const {
	const auto &margins = st::historyComposeFieldMargins;
	return std::max(
		margins.top() + _field->height() + margins.bottom(),
		st::historySend.height);
}

void Widget::updateGeometry() {
	const auto barHeight = st::historyTopBarHeight;
	const auto &padding = st::historyTopBarPadding;
	_topBar->setGeometry(0, 0, width(), barHeight);
	_title->resizeToWidth(std::max(
		std::min(
			_title->textMaxWidth(),
			width() - padding.left() - padding.right()),
		1));
	const auto hasStatus = (_status->textMaxWidth() > 0);
	_title->moveToLeft(
		padding.left(),
		hasStatus
			? st::historyTopBarTitleTop
			: (barHeight - _title->height()) / 2);
	_status->setVisible(hasStatus);
	_status->resizeToWidth(std::max(
		std::min(
			_status->textMaxWidth(),
			width() - padding.left() - padding.right()),
		1));
	_status->moveToLeft(padding.left(), st::historyTopBarStatusTop);

	const auto &margins = st::historyComposeFieldMargins;
	_field->resizeToWidth(std::max(
		width() - _attach->width() - margins.right() - _send->width(),
		1));
	const auto composer = composerHeight();
	_composer->setGeometry(0, height() - composer, width(), composer);
	_attach->moveToLeft(0, composer - _attach->height());
	_field->moveToLeft(_attach->width(), margins.top());
	_send->moveToRight(0, composer - _send->height());

	const auto wasAtBottom = (_scroll->scrollTop() >= _scroll->scrollTopMax());
	_scroll->setGeometry(0, barHeight, width(), height() - barHeight - composer);
	if (_list) {
		_list->resizeToWidth(width());
		if (wasAtBottom) {
			_scroll->scrollToY(_scroll->scrollTopMax());
		}
	}
}

void Widget::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	{
		auto hq = PainterHighQualityEnabler(p);
		p.drawImage(rect(), _background);
	}
	if (_id.isEmpty()) {
		paintEmpty(p);
	}
}

void Widget::paintEmpty(QPainter &p) {
	const auto text = u"Select a chat to start messaging"_q;
	const auto &padding = st::msgServicePadding;
	const auto &font = st::msgServiceFont;
	const auto textWidth = font->width(text);
	const auto pill = QRect(
		(width() - textWidth) / 2 - padding.left(),
		(height() - font->height) / 2 - padding.top(),
		textWidth + padding.left() + padding.right(),
		font->height + padding.top() + padding.bottom());
	{
		auto hq = PainterHighQualityEnabler(p);
		const auto radius = std::min(st::msgServiceRadius, pill.height() / 2);
		p.setPen(Qt::NoPen);
		p.setBrush(st::msgServiceBg);
		p.drawRoundedRect(pill, radius, radius);
	}
	p.setFont(font);
	p.setPen(st::msgServiceFg);
	p.drawText(pill, text, QTextOption(Qt::AlignCenter));
}

} // namespace History
