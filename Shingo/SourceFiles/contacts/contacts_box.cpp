// This file is part of Shingo, a native Signal client.
#include "contacts/contacts_box.h"

#include "contacts/contacts_list.h"
#include "ui/layers/generic_box.h"
#include "ui/widgets/fields/input_field.h"
#include "styles/style_layers.h"

namespace Contacts {

void ContactsBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		Fn<void(QString conversationId)> chosen) {
	box->setTitle(rpl::single(u"Contacts"_q));
	box->setWidth(st::boxWideWidth);
	box->setMaxHeight(st::boxMaxListHeight);

	const auto field = AddSearchField(box);
	const auto list = box->addRow(
		object_ptr<PeerList>(
			box,
			session,
			ContactRows(session),
			PeerList::Mode::Single,
			u"No contacts"_q),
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

	box->addButton(rpl::single(u"Close"_q), [=] {
		box->closeBox();
	});
}

} // namespace Contacts
