// This file is part of Shingo, a native Signal client.
#include "history/history_chat_actions.h"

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
			? u"Delete %1?"_q.arg(conversation->title)
			: u"Delete chat?"_q)
		: u"Block %1?"_q.arg(conversation->title);
	const auto text = deleting
		? u"This chat will be deleted from all of your devices."_q
		: group
		? u"You will no longer receive messages or updates from this "
			"group."_q
		: u"Blocked people won't be able to call you or send you "
			"messages."_q;
	const auto service = session->service();
	showBox(Box([=](not_null<Ui::GenericBox*> box) {
		box->setTitle(rpl::single(title));
		box->addRow(object_ptr<Ui::FlatLabel>(
			box,
			rpl::single(text),
			st::boxLabel));
		box->addButton(rpl::single(deleting ? u"Delete"_q : u"Block"_q), [=] {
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
