// This file is part of Shingo, a native Signal client.
#include "info/info_nickname_box.h"

#include "core/core_service.h"
#include "ui/layers/generic_box.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/labels.h"
#include "styles/style_info.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"

namespace Info {
namespace {

// Signal-Desktop's limits, in characters rather than graphemes.
constexpr auto kNameLimit = 26;
constexpr auto kNoteLimit = 240;

} // namespace

void NicknameBox(
		not_null<Ui::GenericBox*> box,
		not_null<Core::Service*> service,
		const Data::ConversationInfo &info,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox) {
	box->setTitle(rpl::single(u"Nickname"_q));
	box->setWidth(st::boxWideWidth);

	const auto id = info.conversationId;
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			u"Nicknames and notes are only visible to you. The ones you "
				"set here stay on this computer."_q,
			st::boxDividerLabel),
		st::infoEditProfileFieldPadding);
	const auto field = [&](
			const QString &placeholder,
			const QString &value,
			int limit,
			Ui::InputField::Mode mode) {
		const auto result = box->addRow(
			object_ptr<Ui::InputField>(
				box,
				st::defaultInputField,
				mode,
				rpl::single(placeholder),
				value),
			st::infoEditProfileFieldPadding);
		result->setMaxLength(limit);
		return result;
	};
	using Mode = Ui::InputField::Mode;
	const auto given = field(
		u"First name"_q,
		info.nicknameGiven,
		kNameLimit,
		Mode::SingleLine);
	const auto family = field(
		u"Last name"_q,
		info.nicknameFamily,
		kNameLimit,
		Mode::SingleLine);
	const auto note = field(u"Note"_q, info.note, kNoteLimit, Mode::MultiLine);

	const auto save = [=] {
		service->setNickname(
			id,
			given->getLastText().trimmed(),
			family->getLastText().trimmed(),
			note->getLastText().trimmed());
		box->closeBox();
	};
	for (const auto input : { given, family }) {
		input->submits(
		) | rpl::on_next(save, input->lifetime());
	}
	box->setFocusCallback([=] {
		given->setFocusFast();
	});
	box->addButton(rpl::single(u"Save"_q), save);
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
	const auto has = !info.nicknameGiven.isEmpty()
		|| !info.nicknameFamily.isEmpty()
		|| !info.note.isEmpty();
	if (has) {
		box->addLeftButton(rpl::single(u"Delete"_q), [=] {
			box->closeBox();
			showBox(Box([=](not_null<Ui::GenericBox*> confirm) {
				confirm->setTitle(rpl::single(u"Delete nickname?"_q));
				confirm->addRow(object_ptr<Ui::FlatLabel>(
					confirm,
					u"This will permanently delete this nickname and "
						"note."_q,
					st::boxLabel));
				confirm->addButton(rpl::single(u"Delete"_q), [=] {
					service->setNickname(id, QString(), QString(), QString());
					confirm->closeBox();
				}, st::attentionBoxButton);
				confirm->addButton(rpl::single(u"Cancel"_q), [=] {
					confirm->closeBox();
				});
			}));
		}, st::attentionBoxButton);
	}
}

} // namespace Info
