// This file is part of Shingo, a native Signal client.
#include "info/info_group_link_box.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "ui/layers/generic_box.h"
#include "ui/pill_button.h"
#include "ui/toast/toast.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/labels.h"
#include "ui/wrap/slide_wrap.h"
#include "ui/wrap/vertical_layout.h"
#include "ui/painter.h"
#include "ui/userpic.h"
#include "styles/palette.h"
#include "styles/style_info.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"
#include "styles/style_window.h"

#include <QtGui/QClipboard>
#include <QtGui/QGuiApplication>

namespace Info {
namespace {

// Signal-Desktop's join prompt when the link can't be used.
[[nodiscard]] std::pair<QString, QString> LinkError(const QString &error) {
	if (error == u"revoked"_q) {
		return {
			u"Can't Join Group"_q,
			u"This group link is no longer valid."_q,
		};
	} else if (error == u"banned"_q) {
		return {
			u"Can't Join Group"_q,
			u"You can't join this group via the group link because an "
				"admin removed you. Contact an admin to be added back to "
				"the group."_q,
		};
	} else if (error == u"ended"_q) {
		return { u"Can't Join Group"_q, u"Unable to join this group."_q };
	}
	return {
		u"Link Error"_q,
		u"Couldn't join group. Try again later."_q,
	};
}

} // namespace

void GroupLinkBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		const QString &id,
		const Data::ConversationInfo &info) {
	const auto conversation = session->conversation(id);
	if (!conversation) {
		return;
	}
	box->setTitle(rpl::single(u"Group link"_q));
	box->setWidth(st::boxWideWidth);
	const auto admin = conversation->admin;
	const auto service = session->service();

	struct State {
		rpl::variable<QString> link;
		rpl::variable<bool> approval;
	};
	const auto state = box->lifetime().make_state<State>(State{
		.link = info.link,
		.approval = info.linkApproval,
	});
	service->infoLoaded(
	) | rpl::filter([=](const Data::ConversationInfo &info) {
		return (info.conversationId == id);
	}) | rpl::on_next([=](const Data::ConversationInfo &info) {
		state->link = info.link;
		state->approval = info.linkApproval;
	}, box->lifetime());
	const auto on = state->link.value(
	) | rpl::map([](const QString &link) { return !link.isEmpty(); });

	if (admin) {
		const auto toggle = box->addRow(
			object_ptr<Ui::PillButton>(
				box,
				rpl::single(u"Group link"_q),
				st::settingsToggle),
			style::margins());
		toggle->toggleOn(rpl::duplicate(on));
		toggle->toggledChanges(
		) | rpl::filter([=](bool enabled) {
			return enabled == state->link.current().isEmpty();
		}) | rpl::on_next([=](bool enabled) {
			service->setGroupLink(id, enabled, state->approval.current(), false);
		}, toggle->lifetime());
	}
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			state->link.value() | rpl::map([](const QString &link) {
				return link.isEmpty()
					? u"The group link is off."_q
					: link;
			}),
			st::boxLabel),
		st::boxPadding)->setSelectable(true);

	const auto details = box->addRow(
		object_ptr<Ui::SlideWrap<Ui::VerticalLayout>>(
			box,
			object_ptr<Ui::VerticalLayout>(box)),
		style::margins());
	details->toggleOn(rpl::duplicate(on), anim::type::instant);
	const auto inner = details->entity();
	const auto copy = inner->add(object_ptr<Ui::PillButton>(
		inner,
		rpl::single(u"Copy link"_q),
		st::settingsToggle));
	copy->setClickedCallback([=] {
		QGuiApplication::clipboard()->setText(state->link.current());
		Ui::Toast::Show(box->window(), u"Group link copied."_q);
	});
	if (admin) {
		const auto reset = inner->add(object_ptr<Ui::PillButton>(
			inner,
			rpl::single(u"Reset link"_q),
			st::settingsToggle));
		reset->setClickedCallback([=] {
			box->uiShow()->showBox(Box([=](not_null<Ui::GenericBox*> confirm) {
				confirm->addRow(
					object_ptr<Ui::FlatLabel>(
						confirm,
						u"Are you sure you want to reset the group link? "
							"People will no longer be able to join the group "
							"using the current link."_q,
						st::boxLabel),
					st::boxPadding);
				confirm->addButton(rpl::single(u"Reset link"_q), [=] {
					service->setGroupLink(
						id,
						true,
						state->approval.current(),
						true);
					confirm->closeBox();
				}, st::attentionBoxButton);
				confirm->addButton(rpl::single(u"Cancel"_q), [=] {
					confirm->closeBox();
				});
			}));
		});
		const auto approval = inner->add(object_ptr<Ui::PillButton>(
			inner,
			rpl::single(u"Require admin approval"_q),
			st::settingsToggle));
		approval->toggleOn(state->approval.value());
		approval->toggledChanges(
		) | rpl::filter([=](bool required) {
			return required != state->approval.current();
		}) | rpl::on_next([=](bool required) {
			service->setGroupLink(id, true, required, false);
		}, approval->lifetime());
		inner->add(
			object_ptr<Ui::FlatLabel>(
				inner,
				u"Require an admin to approve new members joining via the "
					"group link."_q,
				st::boxDividerLabel),
			st::settingsAboutPadding);
	}
	box->addButton(rpl::single(u"Close"_q), [=] {
		box->closeBox();
	});
}

void JoinGroupBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		const QString &url,
		Fn<void(QString)> openChat) {
	box->setWidth(st::boxWideWidth);
	box->setTitle(rpl::single(u"Group link"_q));

	// The group's photo over what it is, like Signal-Desktop's prompt;
	// empty while the link is read.
	struct State {
		QImage userpic;
		QString id;
		QString title;
	};
	const auto state = box->lifetime().make_state<State>();
	const auto size = st::infoCoverPhotoSize;
	const auto photo = box->addRow(
		object_ptr<Ui::RpWidget>(box),
		st::boxPadding);
	photo->resize(size, 0);
	photo->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(photo);
		Ui::PaintUserpic(
			p,
			QRect((photo->width() - size) / 2, 0, size, size),
			state->userpic,
			state->id,
			state->title);
	}, photo->lifetime());
	const auto label = box->addRow(
		object_ptr<Ui::FlatLabel>(box, u"Loading\u2026"_q, st::boxLabel),
		st::boxPadding);
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});

	const auto service = session->service();
	service->groupLinks(
	) | rpl::filter([=](const Data::GroupLink &link) {
		return (link.url == url);
	}) | rpl::take(1) | rpl::on_next([=](const Data::GroupLink &link) {
		box->clearButtons();
		if (!link.error.isEmpty()) {
			const auto &[title, text] = LinkError(link.error);
			box->setTitle(rpl::single(title));
			label->setText(text);
			box->addButton(rpl::single(u"OK"_q), [=] {
				box->closeBox();
			});
			return;
		}
		box->setTitle(rpl::single(link.title.isEmpty()
			? u"Unknown group"_q
			: link.title));
		state->id = link.conversationId;
		state->title = link.title;
		state->userpic = link.avatar.isEmpty()
			? QImage()
			: Ui::PrepareUserpic(QImage(link.avatar), size);
		photo->resize(photo->width(), size);
		photo->update();

		auto text = (link.memberCount == 1)
			? u"Group \u00B7 1 member"_q
			: u"Group \u00B7 %1 members"_q.arg(link.memberCount);
		if (!link.description.isEmpty()) {
			text += u"\n\n"_q + link.description;
		}
		text += u"\n\n"_q + (link.member
			? u"You're already in this group."_q
			: link.requested
			? u"You have already requested approval to join this group."_q
			: link.approval
			? u"An admin of this group must approve your request before you "
				"can join this group. When you request to join, your name "
				"and photo will be shared with its members."_q
			: u"Do you want to join this group and share your name and "
				"photo with its members?"_q);
		label->setText(text);
		const auto id = link.conversationId;
		if (link.member || link.requested) {
			box->addButton(rpl::single(u"Open chat"_q), [=] {
				box->closeBox();
				openChat(id);
			});
		} else {
			box->addButton(
				rpl::single(link.approval ? u"Request to Join"_q : u"Join"_q),
				[=] {
					service->joinGroup(url);
					box->closeBox();
				});
		}
		box->addButton(rpl::single(u"Cancel"_q), [=] {
			box->closeBox();
		});
	}, box->lifetime());
	service->loadGroupLink(url);
}

} // namespace Info
