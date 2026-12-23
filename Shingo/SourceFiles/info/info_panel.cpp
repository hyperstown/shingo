// This file is part of Shingo, a native Signal client.
#include "info/info_panel.h"

#include "base/invoke_queued.h"
#include "data/data_session.h"
#include "info/info_common_groups.h"
#include "info/info_media.h"
#include "info/info_profile.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/labels.h"
#include "ui/widgets/scroll_area.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "window/window_theme.h"
#include "window/window_title.h"
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_history.h"
#include "styles/style_info.h"

namespace Info {
namespace {

[[nodiscard]] QString MediaTitle(Data::MediaKind kind) {
	using Kind = Data::MediaKind;
	switch (kind) {
	case Kind::Photos: return u"Photos"_q;
	case Kind::Videos: return u"Videos"_q;
	case Kind::Files: return u"Files"_q;
	case Kind::Voice: return u"Voice messages"_q;
	}
	Unexpected("Kind in MediaTitle.");
}

} // namespace

Panel::Panel(
	QWidget *parent,
	not_null<Data::Session*> session,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox)
: RpWidget(parent)
, _session(session)
, _showBox(std::move(showBox))
, _topBar(Ui::CreateChild<Ui::RpWidget>(this))
, _topBarShadow(Window::Theme::CreateEdgeShadow(
	this,
	Window::Theme::EdgeShadowSide::Bottom))
, _back(Ui::CreateChild<Ui::IconButton>(_topBar.get(), st::infoTopBarBack))
, _close(Ui::CreateChild<Ui::IconButton>(_topBar.get(), st::infoTopBarClose))
, _title(Ui::CreateChild<Ui::FlatLabel>(
	_topBar.get(),
	QString(),
	st::infoTopBarTitle))
, _scroll(Ui::CreateChild<Ui::ScrollArea>(this))
, _shadow(st::historyComposeShadow) {
	Window::MarkTitleArea(this, Window::TitleArea::Full);
	Window::MarkTitleArea(_topBar, Window::TitleArea::Full);
	_title->setAttribute(Qt::WA_TransparentForMouseEvents);
	// The panel's own background shows through, round where it is.
	_topBar->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		auto p = QPainter(_topBar);
		// Over the chat it's in the chat's header's place, like it.
		if (_coversChat) {
			Window::Theme::FillPanel(p, _topBar, clip, st::topBarBg);
			return;
		}
		const auto media = !_stack.empty() && _stack.back().media;
		if (media) {
			p.fillRect(
				0,
				_topBar->height() - st::lineWidth,
				_topBar->width(),
				st::lineWidth,
				st::shadowFg);
		}
	}, _topBar->lifetime());

	// Pages are replaced from their own click handlers, so not right away.
	_back->setClickedCallback([=] {
		InvokeQueued(this, [=] {
			if (_stack.size() > 1) {
				back();
			} else {
				_closeRequests.fire({});
			}
		});
	});
	_close->setClickedCallback([=] {
		_closeRequests.fire({});
	});

	_scroll->scrollTopValue(
	) | rpl::on_next([=](int top) {
		if (_content) {
			_content->setVisibleTopBottom(top, top + _scroll->height());
		}
	}, lifetime());

	sizeValue(
	) | rpl::on_next([=] {
		updateGeometry();
	}, lifetime());
}

void Panel::showConversation(const QString &id) {
	if (_chatId == id && !_stack.empty()) {
		return;
	}
	_chatId = id;
	_stack.clear();
	if (!id.isEmpty()) {
		push({ .conversationId = id });
	}
}

void Panel::showProfile(const QString &id) {
	if (_stack.empty() || _stack.back().conversationId != id
		|| _stack.back().media || _stack.back().commonGroups) {
		push({ .conversationId = id });
	}
}

rpl::producer<> Panel::closeRequests() const {
	return _closeRequests.events();
}

rpl::producer<QString> Panel::chatRequests() const {
	return _chatRequests.events();
}

rpl::producer<Data::MediaGallery> Panel::mediaOpenRequests() const {
	return _mediaOpenRequests.events();
}

rpl::producer<> Panel::chatColorRequests() const {
	return _chatColorRequests.events();
}

rpl::producer<> Panel::deleteChatRequests() const {
	return _deleteChatRequests.events();
}

void Panel::push(Page page) {
	_stack.push_back(std::move(page));
	showPage();
}

void Panel::back() {
	if (_stack.size() > 1) {
		_stack.pop_back();
		showPage();
	}
}

