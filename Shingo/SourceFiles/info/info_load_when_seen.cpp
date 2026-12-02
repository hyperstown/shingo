// This file is part of Shingo, a native Signal client.
#include "info/info_load_when_seen.h"

#include "base/event_filter.h"
#include "core/core_service.h"
#include "ui/rp_widget.h"

namespace Info {

Fn<void()> LoadWhenSeen(
		not_null<Ui::RpWidget*> widget,
		not_null<Core::Service*> service,
		Fn<void()> load) {
	struct State {
		bool stale = false;
		bool catchingUp = false;
	};
	const auto state = widget->lifetime().make_state<State>();
	const auto loadIfSeen = [=] {
		state->stale = !widget->isVisible() || state->catchingUp;
		if (!state->stale) {
			load();
		}
	};
	const auto loadIfStale = [=] {
		if (state->stale) {
			loadIfSeen();
		}
	};
	base::install_event_filter(widget, [=](not_null<QEvent*> e) {
		if (e->type() == QEvent::Show) {
			loadIfStale();
		}
		return base::EventFilterResult::Continue;
	});
	service->connectionStateValue(
	) | rpl::on_next([=](Data::ConnectionState connection) {
		state->catchingUp = (connection == Data::ConnectionState::Updating);
		loadIfStale();
	}, widget->lifetime());
	return service->afterEvents(loadIfSeen, widget->lifetime());
}

} // namespace Info
