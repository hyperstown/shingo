// This file is part of Shingo, a native Signal client.
#include "info/info_profile.h"

#include "base/timer.h"
#include "core/core_service.h"
#include "data/data_session.h"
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
	_icon->paint(
		p,
		(width() - st::infoActionButtonIconSize) / 2,
		st::infoActionButtonIconTop,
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
	const auto count = int(_buttons.size());
	const auto between = st::infoActionButtonsSkip;
	const auto width = (newWidth
		- padding.left()
		- padding.right()
		- (count - 1) * between) / count;
	auto left = padding.left();
	for (const auto &button : _buttons) {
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

// A value with what it is under it, like "+1 555 0100" over "Mobile".
class LabeledRow final : public Ui::RippleButton {
public:
	LabeledRow(QWidget *parent, const QString &text, const QString &label);

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;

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
		p.fillRect(e->rect(), st::windowBgOver);
	}
	paintRipple(p, 0, 0);
}

// The members of a group, each opening their profile.
class MembersList final : public Ui::RpWidget {
public:
	MembersList(
		QWidget *parent,
		not_null<Data::Session*> session,
		std::vector<Data::GroupMember> members);

	[[nodiscard]] rpl::producer<QString> clicks() const;

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	[[nodiscard]] int indexAt(QPoint position) const;
	void select(int index);

	const not_null<Data::Session*> _session;
	const std::vector<Data::GroupMember> _members;
	int _selected = -1;
	int _pressed = -1;
	rpl::event_stream<QString> _clicks;

};

MembersList::MembersList(
	QWidget *parent,
	not_null<Data::Session*> session,
	std::vector<Data::GroupMember> members)
: RpWidget(parent)
, _session(session)
, _members(std::move(members)) {
	setMouseTracking(true);
	_session->conversationsChanged(
	) | rpl::on_next([=] {
		update();
	}, lifetime());
}

rpl::producer<QString> MembersList::clicks() const {
	return _clicks.events();
}

int MembersList::resizeGetHeight(int newWidth) {
	return int(_members.size()) * st::infoMemberHeight;
}

void MembersList::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	const auto height = st::infoMemberHeight;
	const auto from = std::max(e->rect().top() / height, 0);
	const auto till = std::min(
		e->rect().bottom() / height + 1,
		int(_members.size()));
	for (auto i = from; i < till; ++i) {
		const auto &member = _members[i];
		const auto top = i * height;
		const auto self = _session->isSelf(member.id);
		if (i == _selected && !self) {
			p.fillRect(0, top, width(), height, st::windowBgOver);
		}
		const auto name = self
			? u"You"_q
			: _session->name(member.id);
		const auto size = st::infoMemberPhotoSize;
		Ui::PaintUserpic(
			p,
			QRect(st::infoMemberPhotoPosition + QPoint(0, top), QSize(size, size)),
			_session->userpic(member.id, size),
			member.id,
			self ? _session->service()->selfProfile().name : name);

		const auto left = st::infoMemberNamePosition.x();
		auto available = width() - left - st::infoMemberRight;
		p.setFont(st::normalFont);
		p.setPen(st::windowSubTextFg);
		if (member.admin) {
			const auto label = u"admin"_q;
			p.drawTextRight(
				st::infoMemberRight,
				top + (height - st::normalFont->height) / 2,
				width(),
				label);
			available -= st::normalFont->width(label) + st::normalFont->spacew;
		}
		const auto conversation = _session->conversation(member.id);
		const auto status = (conversation
			&& !conversation->phone.isEmpty()
			&& conversation->phone != name)
			? conversation->phone
			: QString();
		p.drawTextLeft(
			left,
			top + st::infoMemberStatusPosition.y(),
			width(),
			st::normalFont->elided(status, available));
		const auto nameTop = status.isEmpty()
			? (height - st::semiboldFont->height) / 2
			: st::infoMemberNamePosition.y();
		p.setFont(st::semiboldFont);
		p.setPen(st::windowBoldFg);
		p.drawTextLeft(
			left,
			top + nameTop,
			width(),
			st::semiboldFont->elided(name, std::max(available, 0)));
	}
}

int MembersList::indexAt(QPoint position) const {
	const auto index = position.y() / st::infoMemberHeight;
	return (position.y() >= 0 && index < int(_members.size()))
		? index
		: -1;
}

void MembersList::select(int index) {
	if (_selected == index) {
		return;
	}
	_selected = index;
	const auto clickable = (index >= 0)
		&& !_session->isSelf(_members[index].id);
	setCursor(clickable ? style::cur_pointer : style::cur_default);
	update();
}

