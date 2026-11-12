// This file is part of Shingo, a native Signal client.
#include "info/info_profile.h"

#include "base/timer.h"
#include "core/core_service.h"
#include "data/data_session.h"
#include "history/history_chat_actions.h"
#include "contacts/new_group_box.h"
#include "info/info_edit_group_box.h"
#include "info/info_group_link_box.h"
#include "info/info_nickname_box.h"
#include "info/info_peer_list.h"
#include "info/info_safety_box.h"
#include "ui/button_icon.h"
#include "ui/format.h"
#include "ui/layers/generic_box.h"
#include "ui/timer_menu.h"
#include "ui/effects/animation_value.h"
#include "ui/effects/ripple_animation.h"
#include "ui/toast/toast.h"
#include "ui/widgets/box_content_divider.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/checkbox.h"
#include "ui/widgets/labels.h"
#include "ui/mute_menu.h"
#include "ui/pill_button.h"
#include "ui/widgets/menu/menu_add_action_callback.h"
#include "ui/widgets/menu/menu_add_action_callback_factory.h"
#include "ui/widgets/popup_menu.h"
#include "ui/wrap/padding_wrap.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/userpic.h"

#include <QtCore/QDateTime>
#include <QtGui/QClipboard>
#include <QtGui/QCursor>
#include <QtGui/QGuiApplication>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_info.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"

namespace Info {
namespace {

// Confirming blocking or reporting someone waits this long, so that the
// click that opened the box can't also confirm it.
constexpr auto kConfirmDelay = 2;

[[nodiscard]] QString Count(int count, const QString &one, const QString &many) {
	return (count == 1) ? (u"1 "_q + one) : u"%1 %2"_q.arg(count).arg(many);
}

// A box button that counts down before it works.
void AddDelayedButton(
		not_null<Ui::GenericBox*> box,
		const QString &text,
		Fn<void()> callback,
		const style::RoundButton &st) {
	struct State {
		rpl::variable<int> left = kConfirmDelay;
		base::Timer timer;
	};
	const auto state = box->lifetime().make_state<State>();
	const auto button = box->addButton(
		state->left.value() | rpl::map([=](int left) {
			return left ? u"%1 (%2)"_q.arg(text).arg(left) : text;
		}),
		[=] {
			if (!state->left.current()) {
				callback();
			}
		},
		st);
	button->setTextFgOverride(anim::with_alpha(st.textFg->c, 0.5));
	state->timer.setCallback([=] {
		state->left = state->left.current() - 1;
		if (!state->left.current()) {
			state->timer.cancel();
			if (button) {
				button->setTextFgOverride(std::nullopt);
			}
		}
	});
	state->timer.callEach(crl::time(1000));
}

// A short value at the right of a button, like Telegram's settings show.
void AddRightLabel(
		not_null<Ui::SettingsButton*> button,
		const QString &text,
		const style::FlatLabel &st) {
	const auto label = Ui::CreateChild<Ui::FlatLabel>(button.get(), text, st);
	label->setAttribute(Qt::WA_TransparentForMouseEvents);
	label->resizeToWidth(label->textMaxWidth());
	label->show();
	rpl::combine(
		button->sizeValue(),
		label->sizeValue()
	) | rpl::on_next([=](QSize size, QSize labelSize) {
		label->moveToRight(
			st::infoRightLabelSkip,
			(size.height() - labelSize.height()) / 2,
			size.width());
	}, label->lifetime());
}

[[nodiscard]] QString CoverStatus(const Data::Conversation &conversation) {
	if (!conversation.group) {
		return QString();
	} else if (conversation.invited) {
		return u"You were invited"_q;
	} else if (conversation.requesting) {
		return u"Request to join pending"_q;
	} else if (conversation.left) {
		return u"You are not a member"_q;
	}
	return Count(conversation.members, u"member"_q, u"members"_q);
}

// A big rounded button under the profile photo, like Telegram's.
class ActionButton final : public Ui::RippleButton {
public:
	ActionButton(QWidget *parent, const style::icon &icon, const QString &text);

	void setContent(const style::icon &icon, const QString &text);

protected:
	void paintEvent(QPaintEvent *e) override;
	QImage prepareRippleMask() const override;

private:
	const style::icon *_icon = nullptr;
	QString _text;

};

ActionButton::ActionButton(
	QWidget *parent,
	const style::icon &icon,
	const QString &text)
: RippleButton(parent, st::universalRippleAnimation)
, _icon(&icon)
, _text(text) {
}

void ActionButton::setContent(const style::icon &icon, const QString &text) {
	_icon = &icon;
	_text = text;
	update();
}

void ActionButton::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(anim::with_alpha(
			st::boxBg->c,
			1. - st::infoActionButtonBgOpacity));
		p.drawRoundedRect(rect(), st::boxRadius, st::boxRadius);
	}
	paintRipple(p, 0, 0);
	// Icons with more padding of their own are drawn larger.
	_icon->paint(
		p,
		(width() - _icon->width()) / 2,
		(st::infoActionButtonIconTop
			+ (st::infoActionButtonIconSize - _icon->height()) / 2),
		width());
	const auto &font = st::infoActionButtonFont;
	p.setPen(st::windowBoldFg);
	p.setFont(font);
	p.drawText(
		QRect(0, st::infoActionButtonTextTop, width(), font->height),
		font->elided(_text, width()),
		style::al_top);
}

