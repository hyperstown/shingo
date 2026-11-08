// This file is part of Shingo, a native Signal client.
#include "history/history_chat_actions.h"

#include "contacts/contacts_list.h"
#include "core/core_service.h"
#include "data/data_session.h"
#include "ui/layers/generic_box.h"
#include "ui/text/text_utilities.h"
#include "ui/widgets/labels.h"
#include "styles/style_layers.h"

namespace History {

void ConfirmClearHistory(
		not_null<Data::Session*> session,
		const QString &id,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox) {
	const auto conversation = session->conversation(id);
	if (!conversation) {
		return;
	}
	auto text = TextWithEntities();
	if (session->isSelf(id)) {
		text.append(u"Are you sure you want to delete all your notes?"_q);
	} else {
		text.append(conversation->group
			? u"Are you sure you want to delete all messages in "_q
			: u"Are you sure you want to delete all messages in your chat with "_q
		).append(Ui::Text::Bold(conversation->title)).append('?');
	}
	text.append(u"\n\nThey will be deleted from all your devices. "
		"This can't be undone."_q);
	const auto service = session->service();
	showBox(Box([=](not_null<Ui::GenericBox*> box) {
		box->setTitle(rpl::single(u"Clear history"_q));
		box->addRow(object_ptr<Ui::FlatLabel>(
			box,
			rpl::single(text),
			st::boxLabel));
		box->addButton(rpl::single(u"Clear history"_q), [=] {
			service->deleteConversation(id, true);
			box->closeBox();
		}, st::attentionBoxButton);
		box->addButton(rpl::single(u"Cancel"_q), [=] {
			box->closeBox();
		});
	}));
}

void ConfirmDeleteChat(
		not_null<Data::Session*> session,
		const QString &id,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox,
		Fn<void()> deleted) {
	const auto conversation = session->conversation(id);
	if (!conversation) {
		return;
	}
	// Signal-Desktop's DeleteMessagesConfirmationDialog says what happens.
	auto text = TextWithEntities();
	if (session->isSelf(id)) {
		text.append(u"Are you sure you want to delete Note to Self?"_q);
	} else {
		text.append(conversation->group
			? u"Are you sure you want to delete "_q
			: u"Are you sure you want to delete the chat with "_q
		).append(Ui::Text::Bold(conversation->title)).append('?');
	}
	text.append(u"\n\nAll its messages will be deleted from all your "
		"devices."_q);
	if (conversation->group && !conversation->left) {
		text.append(u" You will still be a member of this group."_q);
	}
	const auto service = session->service();
	showBox(Box([=](not_null<Ui::GenericBox*> box) {
		box->setTitle(rpl::single(u"Delete chat"_q));
		box->addRow(object_ptr<Ui::FlatLabel>(
			box,
			rpl::single(text),
			st::boxLabel));
		box->addButton(rpl::single(u"Delete chat"_q), [=] {
			service->deleteConversation(id, false);
			box->closeBox();
			if (deleted) {
				deleted();
			}
		}, st::attentionBoxButton);
		box->addButton(rpl::single(u"Cancel"_q), [=] {
			box->closeBox();
		});
	}));
}

namespace {

// The last admin picks who's admin after them, then leaves.
void ChooseNewAdminBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		const QString &id) {
	box->setTitle(rpl::single(u"Choose new admin"_q));
	box->setWidth(st::boxWideWidth);
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			u"Before you leave, you must choose at least one new admin "
				"for this group."_q,
			st::boxLabel),
		st::boxPadding);
	const auto service = session->service();
	service->infoLoaded(
	) | rpl::filter([=](const Data::ConversationInfo &info) {
		return (info.conversationId == id);
	}) | rpl::take(1) | rpl::on_next([=](const Data::ConversationInfo &info) {
		auto rows = std::vector<Contacts::PeerRow>();
		for (const auto &member : info.members) {
			if (!session->isSelf(member.id)) {
				rows.push_back({
					.id = member.id,
					.name = session->name(member.id),
				});
			}
		}
		ranges::sort(rows, [](const auto &a, const auto &b) {
			return a.name.compare(b.name, Qt::CaseInsensitive) < 0;
		});
		const auto list = box->addRow(
			object_ptr<Contacts::PeerList>(
				box,
				session,
				std::move(rows),
				Contacts::PeerList::Mode::Single,
				u"No members"_q),
			style::margins());
		list->chosen(
		) | rpl::on_next([=](const QString &admin) {
			service->leaveGroup(id, admin);
			box->closeBox();
		}, list->lifetime());
	}, box->lifetime());
	service->loadInfo(id);
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
}

} // namespace

