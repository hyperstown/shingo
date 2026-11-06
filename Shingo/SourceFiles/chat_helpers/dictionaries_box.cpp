// This file is part of Shingo, a native Signal client.
#include "chat_helpers/dictionaries_box.h"

#include "base/event_filter.h"
#include "chat_helpers/spelling.h"
#include "contacts/contacts_list.h"
#include "spellcheck/spellcheck_utils.h"
#include "ui/effects/animation_value.h"
#include "ui/layers/generic_box.h"
#include "ui/pill_button.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/labels.h"
#include "ui/widgets/popup_menu.h"
#include "ui/wrap/slide_wrap.h"
#include "ui/wrap/vertical_layout.h"
#include "ui/qt_object_factory.h"
#include <QtGui/QCursor>
#include "styles/palette.h"
#include "styles/style_chat_helpers.h"
#include "styles/style_history.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"

namespace Spelling {
namespace {

[[nodiscard]] State ComputeState(const Dictionary &dictionary, bool on) {
	if (!DictionaryExists(dictionary.id)) {
		return Available{ dictionary.size };
	}
	return on ? State(Active()) : State(Ready());
}

// One language: toggling it on downloads it first, like in Telegram.
not_null<Ui::SettingsButton*> AddRow(
		not_null<Ui::VerticalLayout*> content,
		const Dictionary &dictionary,
		bool enabled,
		rpl::producer<QString> query) {
	const auto id = dictionary.id;
	const auto name = DictionaryName(id);
	const auto locale = Spellchecker::LocaleFromLangId(id);
	const auto names = std::vector<QString>{
		name,
		QLocale::languageToString(locale.language()),
		QLocale::territoryToString(locale.territory()),
	};
	const auto wrap = content->add(
		object_ptr<Ui::SlideWrap<Ui::SettingsButton>>(
			content,
			object_ptr<Ui::PillButton>(
				content,
				rpl::single(name),
				st::dictionariesButton)));
	const auto button = wrap->entity();
	std::move(
		query
	) | rpl::on_next([=](const QString &query) {
		wrap->toggle(
			query.isEmpty() || ranges::any_of(names, [&](const QString &s) {
				return s.startsWith(query, Qt::CaseInsensitive);
			}),
			anim::type::instant);
	}, button->lifetime());

	struct RowState {
		std::unique_ptr<Loader> loader;
		rpl::variable<State> state;
		rpl::lifetime watching;
		rpl::event_stream<bool> toggles;
	};
	const auto state = button->lifetime().make_state<RowState>();
	enabled &= DictionaryExists(id);
	state->state = ComputeState(dictionary, enabled);
	const auto watch = [=](not_null<Loader*> loader) {
		state->watching = loader->state(
		) | rpl::on_next([=](const State &value) {
			state->state = value;
		});
	};
	const auto finished = [=] {
		state->watching.destroy();
		state->loader = nullptr;
		const auto ok = DictionaryExists(id);
		state->state = ok ? State(Active()) : State(Failed());
		if (!ok) {
			state->toggles.fire(false);
		}
	};
	if (const auto loader = BackgroundLoader(); loader && loader->id() == id) {
		watch(loader);
	}
	BackgroundLoaderChanges(
	) | rpl::on_next([=](int loading) {
		if (loading == id) {
			watch(BackgroundLoader());
		} else if (!loading && !state->loader) {
			state->watching.destroy();
			if (DictionaryExists(id)) {
				// What downloads by itself gets enabled.
				state->toggles.fire(true);
				state->state = Active();
			}
		}
	}, button->lifetime());

	button->toggleOn(state->toggles.events_starting_with_copy(enabled));
	button->toggledChanges(
	) | rpl::on_next([=](bool on) {
		const auto exists = DictionaryExists(id);
		if (on && !exists && !state->loader) {
			const auto weak = QPointer<Ui::SettingsButton>(button);
			state->loader = std::make_unique<Loader>(id, [=] {
				crl::on_main(weak, finished);
			});
			watch(state->loader.get());
		} else if (!on && state->loader) {
			state->watching.destroy();
			state->loader = nullptr;
			state->state = ComputeState(dictionary, false);
		} else if (!v::is<Loading>(state->state.current())) {
			state->state = ComputeState(dictionary, on);
		}
	}, button->lifetime());

	const auto label = Ui::CreateChild<Ui::FlatLabel>(
		button,
		state->state.value() | rpl::map(StateDescription),
		st::dictionariesState);
	label->setAttribute(Qt::WA_TransparentForMouseEvents);
	label->moveToLeft(
		st::dictionariesStatePosition.x(),
		st::dictionariesStatePosition.y());
	state->state.value(
	) | rpl::on_next([=](const State &value) {
		label->setTextColorOverride(v::is<Active>(value)
			? std::make_optional(st::contactsStatusFgOnline->c)
			: std::nullopt);
	}, label->lifetime());

	const auto menu = button->lifetime()
		.make_state<base::unique_qptr<Ui::PopupMenu>>();
	base::install_event_filter(button, [=](not_null<QEvent*> e) {
		if (e->type() != QEvent::ContextMenu || !DictionaryExists(id)) {
			return base::EventFilterResult::Continue;
		}
		*menu = base::make_unique_q<Ui::PopupMenu>(
			button,
			st::popupMenuWithIcons);
		(*menu)->addAction(u"Remove Dictionary"_q, [=] {
			RemoveDictionary(id);
			state->toggles.fire(false);
			state->state = ComputeState(dictionary, false);
		}, &st::historyMenuIconDelete);
		(*menu)->popup(QCursor::pos());
		return base::EventFilterResult::Cancel;
	});
	return button;
}

} // namespace

void ManageDictionariesBox(not_null<Ui::GenericBox*> box) {
	box->setTitle(rpl::single(u"Manage dictionaries"_q));
	box->setWidth(st::boxWideWidth);
	// Searching doesn't shrink it, like Telegram's.
	box->setMinHeight(st::boxMaxListHeight);
	box->setMaxHeight(st::boxMaxListHeight);

	const auto search = Contacts::AddSearchField(box);
	const auto query = box->lifetime().make_state<rpl::variable<QString>>();
	search->changes(
	) | rpl::on_next([=] {
		*query = search->getLastText().trimmed();
	}, search->lifetime());

	const auto content = box->verticalLayout();
	const auto enabled = box->lifetime().make_state<std::vector<int>>(
		EnabledDictionaries());
	const auto initial = *enabled;
	for (const auto &dictionary : Dictionaries()) {
		const auto id = dictionary.id;
		const auto row = AddRow(
			content,
			dictionary,
			ranges::contains(initial, id),
			query->value());
		row->toggledChanges(
		) | rpl::on_next([=](bool on) {
			enabled->erase(ranges::remove(*enabled, id), end(*enabled));
			if (on) {
				enabled->push_back(id);
			}
		}, row->lifetime());
	}

	box->addButton(rpl::single(u"Save"_q), [=] {
		auto ids = *enabled;
		ids.erase(
			ranges::remove_if(ids, [](int id) {
				return !DictionaryExists(id);
			}),
			end(ids));
		SetEnabledDictionaries(std::move(ids));
		box->closeBox();
	});
	box->addButton(rpl::single(u"Close"_q), [=] {
		box->closeBox();
	});
}

} // namespace Spelling