void Panel::showPage() {
	const auto &page = _stack.back();
	_back->setVisible(_stack.size() > 1 || _coversChat);
	_title->setText(page.media
		? MediaTitle(*page.media)
		: page.commonGroups
		? u"Groups in common"_q
		: QString());
	_topBar->update();

	// The area still scrolls as it lets the old page go.
	_content = nullptr;
	const auto id = page.conversationId;
	if (page.media) {
		const auto media = _scroll->setOwnedWidget(object_ptr<MediaWidget>(
			_scroll.get(),
			_session,
			id,
			*page.media)).data();
		media->openRequests(
		) | rpl::start_to_stream(_mediaOpenRequests, media->lifetime());
		_content = media;
	} else if (page.commonGroups) {
		const auto groups = _scroll->setOwnedWidget(
			object_ptr<CommonGroupsWidget>(
				_scroll.get(),
				_session,
				id)).data();
		groups->chatRequests(
		) | rpl::on_next([=](const QString &chat) {
			InvokeQueued(this, [=] {
				_chatRequests.fire_copy(chat);
			});
		}, groups->lifetime());
		_content = groups;
	} else {
		const auto profile = _scroll->setOwnedWidget(
			object_ptr<ProfileWidget>(
				_scroll.get(),
				_session,
				id,
				(id == _chatId),
				_showBox)).data();
		profile->mediaRequests(
		) | rpl::on_next([=](Data::MediaKind kind) {
			InvokeQueued(this, [=] {
				push({ .conversationId = id, .media = kind });
			});
		}, profile->lifetime());
		profile->memberRequests(
		) | rpl::on_next([=](const QString &member) {
			InvokeQueued(this, [=] {
				push({ .conversationId = member });
			});
		}, profile->lifetime());
		profile->colorRequests(
		) | rpl::start_to_stream(_chatColorRequests, profile->lifetime());
		profile->deleteChatRequests(
		) | rpl::start_to_stream(_deleteChatRequests, profile->lifetime());
		profile->commonGroupsRequests(
		) | rpl::on_next([=] {
			InvokeQueued(this, [=] {
				push({ .conversationId = id, .commonGroups = true });
			});
		}, profile->lifetime());
		profile->chatRequests(
		) | rpl::on_next([=](const QString &chat) {
			InvokeQueued(this, [=] {
				_chatRequests.fire_copy(chat);
			});
		}, profile->lifetime());
		_content = profile;
	}
	_content->heightValue(
	) | rpl::on_next([=] {
		const auto top = _scroll->scrollTop();
		_content->setVisibleTopBottom(top, top + _scroll->height());
	}, _content->lifetime());
	updateGeometry();
	_scroll->scrollToY(0);
}

void Panel::setFloating(bool floating) {
	if (_floating != floating) {
		_floating = floating;
		updateGeometry();
		update();
	}
}

void Panel::setCoversChat(bool covers) {
	if (_coversChat != covers) {
		_coversChat = covers;
		_back->setVisible(_stack.size() > 1 || _coversChat);
		updateGeometry();
		_topBar->update();
	}
}

void Panel::setTitleControlsSkip(int skip) {
	if (_titleControlsSkip != skip) {
		_titleControlsSkip = skip;
		updateGeometry();
	}
}

QMargins Panel::shadowExtend() const {
	return _shadow.extend();
}

QRect Panel::card() const {
	return _floating ? rect().marginsRemoved(_shadow.extend()) : rect();
}

QRect Panel::inner() const {
	// Pages filling their width stay inside the card's outline.
	const auto line = _floating ? st::lineWidth : 0;
	return card().marginsRemoved({ line, line, line, line });
}

void Panel::updateGeometry() {
	const auto card = inner();
	const auto width = card.width();
	const auto bar = st::infoTopBarHeight;
	_topBar->setGeometry(card.x(), card.y(), width, bar);
	_topBarShadow->setGeometry(
		card.x(),
		card.y() + bar,
		width,
		Window::Theme::EdgeShadowExtent(
			Window::Theme::EdgeShadowSide::Bottom));
	_topBarShadow->setVisible(_coversChat);
	_topBarShadow->raise();
	_close->setVisible(!_coversChat && !_titleControlsSkip);
	_close->moveToRight(_titleControlsSkip, 0);
	const auto right = _titleControlsSkip
		+ (_close->isHidden() ? 0 : _close->width());
	const auto titleLeft = _back->isHidden()
		? st::infoTopBarTitleLeft
		: _back->width();
	_title->resizeToWidth(std::max(
		std::min(
			_title->textMaxWidth(),
			width - titleLeft - right),
		1));
	_title->moveToLeft(titleLeft, st::infoTopBarTitleTop);
	_back->moveToLeft(0, 0);
	// Clear of the card's round corners at the bottom.
	const auto bottom = _floating ? st::historyComposeDockRadius : 0;
	_scroll->setGeometry(
		card.x(),
		card.y() + bar,
		width,
		std::max(card.height() - bar - bottom, 0));
	if (_content) {
		_content->resizeToWidth(width);
	}
}

void Panel::paintEvent(QPaintEvent *e) {
	const auto media = !_stack.empty() && _stack.back().media;
	const auto &bg = media ? st::windowBg : st::boxDividerBg;
	auto p = QPainter(this);
	if (!_floating) {
		p.fillRect(e->rect(), bg);
		return;
	}
	const auto card = this->card();
	const auto radius = st::historyComposeDockRadius;
	_shadow.paint(p, card, radius);
	Window::Theme::FillRoundedPanel(p, this, card, radius, bg);
	Window::Theme::PaintCardOutline(p, card, radius);
}

} // namespace Info