QImage ActionButton::prepareRippleMask() const {
	return Ui::RippleAnimation::RoundRectMask(size(), st::boxRadius);
}

// The photo, name and actions at the top.
class Cover final : public Ui::RpWidget {
public:
	Cover(
		QWidget *parent,
		not_null<Data::Session*> session,
		const QString &id);

	void addButton(not_null<ActionButton*> button);

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;

private:
	void refresh();

	const not_null<Data::Session*> _session;
	const QString _id;
	not_null<Ui::FlatLabel*> _name;
	not_null<Ui::FlatLabel*> _status;
	std::vector<not_null<ActionButton*>> _buttons;
	bool _hasStatus = false;

};

Cover::Cover(
	QWidget *parent,
	not_null<Data::Session*> session,
	const QString &id)
: RpWidget(parent)
, _session(session)
, _id(id)
, _name(Ui::CreateChild<Ui::FlatLabel>(this, QString(), st::infoCoverName))
, _status(Ui::CreateChild<Ui::FlatLabel>(
	this,
	QString(),
	st::infoCoverStatus)) {
	refresh();
	_session->conversationUpdated(
	) | rpl::filter([=](const Data::Conversation &conversation) {
		return (conversation.id == _id);
	}) | rpl::on_next([=] {
		refresh();
	}, lifetime());
}

void Cover::refresh() {
	const auto conversation = _session->conversation(_id);
	_name->setText(_session->name(_id));
	const auto status = conversation
		? CoverStatus(*conversation)
		: QString();
	_hasStatus = !status.isEmpty();
	_status->setText(status);
	resizeToWidth(width());
	update();
}

void Cover::addButton(not_null<ActionButton*> button) {
	_buttons.push_back(button);
	resizeToWidth(width());
}

int Cover::resizeGetHeight(int newWidth) {
	const auto skip = st::infoCoverSideSkip;
	const auto available = std::max(newWidth - 2 * skip, 1);
	_name->resizeToWidth(available);
	_name->moveToLeft(skip, st::infoCoverNameTop, newWidth);
	const auto status = _hasStatus;
	_status->setVisible(status);
	_status->resizeToWidth(available);
	_status->moveToLeft(skip, st::infoCoverStatusTop, newWidth);

	const auto &padding = st::infoActionButtonsPadding;
	auto top = status
		? (st::infoCoverStatusTop + st::infoCoverStatusHeight)
		: (st::infoCoverNameTop + _name->height());
	if (_buttons.empty()) {
		return top + padding.bottom();
	}
	top += padding.top();
	const auto count = int(ranges::count_if(_buttons, [](const auto &button) {
		return !button->isHidden();
	}));
	const auto between = st::infoActionButtonsSkip;
	const auto width = (newWidth
		- padding.left()
		- padding.right()
		- (count - 1) * between) / std::max(count, 1);
	auto left = padding.left();
	for (const auto &button : _buttons) {
		if (button->isHidden()) {
			continue;
		}
		button->setGeometry(left, top, width, st::infoActionButtonHeight);
		left += width + between;
	}
	return top + st::infoActionButtonHeight + padding.bottom();
}

void Cover::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	p.fillRect(e->rect(), st::boxDividerBg);
	const auto size = st::infoCoverPhotoSize;
	const auto rect = QRect(
		(width() - size) / 2,
		st::infoCoverPhotoTop,
		size,
		size);
	if (_session->isSelf(_id)) {
		Ui::PaintNotesUserpic(p, rect);
	} else {
		Ui::PaintUserpic(
			p,
			rect,
			_session->userpic(_id, size),
			_id,
			_session->name(_id));
	}
}

// A button in one of the cards, highlighted as a pill inside it.
[[nodiscard]] object_ptr<Ui::PillButton> CardButton(
		not_null<QWidget*> parent,
		const QString &text,
		const style::SettingsButton &st) {
	return object_ptr<Ui::PillButton>(
		parent,
		rpl::single(text),
		st,
		st::infoCardRowMargin,
		st::infoCardRowRadius);
}

// A value with what it is under it, like "+1 555 0100" over "Mobile".
class LabeledRow final : public Ui::RippleButton {
public:
	LabeledRow(QWidget *parent, const QString &text, const QString &label);

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	QImage prepareRippleMask() const override;

private:
	not_null<Ui::FlatLabel*> _text;
	not_null<Ui::FlatLabel*> _label;

};