void MembersList::mouseMoveEvent(QMouseEvent *e) {
	select(indexAt(e->pos()));
}

void MembersList::mousePressEvent(QMouseEvent *e) {
	_pressed = (e->button() == Qt::LeftButton) ? indexAt(e->pos()) : -1;
}

void MembersList::mouseReleaseEvent(QMouseEvent *e) {
	const auto pressed = std::exchange(_pressed, -1);
	if (pressed >= 0
		&& pressed == indexAt(e->pos())
		&& !_session->isSelf(_members[pressed].id)) {
		_clicks.fire_copy(_members[pressed].id);
	}
}

void MembersList::leaveEventHook(QEvent *e) {
	select(-1);
}

[[nodiscard]] object_ptr<Ui::RpWidget> MembersHeader(
		not_null<QWidget*> parent,
		int count) {
	auto result = object_ptr<Ui::RpWidget>(parent);
	const auto raw = result.data();
	raw->resize(raw->width(), st::infoMembersHeaderHeight);
	const auto text = Count(count, u"MEMBER"_q, u"MEMBERS"_q);
	raw->paintRequest(
	) | rpl::on_next([=] {
		auto p = Painter(raw);
		st::infoMembersIcon.paint(
			p,
			st::infoMembersIconPosition,
			raw->width());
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
	if (_sections->count() > 0) {
		_sections->add(object_ptr<Ui::FixedHeightWidget>(
			_sections,
			st::infoSectionSkip));
	}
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
	_sections->add(object_ptr<Ui::FixedHeightWidget>(
		_sections,
		st::infoSectionSkip));
	for (const auto &row : rows) {
		const auto button = _sections->add(object_ptr<LabeledRow>(
			_sections,
			row.text,
			row.label));
		button->setClickedCallback(row.clicked);
	}
}

void ProfileWidget::showTimerMenu() {
	const auto conversation = _session->conversation(_id);
	if (!conversation) {
		return;
	} else if (conversation->group) {
		// Groups change their timer on the group servers.
		Ui::Toast::Show(
			window(),
			u"Change the group's timer on your phone."_q);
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
	if (ranges::none_of(rows, [](const auto &row) {
		return std::get<0>(row) > 0;
	})) {
		return;
	}
	if (_sections->count() > 0) {
		_sections->add(object_ptr<Ui::FixedHeightWidget>(
			_sections,
			st::infoSectionSkip));
		_sections->add(object_ptr<Ui::BoxContentDivider>(_sections));
	}
	_sections->add(object_ptr<Ui::FixedHeightWidget>(
		_sections,
		st::infoSectionSkip));
	for (const auto &[count, text, icon, kind] : rows) {
		if (!count) {
			continue;
		}
		const auto button = _sections->add(object_ptr<Ui::SettingsButton>(
			_sections,
			rpl::single(text),
			st::infoMediaButton));
		Ui::AddButtonIcon(button, *icon);
		button->setClickedCallback([=, kind = kind] {
			_mediaRequests.fire_copy(kind);
		});
	}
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
	if (_sections->count() > 0) {
		_sections->add(object_ptr<Ui::FixedHeightWidget>(
			_sections,
			st::infoSectionSkip));
	}
	_sections->add(object_ptr<Ui::BoxContentDivider>(_sections));
	_sections->add(MembersHeader(_sections, int(members.size())));
	const auto list = _sections->add(object_ptr<MembersList>(
		_sections,
		_session,
		std::move(members)));
	list->clicks(
	) | rpl::start_to_stream(_memberRequests, list->lifetime());
}

// Signal's chat actions, where Telegram has "Block user".
void ProfileWidget::addActions() {
	const auto conversation = _session->conversation(_id);
	if (!conversation || conversation->group || _session->isSelf(_id)) {
		return;
	}
	if (_sections->count() > 0) {
		_sections->add(object_ptr<Ui::FixedHeightWidget>(
			_sections,
			st::infoSectionSkip));
	}
	_sections->add(object_ptr<Ui::BoxContentDivider>(_sections));
	_sections->add(object_ptr<Ui::FixedHeightWidget>(
		_sections,
		st::infoSectionSkip));
	const auto add = [&](
			const QString &text,
			const style::icon &icon,
			Fn<void()> callback,
			const style::SettingsButton &st = st::infoAttentionButton) {
		const auto button = _sections->add(object_ptr<Ui::SettingsButton>(
			_sections,
			rpl::single(text),
			st));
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
