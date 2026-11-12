// This file is part of Shingo, a native Signal client.
#include "history/history_edit_history_box.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "data/data_text.h"
#include "ui/format.h"
#include "ui/layers/generic_box.h"
#include "ui/widgets/labels.h"
#include "ui/wrap/vertical_layout.h"
#include "styles/style_history.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"
#include "styles/style_window.h"

namespace History {

void EditHistoryBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		const Data::Message &message) {
	box->setTitle(rpl::single(u"Edit history"_q));
	box->setWidth(st::boxWideWidth);
	const auto list = box->addRow(
		object_ptr<Ui::VerticalLayout>(box),
		style::margins());
	const auto service = session->service();
	const auto id = message.id;
	service->editHistoryLoaded(
	) | rpl::filter([=](const Data::EditHistory &history) {
		return (history.messageId == id);
	}) | rpl::take(1) | rpl::on_next([=](const Data::EditHistory &history) {
		for (const auto &revision : history.revisions) {
			list->add(
				object_ptr<Ui::FlatLabel>(
					list,
					Ui::FormatSeenTime(revision.sentAt),
					st::settingsSectionTitle),
				st::settingsSectionTitlePadding);
			const auto text = list->add(
				object_ptr<Ui::FlatLabel>(list, st::boxLabel),
				st::boxPadding);
			text->setMarkedText(Data::RichText(
				session,
				{ revision.body, revision.bodyRanges }));
			text->setSelectable(true);
			// Mentions only open profiles in the chat.
			text->setClickHandlerFilter([](const auto &handler, auto) {
				const auto url = handler
					? handler->url()
					: QString();
				return Data::MentionFromUrl(url).isEmpty();
			});
		}
		list->resizeToWidth(st::boxWideWidth);
	}, box->lifetime());
	service->loadEditHistory(id);
	box->addButton(rpl::single(u"Close"_q), [=] {
		box->closeBox();
	});
}

} // namespace History