LabeledRow::LabeledRow(
	QWidget *parent,
	const QString &text,
	const QString &label)
: RippleButton(parent, st::defaultRippleAnimation)
, _text(Ui::CreateChild<Ui::FlatLabel>(this, text, st::infoLabeledText))
, _label(Ui::CreateChild<Ui::FlatLabel>(this, label, st::infoLabeledLabel)) {
	_text->setAttribute(Qt::WA_TransparentForMouseEvents);
	_label->setAttribute(Qt::WA_TransparentForMouseEvents);
}

int LabeledRow::resizeGetHeight(int newWidth) {
	const auto &padding = st::infoLabeledPadding;
	const auto available = std::max(
		newWidth - padding.left() - padding.right(),
		1);
	_text->resizeToWidth(std::min(_text->textMaxWidth(), available));
	_text->moveToLeft(padding.left(), padding.top(), newWidth);
	const auto labelTop = padding.top()
		+ _text->height()
		+ st::infoLabeledLabelSkip;
	_label->resizeToWidth(std::min(_label->textMaxWidth(), available));
	_label->moveToLeft(padding.left(), labelTop, newWidth);
	return labelTop + _label->height() + padding.bottom();
}

void LabeledRow::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	if (isOver() || isDown()) {
		Ui::PaintPill(
			p,
			rect(),
			st::infoCardRowMargin,
			st::infoCardRowRadius,
			st::windowBgOver);
	}
	paintRipple(p, 0, 0);
}

QImage LabeledRow::prepareRippleMask() const {
	return Ui::PillRippleMask(
		size(),
		st::infoCardRowMargin,
		st::infoCardRowRadius);
}

// The members of a group, each opening their profile.
// "4 MEMBERS" with Telegram's members icon, or "1 INVITED" without.
[[nodiscard]] object_ptr<Ui::RpWidget> MembersHeader(
		not_null<QWidget*> parent,
		const QString &text,
		bool icon) {
	auto result = object_ptr<Ui::RpWidget>(parent);
	const auto raw = result.data();
	raw->resize(raw->width(), st::infoMembersHeaderHeight);
	raw->paintRequest(
	) | rpl::on_next([=] {
		auto p = Painter(raw);
		if (icon) {
			st::infoMembersIcon.paint(
				p,
				st::infoMembersIconPosition,
				raw->width());
		}
		p.setFont(st::semiboldFont);
		p.setPen(st::windowBoldFg);
		p.drawTextLeft(
			st::infoMembersHeaderTextLeft,
			st::infoMembersHeaderTextTop,
			raw->width(),
			text);
	}, raw->lifetime());
	return result;
}

// A question with one button to go on and Cancel.
void Confirm(
		const Fn<void(object_ptr<Ui::BoxContent>)> &showBox,
		const QString &text,
		const QString &button,
		bool attention,
		Fn<void()> confirmed) {
	showBox(Box([=](not_null<Ui::GenericBox*> box) {
		box->addRow(
			object_ptr<Ui::FlatLabel>(box, text, st::boxLabel),
			st::boxPadding);
		box->addButton(rpl::single(button), [=] {
			confirmed();
			box->closeBox();
		}, attention ? st::attentionBoxButton : st::defaultBoxButton);
		box->addButton(rpl::single(u"Cancel"_q), [=] {
			box->closeBox();
		});
	}));
}

} // namespace

ProfileWidget::ProfileWidget(
	QWidget *parent,
	not_null<Data::Session*> session,
	const QString &conversationId,
	bool chatOpen,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox)
: VerticalLayout(parent)
, _session(session)
, _id(conversationId)
, _showBox(std::move(showBox))
, _sections(add(object_ptr<Ui::VerticalLayout>(this))) {
	paintRequest(
	) | rpl::on_next([=](QRect clip) {
		QPainter(this).fillRect(clip, st::boxDividerBg);
	}, lifetime());
	setupCover(chatOpen);

	const auto service = _session->service();
	service->infoLoaded(
	) | rpl::filter([=](const Data::ConversationInfo &info) {
		return (info.conversationId == _id) && (info != _info);
	}) | rpl::on_next([=](Data::ConversationInfo &&info) {
		_info = std::move(info);
		refresh();
	}, lifetime());

	const auto reload = [=] {
		service->loadInfo(_id);
	};
	_session->conversationUpdated(
	) | rpl::filter([=](const Data::Conversation &conversation) {
		return (conversation.id == _id);
	}) | rpl::on_next([=](const Data::Conversation &conversation) {
		if (_timer != conversation.expireTimer
			|| _verified != conversation.verified
			|| _blocked != conversation.blocked) {
			_timer = conversation.expireTimer;
			_verified = conversation.verified;
			_blocked = conversation.blocked;
			refresh();
		}
		reload();
	}, lifetime());
	rpl::merge(
		service->messageAdded(),
		service->messageUpdated()
	) | rpl::filter([=](const Data::Message &message) {
		return (message.conversationId == _id);
	}) | rpl::on_next(reload, lifetime());
	service->messageRemoved(
	) | rpl::filter([=](const Data::MessageRemoved &removed) {
		return (removed.conversationId == _id);
	}) | rpl::on_next(reload, lifetime());

	_info.conversationId = _id;
	if (const auto conversation = _session->conversation(_id)) {
		_timer = conversation->expireTimer;
		_verified = conversation->verified;
		_blocked = conversation->blocked;
	}
	refresh();
	reload();
}

