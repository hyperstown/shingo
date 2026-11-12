// This file is part of Shingo, a native Signal client.
#include "history/history_poll_box.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "info/info_peer_list.h"
#include "ui/layers/generic_box.h"
#include "ui/pill_button.h"
#include "ui/toast/toast.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/labels.h"
#include "ui/wrap/vertical_layout.h"
#include "styles/style_history.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"
#include "styles/style_window.h"

namespace History {
namespace {

// Signal-Desktop's limits, from ts/types/Polls.dom.ts.
constexpr auto kQuestionLimit = 100;
constexpr auto kOptionLimit = 100;
constexpr auto kMinOptions = 2;
constexpr auto kMaxOptions = 10;

void AddSectionTitle(not_null<Ui::GenericBox*> box, const QString &text) {
	box->addRow(
		object_ptr<Ui::FlatLabel>(box, text, st::settingsSectionTitle),
		st::settingsSectionTitlePadding);
}

} // namespace

void PollCreateBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		const QString &conversationId) {
	box->setTitle(rpl::single(u"New poll"_q));
	box->setWidth(st::boxWideWidth);

	AddSectionTitle(box, u"Question"_q);
	const auto question = box->addRow(
		object_ptr<Ui::InputField>(
			box,
			st::defaultInputField,
			Ui::InputField::Mode::NoNewlines,
			rpl::single(u"Ask a question"_q),
			QString()),
		st::historyPollFieldPadding);
	question->setMaxLength(kQuestionLimit);

	AddSectionTitle(box, u"Options"_q);
	const auto list = box->addRow(
		object_ptr<Ui::VerticalLayout>(box),
		style::margins());
	struct State {
		std::vector<not_null<Ui::InputField*>> options;
		Fn<void()> addOption;
	};
	const auto state = box->lifetime().make_state<State>();
	state->addOption = [=] {
		const auto number = int(state->options.size()) + 1;
		const auto field = list->add(
			object_ptr<Ui::InputField>(
				list,
				st::defaultInputField,
				Ui::InputField::Mode::NoNewlines,
				rpl::single(u"Option %1"_q.arg(number)),
				QString()),
			st::historyPollFieldPadding);
		field->setMaxLength(kOptionLimit);
		field->show();
		state->options.push_back(field);
		// Filling the last one brings the next, up to Signal's limit.
		field->changes(
		) | rpl::filter([=] {
			return (state->options.back() == field)
				&& !field->getLastText().trimmed().isEmpty()
				&& (state->options.size() < kMaxOptions);
		}) | rpl::on_next([=] {
			state->addOption();
		}, field->lifetime());
		list->resizeToWidth(st::boxWideWidth);
	};
	for (auto i = 0; i != kMinOptions; ++i) {
		state->addOption();
	}

	const auto multiple = box->addRow(
		object_ptr<Ui::PillButton>(
			box,
			rpl::single(u"Allow multiple votes"_q),
			st::settingsToggle),
		style::margins());
	multiple->toggleOn(rpl::single(false));

	const auto service = session->service();
	const auto send = [=] {
		const auto text = question->getLastText().trimmed();
		auto options = std::vector<QString>();
		for (const auto &field : state->options) {
			const auto option = field->getLastText().trimmed();
			if (!option.isEmpty()) {
				options.push_back(option);
			}
		}
		if (text.isEmpty()) {
			question->showError();
			Ui::Toast::Show(box->window(), u"Poll question is required"_q);
			return;
		} else if (int(options.size()) < kMinOptions) {
			Ui::Toast::Show(
				box->window(),
				u"Poll requires at least 2 options"_q);
			return;
		}
		service->sendPoll(conversationId, text, options, multiple->toggled());
		box->closeBox();
	};
	box->setFocusCallback([=] {
		question->setFocusFast();
	});
	box->addButton(rpl::single(u"Send"_q), send);
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
}

void PollVotesBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		const Data::Message &message) {
	if (!message.poll) {
		return;
	}
	const auto &poll = *message.poll;
	box->setTitle(rpl::single(u"Poll details"_q));
	box->setWidth(st::boxWideWidth);

	AddSectionTitle(box, u"Question"_q);
	box->addRow(
		object_ptr<Ui::FlatLabel>(box, poll.question, st::boxLabel),
		st::boxPadding);

	auto voters = std::vector<std::vector<Data::GroupMember>>(
		poll.options.size());
	for (const auto &vote : poll.votes) {
		for (const auto index : vote.options) {
			if (index >= 0 && index < int(voters.size())) {
				voters[index].push_back({ .id = vote.voter });
			}
		}
	}
	auto most = 0;
	for (const auto &list : voters) {
		most = std::max(most, int(list.size()));
	}
	for (auto i = 0, count = int(poll.options.size()); i != count; ++i) {
		const auto votes = int(voters[i].size());
		// Signal-Desktop marks the options most chose as winning.
		const auto winning = (votes > 0 && votes == most);
		const auto counted = (votes == 1)
			? u"1 vote"_q
			: u"%1 votes"_q.arg(votes);
		AddSectionTitle(
			box,
			poll.options[i]
				+ u" \u00B7 "_q
				+ (winning ? (u"\u2605 "_q + counted) : counted));
		if (voters[i].empty()) {
			box->addRow(
				object_ptr<Ui::FlatLabel>(
					box,
					u"No votes"_q,
					st::boxDividerLabel),
				st::boxPadding);
		} else {
			box->addRow(
				object_ptr<Info::PeerList>(
					box,
					session,
					std::move(voters[i])),
				style::margins());
		}
	}
	box->addButton(rpl::single(u"Close"_q), [=] {
		box->closeBox();
	});
}

} // namespace History