// Signal-Desktop's ConversationDetailsActions confirmations.
void ConfirmLeaveGroup(
		not_null<Data::Session*> session,
		const QString &id,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox) {
	const auto conversation = session->conversation(id);
	if (!conversation) {
		return;
	}
	const auto service = session->service();
	if (conversation->lastAdmin) {
		showBox(Box(ChooseNewAdminBox, session, id));
		return;
	}
	showBox(Box([=](not_null<Ui::GenericBox*> box) {
		box->setTitle(rpl::single(u"Do you really want to leave?"_q));
		box->addRow(object_ptr<Ui::FlatLabel>(
			box,
			u"You will no longer be able to send or receive messages in "
				"this group."_q,
			st::boxLabel));
		box->addButton(rpl::single(u"Leave"_q), [=] {
			service->leaveGroup(id);
			box->closeBox();
		}, st::attentionBoxButton);
		box->addButton(rpl::single(u"Cancel"_q), [=] {
			box->closeBox();
		});
	}));
}

void ConfirmCancelJoinRequest(
		not_null<Data::Session*> session,
		const QString &id,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox) {
	const auto service = session->service();
	showBox(Box([=](not_null<Ui::GenericBox*> box) {
		box->addRow(
			object_ptr<Ui::FlatLabel>(
				box,
				u"Cancel your request to join this group?"_q,
				st::boxLabel),
			st::boxPadding);
		box->addButton(rpl::single(u"Yes"_q), [=] {
			service->leaveGroup(id);
			box->closeBox();
		}, st::attentionBoxButton);
		box->addButton(rpl::single(u"No"_q), [=] {
			box->closeBox();
		});
	}));
}

void ConfirmBlockGroup(
		not_null<Data::Session*> session,
		const QString &id,
		bool blocked,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox) {
	const auto conversation = session->conversation(id);
	if (!conversation) {
		return;
	}
	const auto service = session->service();
	const auto name = conversation->title;
	showBox(Box([=](not_null<Ui::GenericBox*> box) {
		box->setTitle(rpl::single(blocked
			? u"Block and Leave the \"%1\" Group?"_q.arg(name)
			: u"Unblock the \"%1\" Group?"_q.arg(name)));
		box->addRow(object_ptr<Ui::FlatLabel>(
			box,
			(blocked
				? u"You will no longer receive messages or updates from "
					"this group."_q
				: u"Your contacts will be able to add you to this group."_q),
			st::boxLabel));
		box->addButton(
			rpl::single(blocked ? u"Block"_q : u"Unblock"_q),
			[=] {
				service->setBlocked(id, blocked);
				box->closeBox();
			},
			blocked ? st::attentionBoxButton : st::defaultBoxButton);
		box->addButton(rpl::single(u"Cancel"_q), [=] {
			box->closeBox();
		});
	}));
}

void ConfirmRejectRequest(
		not_null<Data::Session*> session,
		const QString &id,
		bool deleting,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox,
		Fn<void()> done) {
	const auto conversation = session->conversation(id);
	if (!conversation) {
		return;
	}
	// Signal-Desktop's MessageRequestActionsConfirmation.
	const auto group = conversation->group;
	const auto title = deleting
		? (group
			? u"Delete and Leave %1?"_q.arg(conversation->title)
			: u"Delete chat?"_q)
		: group
		? u"Block and Leave %1?"_q.arg(conversation->title)
		: u"Block %1?"_q.arg(conversation->title);
	const auto text = deleting
		? (group
			? u"You will leave this group, and it will be deleted from "
				"all your devices."_q
			: u"This chat will be deleted from all of your devices."_q)
		: group
		? u"You will no longer receive messages or updates from this "
			"group and members won't be able to add you to this group "
			"again."_q
		: u"Blocked people won't be able to call you or send you "
			"messages."_q;
	const auto button = deleting
		? (group ? u"Delete and Leave"_q : u"Delete"_q)
		: u"Block"_q;
	const auto service = session->service();
	showBox(Box([=](not_null<Ui::GenericBox*> box) {
		box->setTitle(rpl::single(title));
		box->addRow(object_ptr<Ui::FlatLabel>(
			box,
			rpl::single(text),
			st::boxLabel));
		box->addButton(rpl::single(button), [=] {
			service->answerMessageRequest(
				id,
				(deleting
					? Core::MessageRequestAnswer::Delete
					: Core::MessageRequestAnswer::Block));
			box->closeBox();
			if (done) {
				done();
			}
		}, st::attentionBoxButton);
		box->addButton(rpl::single(u"Cancel"_q), [=] {
			box->closeBox();
		});
	}));
}

} // namespace History