ProfileWidget::~ProfileWidget() = default;

rpl::producer<Data::MediaKind> ProfileWidget::mediaRequests() const {
	return _mediaRequests.events();
}

rpl::producer<QString> ProfileWidget::memberRequests() const {
	return _memberRequests.events();
}

rpl::producer<QString> ProfileWidget::chatRequests() const {
	return _chatRequests.events();
}

rpl::producer<> ProfileWidget::commonGroupsRequests() const {
	return _commonGroupsRequests.events();
}

rpl::producer<> ProfileWidget::colorRequests() const {
	return _colorRequests.events();
}

void ProfileWidget::setupCover(bool chatOpen) {
	const auto cover = insert(0, object_ptr<Cover>(this, _session, _id));
	if (!chatOpen) {
		const auto message = Ui::CreateChild<ActionButton>(
			cover,
			st::infoActionMessage,
			u"Message"_q);
		message->setClickedCallback([=] {
			_chatRequests.fire_copy(_id);
		});
		cover->addButton(message);
	}
	const auto mute = Ui::CreateChild<ActionButton>(
		cover,
		st::infoActionMute,
		u"Mute"_q);
	const auto refreshMute = [=] {
		const auto conversation = _session->conversation(_id);
		const auto muted = conversation && conversation->muted;
		mute->setContent(
			muted ? st::infoActionUnmute : st::infoActionMute,
			muted ? u"Unmute"_q : u"Mute"_q);
	};
	refreshMute();
	_session->conversationUpdated(
	) | rpl::filter([=](const Data::Conversation &conversation) {
		return (conversation.id == _id);
	}) | rpl::on_next(refreshMute, mute->lifetime());
	mute->setClickedCallback([=] {
		const auto conversation = _session->conversation(_id);
		if (conversation && conversation->muted) {
			_session->service()->setMutedUntil(_id, 0);
		} else {
			showMuteMenu();
		}
	});
	cover->addButton(mute);

	// Signal's chat color, next to the notifications like Telegram's
	// buttons; only for the chat that's open, whose colors it shows.
	if (chatOpen) {
		const auto color = Ui::CreateChild<ActionButton>(
			cover,
			st::infoActionColor,
			u"Color"_q);
		color->setClickedCallback([=] {
			_colorRequests.fire({});
		});
		cover->addButton(color);
	}

	// Signal's nickname, where Telegram has Gift.
	const auto conversation = _session->conversation(_id);
	if (conversation && !conversation->group && !_session->isSelf(_id)) {
		const auto nickname = Ui::CreateChild<ActionButton>(
			cover,
			st::infoActionNickname,
			u"Nickname"_q);
		nickname->setClickedCallback([=] {
			_showBox(Box(
				NicknameBox,
				_session->service(),
				_info,
				_showBox));
		});
		cover->addButton(nickname);
	}

	// Telegram's Manage and Leave, as Signal has Edit group and Leave group.
	if (conversation && conversation->group) {
		const auto manage = Ui::CreateChild<ActionButton>(
			cover,
			st::infoActionManage,
			u"Edit"_q);
		manage->setClickedCallback([=] {
			_showBox(Box(EditGroupBox, _session, _id, _info.description));
		});
		cover->addButton(manage);
		const auto leave = Ui::CreateChild<ActionButton>(
			cover,
			st::infoActionLeave,
			u"Leave"_q);
		leave->setClickedCallback([=] {
			History::ConfirmLeaveGroup(_session, _id, _showBox);
		});
		cover->addButton(leave);
		const auto refreshGroup = [=] {
			const auto conversation = _session->conversation(_id);
			manage->setVisible(conversation && conversation->canEdit);
			leave->setVisible(conversation
				&& (!conversation->left || conversation->invited));
			cover->resizeToWidth(cover->width());
		};
		refreshGroup();
		_session->conversationUpdated(
		) | rpl::filter([=](const Data::Conversation &conversation) {
			return (conversation.id == _id);
		}) | rpl::on_next(refreshGroup, cover->lifetime());
	}
}

