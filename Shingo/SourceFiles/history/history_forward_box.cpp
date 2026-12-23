// This file is part of Shingo, a native Signal client.
#include "history/history_forward_box.h"

#include "contacts/contacts_list.h"
#include "data/data_session.h"
#include "ui/layers/generic_box.h"
#include "ui/widgets/fields/input_field.h"
#include "styles/style_layers.h"

namespace History {
namespace {

// Chats come newest first, then everyone else we know, by name.
[[nodiscard]] std::vector<Contacts::PeerRow> ForwardRows(
		not_null<Data::Session*> session) {
	auto chats = std::vector<Contacts::PeerRow>();
	auto others = std::vector<Contacts::PeerRow>();
	for (const auto &conversation : session->conversations()) {
		if (!conversation.canWrite()) {
			continue;
		}
		auto row = Contacts::PeerRow{
			.id = conversation.id,
			.name = conversation.title,
			.self = session->isSelf(conversation.id),
		};
		if (conversation.lastActivity || row.self) {
			chats.push_back(std::move(row));
		} else {
			others.push_back(std::move(row));
		}
	}
	ranges::sort(others, [](const auto &a, const auto &b) {
		return a.name.compare(b.name, Qt::CaseInsensitive) < 0;
	});
	chats.insert(end(chats), begin(others), end(others));
	return chats;
}

} // namespace

void ForwardBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		Fn<void(QString conversationId)> chosen) {
	box->setTitle(rpl::single(u"Forward to…"_q));
	box->setWidth(st::boxWideWidth);
	box->setMaxHeight(st::boxMaxListHeight);

	const auto field = Contacts::AddSearchField(box);
	const auto list = box->addRow(
		object_ptr<Contacts::PeerList>(
			box,
			session,
			ForwardRows(session),
			Contacts::PeerList::Mode::Single,
			u"No chats found"_q),
		style::margins());
	field->changes(
	) | rpl::on_next([=] {
		list->setQuery(field->getLastText());
	}, field->lifetime());
	field->submits(
	) | rpl::on_next([=] {
		list->chooseFirst();
	}, field->lifetime());
	list->chosen(
	) | rpl::on_next([=](const QString &id) {
		chosen(id);
		box->closeBox();
	}, list->lifetime());

	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
}

} // namespace History
