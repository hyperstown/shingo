// This file is part of Shingo, a native Signal client.
#include "contacts/new_group_box.h"

#include "contacts/contacts_list.h"
#include "core/core_service.h"
#include "data/data_session.h"
#include "info/info_edit_group_box.h"
#include "ui/layers/generic_box.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/labels.h"
#include "styles/style_contacts.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"

namespace Contacts {
namespace {

// Signal's limits, from Signal-Desktop's ts/groups/limits.dom.ts and
// ts/components/conversation/conversation-details/EditConversationAttributesModal.dom.tsx.
constexpr auto kMaxMembers = 1000;
constexpr auto kTitleLimit = 32;

void GroupNameBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		std::vector<QString> members) {
	box->setTitle(rpl::single(u"New Group"_q));
	box->setWidth(st::boxWideWidth);

	struct State {
		Ui::InputField *title = nullptr;
		// Its picture under tmp/, if one was chosen.
		QString avatar;
	};
	const auto state = box->lifetime().make_state<State>();
	const auto photo = Info::AddGroupPhoto(
		box,
		QImage(),
		QString(),
		[=] {
			return state->title
				? state->title->getLastText().trimmed()
				: QString();
		},
		[=](QString path) { state->avatar = std::move(path); });

	const auto title = box->addRow(
		object_ptr<Ui::InputField>(
			box,
			st::defaultInputField,
			rpl::single(u"Group name"_q)),
		st::newGroupNamePadding);
	title->setMaxLength(kTitleLimit);
	state->title = title;
	title->changes(
	) | rpl::on_next([=] {
		photo->update();
	}, title->lifetime());
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			members.empty()
				? u"You can add members later."_q
				: (members.size() == 1)
				? u"1 member besides you."_q
				: u"%1 members besides you."_q.arg(members.size()),
			st::boxDividerLabel),
		st::newGroupNamePadding);

	const auto create = [=] {
		const auto text = title->getLastText().trimmed();
		if (text.isEmpty()) {
			title->showError();
			return;
		}
		session->service()->createGroup(text, members, state->avatar);
		box->closeBox();
	};
	title->submits(
	) | rpl::on_next(create, title->lifetime());
	box->setFocusCallback([=] {
		title->setFocusFast();
	});
	box->addButton(rpl::single(u"Create"_q), create);
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
}

} // namespace

void NewGroupBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox) {
	box->setWidth(st::boxWideWidth);
	box->setMaxHeight(st::boxMaxListHeight);

	const auto field = AddSearchField(box);
	const auto list = box->addRow(
		object_ptr<PeerList>(
			box,
			session,
			ContactRows(session),
			PeerList::Mode::Multiple,
			u"No contacts"_q),
		style::margins());
	box->setTitle(list->checkedCountValue(
	) | rpl::map([](int count) {
		return count
			? u"Add Members (%1 / %2)"_q.arg(count).arg(kMaxMembers)
			: u"Add Members"_q;
	}));
	field->changes(
	) | rpl::on_next([=] {
		list->setQuery(field->getLastText());
	}, field->lifetime());
	field->submits(
	) | rpl::on_next([=] {
		list->chooseFirst();
		field->clear();
	}, field->lifetime());

	box->addButton(rpl::single(u"Next"_q), [=] {
		showBox(Box(GroupNameBox, session, list->checked()));
		box->closeBox();
	});
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
}

void AddMembersBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		const QString &groupId,
		std::vector<QString> inside) {
	box->setWidth(st::boxWideWidth);
	box->setMaxHeight(st::boxMaxListHeight);

	auto rows = ContactRows(session);
	rows.erase(ranges::remove_if(rows, [&](const PeerRow &row) {
		return ranges::contains(inside, row.id);
	}), end(rows));
	const auto field = AddSearchField(box);
	const auto list = box->addRow(
		object_ptr<PeerList>(
			box,
			session,
			std::move(rows),
			PeerList::Mode::Multiple,
			u"No contacts to add"_q),
		style::margins());
	box->setTitle(list->checkedCountValue(
	) | rpl::map([](int count) {
		return count
			? u"Add members (%1)"_q.arg(count)
			: u"Add members"_q;
	}));
	field->changes(
	) | rpl::on_next([=] {
		list->setQuery(field->getLastText());
	}, field->lifetime());
	field->submits(
	) | rpl::on_next([=] {
		list->chooseFirst();
		field->clear();
	}, field->lifetime());

	box->addButton(rpl::single(u"Add"_q), [=] {
		if (!list->checked().empty()) {
			session->service()->addGroupMembers(groupId, list->checked());
		}
		box->closeBox();
	});
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
}

} // namespace Contacts