void ProfileWidget::showMuteMenu() {
	_menu = base::make_unique_q<Ui::PopupMenu>(this);
	const auto service = _session->service();
	const auto id = _id;
	Ui::FillMuteMenu(_menu.get(), [=](uint64 until) {
		service->setMutedUntil(id, until);
	});
	_menu->popup(QCursor::pos());
}

void ProfileWidget::refresh() {
	_sections->clear();
	addDetails();
	addMedia();
	addMembers();
	addActions();
}

not_null<Ui::VerticalLayout*> ProfileWidget::addCard() {
	const auto card = _sections->add(
		object_ptr<Ui::VerticalLayout>(_sections),
		st::infoCardMargin);
	card->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(card);
		auto hq = PainterHighQualityEnabler(p);
		const auto radius = st::infoCardRadius;
		p.setPen(Qt::NoPen);
		p.setBrush(st::windowBg);
		p.drawRoundedRect(card->rect(), radius, radius);
	}, card->lifetime());
	// Rows stay clear of the round corners, also when highlighted.
	card->add(object_ptr<Ui::FixedHeightWidget>(card, st::infoCardPadding));
	return card;
}

void ProfileWidget::finishCard(not_null<Ui::VerticalLayout*> card) {
	card->add(object_ptr<Ui::FixedHeightWidget>(card, st::infoCardPadding));
}

void ProfileWidget::addDetails() {
	struct Row {
		QString text;
		QString label;
		Fn<void()> clicked;
	};
	const auto copy = [=](const QString &text) {
		return [=] {
			QGuiApplication::clipboard()->setText(text);
			Ui::Toast::Show(window(), u"Copied to clipboard"_q);
		};
	};
	const auto conversation = _session->conversation(_id);
	auto rows = std::vector<Row>();
	if (conversation && conversation->group) {
		if (!_info.description.isEmpty()) {
			rows.push_back({
				_info.description,
				u"Description"_q,
				copy(_info.description),
			});
		}
		if (conversation->admin) {
			const auto session = _session;
			const auto id = _id;
			const auto showBox = _showBox;
			auto admins = QStringList();
			if (conversation->editAdminsOnly) {
				admins.push_back(u"edit"_q);
			}
			if (conversation->addAdminsOnly) {
				admins.push_back(u"add members"_q);
			}
			if (conversation->announcementsOnly) {
				admins.push_back(u"send"_q);
			}
			rows.push_back({
				(admins.empty()
					? u"All members can edit, add members and send"_q
					: u"Only admins can "_q + admins.join(u", "_q)),
				u"Permissions"_q,
				[=] { showBox(Box(GroupPermissionsBox, session, id)); },
			});
		}
		// Signal-Desktop's "Group link", for admins to manage and members
		// to share.
		if (conversation->admin || !_info.link.isEmpty()) {
			const auto session = _session;
			const auto id = _id;
			const auto showBox = _showBox;
			rows.push_back({
				(_info.link.isEmpty()
					? u"Off"_q
					: _info.linkApproval
					? u"On, admins approve new members"_q
					: u"On"_q),
				u"Group link"_q,
				[=] { showBox(Box(GroupLinkBox, session, id, _info)); },
			});
		}
	} else {
		const auto phone = _session->isSelf(_id)
			? _session->service()->account().number
			: conversation
			? conversation->phone
			: QString();
		if (!phone.isEmpty()) {
			rows.push_back({ phone, u"Mobile"_q, copy(phone) });
		}
		if (!_info.about.isEmpty()) {
			rows.push_back({ _info.about, u"About"_q, copy(_info.about) });
		}
		if (!_info.note.isEmpty()) {
			rows.push_back({ _info.note, u"Note"_q, copy(_info.note) });
		}
	}
	if (conversation && !conversation->left) {
		rows.push_back({
			(conversation->expireTimer
				? Ui::FormatDuration(conversation->expireTimer)
				: u"Off"_q),
			u"Disappearing messages"_q,
			[=] { showTimerMenu(); },
		});
	}
	if (rows.empty()) {
		return;
	}
	const auto card = addCard();
	for (const auto &row : rows) {
		const auto button = card->add(object_ptr<LabeledRow>(
			card,
			row.text,
			row.label));
		button->setClickedCallback(row.clicked);
	}
	finishCard(card);
}

void ProfileWidget::showTimerMenu() {
	const auto conversation = _session->conversation(_id);
	if (!conversation) {
		return;
	} else if (conversation->group && !conversation->canEdit) {
		Ui::Toast::Show(
			window(),
			u"Only admins can change the timer of this group."_q);
		return;
	}
	_menu = base::make_unique_q<Ui::PopupMenu>(this);
	const auto service = _session->service();
	const auto id = _id;
	Ui::FillTimerMenu(_menu.get(), conversation->expireTimer, [=](int seconds) {
		service->setTimer(id, seconds);
	});
	_menu->popup(QCursor::pos());
}

void ProfileWidget::addMedia() {
	const auto rows = std::array{
		std::tuple(
			_info.photos,
			Count(_info.photos, u"photo"_q, u"photos"_q),
			&st::infoIconMediaPhoto,
			Data::MediaKind::Photos),
		std::tuple(
			_info.videos,
			Count(_info.videos, u"video"_q, u"videos"_q),
			&st::infoIconMediaVideo,
			Data::MediaKind::Videos),
		std::tuple(
			_info.files,
			Count(_info.files, u"file"_q, u"files"_q),
			&st::infoIconMediaFile,
			Data::MediaKind::Files),
		std::tuple(
			_info.voice,
			Count(_info.voice, u"voice message"_q, u"voice messages"_q),
			&st::infoIconMediaVoice,
			Data::MediaKind::Voice),
	};
	const auto common = int(_info.commonGroups.size());
	if (!common && ranges::none_of(rows, [](const auto &row) {
		return std::get<0>(row) > 0;
	})) {
		return;
	}
	const auto card = addCard();
	for (const auto &[count, text, icon, kind] : rows) {
		if (!count) {
			continue;
		}
		const auto button = card->add(
			CardButton(card, text, st::infoMediaButton));
		Ui::AddButtonIcon(button, *icon);
		button->setClickedCallback([=, kind = kind] {
			_mediaRequests.fire_copy(kind);
		});
	}
	if (common) {
		const auto button = card->add(CardButton(
			card,
			((common == 1)
				? u"1 group in common"_q
				: u"%1 groups in common"_q.arg(common)),
			st::infoMediaButton));
		Ui::AddButtonIcon(button, st::infoIconCommonGroups);
		button->setClickedCallback([=] {
			_commonGroupsRequests.fire({});
		});
	}
	finishCard(card);
}

void ProfileWidget::addMembers() {
	const auto conversation = _session->conversation(_id);
	if (!conversation || !conversation->group || _info.members.empty()) {
		return;
	}
	auto members = _info.members;
	const auto session = _session;
	ranges::sort(members, [&](
			const Data::GroupMember &a,
			const Data::GroupMember &b) {
		const auto aSelf = session->isSelf(a.id);
		const auto bSelf = session->isSelf(b.id);
		if (aSelf != bSelf) {
			return aSelf;
		} else if (a.admin != b.admin) {
			return a.admin;
		}
		return session->name(a.id).compare(
			session->name(b.id),
			Qt::CaseInsensitive) < 0;
	});
	const auto card = addCard();
	card->add(MembersHeader(
		card,
		Count(int(members.size()), u"MEMBER"_q, u"MEMBERS"_q),
		true));
	if (conversation->canAddMembers) {
		const auto add = card->add(CardButton(
			card,
			u"Add members"_q,
			st::infoAddMembersButton));
		Ui::AddButtonIcon(add, st::infoIconAddMembers);
		add->setClickedCallback([=] {
			auto inside = std::vector<QString>();
			for (const auto &member : _info.members) {
				inside.push_back(member.id);
			}
			for (const auto &invited : _info.invited) {
				inside.push_back(invited.id);
			}
			_showBox(Box(
				Contacts::AddMembersBox,
				_session,
				_id,
				std::move(inside)));
		});
	}
	const auto list = card->add(object_ptr<PeerList>(
		card,
		_session,
		std::move(members)));
	list->clicks(
	) | rpl::start_to_stream(_memberRequests, list->lifetime());
	list->menuRequests(
	) | rpl::on_next([=](const PeerList::MenuRequest &request) {
		showMemberMenu(request.id, request.globalPosition);
	}, list->lifetime());

	// Signal-Desktop's invites under "Requests & Invites".
	if (!_info.invited.empty()) {
		card->add(MembersHeader(
			card,
			u"%1 INVITED"_q.arg(_info.invited.size()),
			false));
		auto rows = std::vector<Data::GroupMember>();
		for (const auto &invited : _info.invited) {
			rows.push_back({ .id = invited.id });
		}
		const auto invited = card->add(object_ptr<PeerList>(
			card,
			_session,
			std::move(rows)));
		const auto session = _session;
		const auto all = _info.invited;
		invited->setStatus([=](const QString &id) {
			const auto i = ranges::find(all, id, &Data::GroupInvited::id);
			if (i == end(all) || i->addedBy.isEmpty()) {
				return u"Invited"_q;
			}
			return session->isSelf(i->addedBy)
				? u"Invited by you"_q
				: u"Invited by %1"_q.arg(session->name(i->addedBy));
		});
		invited->clicks(
		) | rpl::start_to_stream(_memberRequests, invited->lifetime());
		invited->menuRequests(
		) | rpl::on_next([=](const PeerList::MenuRequest &request) {
			showInvitedMenu(request.id, request.globalPosition);
		}, invited->lifetime());
	}

	// People asking to join through the group link, for admins to answer.
	if (!_info.requests.empty()) {
		card->add(MembersHeader(
			card,
			Count(int(_info.requests.size()), u"REQUEST"_q, u"REQUESTS"_q),
			false));
		auto rows = std::vector<Data::GroupMember>();
		for (const auto &request : _info.requests) {
			rows.push_back({ .id = request });
		}
		const auto requests = card->add(object_ptr<PeerList>(
			card,
			_session,
			std::move(rows)));
		requests->setStatus([](const QString &) {
			return u"Requested to join"_q;
		});
		requests->clicks(
		) | rpl::start_to_stream(_memberRequests, requests->lifetime());
		requests->menuRequests(
		) | rpl::on_next([=](const PeerList::MenuRequest &request) {
			showRequestMenu(request.id, request.globalPosition);
		}, requests->lifetime());
	}
	finishCard(card);
}

// Signal-Desktop's PendingRequests: approving or denying.
void ProfileWidget::showRequestMenu(const QString &member, QPoint position) {
	const auto conversation = _session->conversation(_id);
	if (!conversation || !conversation->admin) {
		return;
	}
	const auto name = _session->name(member);
	const auto service = _session->service();
	const auto id = _id;
	const auto showBox = _showBox;
	const auto link = !_info.link.isEmpty();
	_menu = base::make_unique_q<Ui::PopupMenu>(this, st::popupMenuWithIcons);
	const auto addAction = Ui::Menu::CreateAddActionCallback(_menu.get());
	addAction(u"Approve Request"_q, [=] {
		Confirm(
			showBox,
			u"Approve request from \"%1\"?"_q.arg(name),
			u"Approve Request"_q,
			false,
			[=] { service->answerJoinRequest(id, member, true); });
	}, &st::infoMenuIconAdmin);
	addAction({
		.text = u"Deny Request"_q,
		.handler = [=] {
			Confirm(
				showBox,
				(link
					? u"Deny request from \"%1\"? They will not be able to "
						"request to join via the group link again."_q
					: u"Deny request from \"%1\"?"_q).arg(name),
				u"Deny Request"_q,
				true,
				[=] { service->answerJoinRequest(id, member, false); });
		},
		.icon = &st::infoMenuIconRemove,
		.isAttention = true,
	});
	_menu->popup(position);
}

// Signal-Desktop's ContactModal for admins: roles and removing.
void ProfileWidget::showMemberMenu(const QString &member, QPoint position) {
	const auto conversation = _session->conversation(_id);
	if (!conversation || !conversation->admin) {
		return;
	}
	const auto i = ranges::find(_info.members, member, &Data::GroupMember::id);
	if (i == end(_info.members)) {
		return;
	}
	const auto admin = i->admin;
	const auto name = _session->name(member);
	const auto service = _session->service();
	const auto id = _id;
	const auto showBox = _showBox;
	_menu = base::make_unique_q<Ui::PopupMenu>(this, st::popupMenuWithIcons);
	const auto addAction = Ui::Menu::CreateAddActionCallback(_menu.get());
	addAction(admin ? u"Remove as admin"_q : u"Make admin"_q, [=] {
		Confirm(
			showBox,
			(admin
				? u"Remove %1 as group admin?"_q.arg(name)
				: u"%1 will be able to edit this group and its members."_q
					.arg(name)),
			admin ? u"Remove as admin"_q : u"Make admin"_q,
			false,
			[=] { service->setGroupAdmin(id, member, !admin); });
	}, &st::infoMenuIconAdmin);
	addAction({
		.text = u"Remove from group"_q,
		.handler = [=] {
			Confirm(
				showBox,
				u"Remove \"%1\" from the group?"_q.arg(name),
				u"Remove from group"_q,
				true,
				[=] { service->removeGroupMember(id, member); });
		},
		.icon = &st::infoMenuIconRemove,
		.isAttention = true,
	});
	_menu->popup(position);
}

void ProfileWidget::showInvitedMenu(const QString &invited, QPoint position) {
	const auto conversation = _session->conversation(_id);
	if (!conversation || !conversation->admin) {
		return;
	}
	const auto name = _session->name(invited);
	const auto service = _session->service();
	const auto id = _id;
	const auto showBox = _showBox;
	_menu = base::make_unique_q<Ui::PopupMenu>(this, st::popupMenuWithIcons);
	Ui::Menu::CreateAddActionCallback(_menu.get())({
		.text = u"Revoke group invite"_q,
		.handler = [=] {
			Confirm(
				showBox,
				u"Revoke group invite for \"%1\"?"_q.arg(name),
				u"Revoke"_q,
				true,
				[=] { service->removeGroupMember(id, invited); });
		},
		.icon = &st::infoMenuIconRemove,
		.isAttention = true,
	});
	_menu->popup(position);
}

// Signal's chat actions, where Telegram has "Block user".
void ProfileWidget::addActions() {
	const auto conversation = _session->conversation(_id);
	if (!conversation || _session->isSelf(_id)) {
		return;
	} else if (conversation->group) {
		addGroupActions();
		return;
	}
	const auto card = addCard();
	const auto add = [&](
			const QString &text,
			const style::icon &icon,
			Fn<void()> callback,
			const style::SettingsButton &st = st::infoAttentionButton) {
		const auto button = card->add(CardButton(card, text, st));
		Ui::AddButtonIcon(button, icon);
		button->setClickedCallback(std::move(callback));
		return button;
	};
	const auto session = _session;
	const auto id = _id;
	const auto safety = add(u"View safety number"_q, st::infoIconSafety, [=] {
		_showBox(Box(SafetyNumberBox, session, id));
	}, st::infoMediaButton);
	if (conversation->verified != Data::VerifiedState::Default) {
		const auto verified = (conversation->verified
			== Data::VerifiedState::Verified);
		AddRightLabel(
			safety,
			verified ? u"Verified"_q : u"Changed"_q,
			verified ? st::infoVerifiedLabel : st::infoChangedLabel);
	}
	const auto blocked = conversation->blocked;
	add(
		blocked ? u"Unblock"_q : u"Block"_q,
		st::infoIconBlock,
		[=] { confirmBlock(!blocked); });
	add(u"Report spam"_q, st::infoIconReport, [=] { confirmReportSpam(); });
	finishCard(card);
}

void ProfileWidget::addGroupActions() {
	const auto conversation = _session->conversation(_id);
	const auto card = addCard();
	const auto blocked = conversation->blocked;
	const auto button = card->add(CardButton(
		card,
		blocked ? u"Unblock group"_q : u"Block group"_q,
		st::infoAttentionButton));
	Ui::AddButtonIcon(button, st::infoIconBlock);
	const auto session = _session;
	const auto id = _id;
	const auto showBox = _showBox;
	button->setClickedCallback([=] {
		History::ConfirmBlockGroup(session, id, !blocked, showBox);
	});
	finishCard(card);
}

// Signal-Desktop's ConversationDetailsActions confirmations.
void ProfileWidget::confirmBlock(bool blocked) {
	const auto service = _session->service();
	const auto id = _id;
	const auto name = _session->name(_id);
	_showBox(Box([=](not_null<Ui::GenericBox*> box) {
		box->setTitle(rpl::single(blocked
			? u"Block %1?"_q.arg(name)
			: u"Unblock %1?"_q.arg(name)));
		box->addRow(object_ptr<Ui::FlatLabel>(
			box,
			rpl::single(blocked
				? u"Blocked people won't be able to call you or send you "
					"messages."_q
				: u"You will be able to message and call each other."_q),
			st::boxLabel));
		AddDelayedButton(box, blocked ? u"Block"_q : u"Unblock"_q, [=] {
			service->setBlocked(id, blocked);
			box->closeBox();
		}, blocked ? st::attentionBoxButton : st::defaultBoxButton);
		box->addButton(rpl::single(u"Cancel"_q), [=] {
			box->closeBox();
		});
	}));
}

void ProfileWidget::confirmReportSpam() {
	const auto service = _session->service();
	const auto id = _id;
	const auto blocked = _blocked;
	const auto name = _session->name(_id);
	const auto weak = QPointer<QWidget>(window());
	const auto report = [=](bool block) {
		service->reportSpam(id, block);
		if (weak) {
			Ui::Toast::Show(weak, block
				? u"Reported as spam and blocked."_q
				: u"Reported as spam."_q);
		}
	};
	_showBox(Box([=](not_null<Ui::GenericBox*> box) {
		box->setTitle(rpl::single(u"Report as spam?"_q));
		box->addRow(object_ptr<Ui::FlatLabel>(
			box,
			rpl::single(u"Signal will be notified that this person may be "
				"sending spam. Signal can't see the content of any chats."_q),
			st::boxLabel));
		// Signal's "Report and block", as Telegram asks such things.
		const auto block = blocked
			? nullptr
			: box->addRow(
				object_ptr<Ui::Checkbox>(
					box,
					u"Also block %1"_q.arg(name),
					false,
					st::defaultBoxCheckbox),
				st::infoReportCheckboxPadding);
		AddDelayedButton(box, u"Report spam"_q, [=] {
			const auto andBlock = block && block->checked();
			box->closeBox();
			report(andBlock);
		}, st::attentionBoxButton);
		box->addButton(rpl::single(u"Cancel"_q), [=] {
			box->closeBox();
		});
	}));
}

} // namespace Info
