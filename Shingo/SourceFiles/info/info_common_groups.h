// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/wrap/vertical_layout.h"

namespace Data {
class Session;
} // namespace Data

namespace Info {

// The groups we're in with someone, like Telegram's "Groups in common".
class CommonGroupsWidget final : public Ui::VerticalLayout {
public:
	CommonGroupsWidget(
		QWidget *parent,
		not_null<Data::Session*> session,
		const QString &conversationId);

	[[nodiscard]] rpl::producer<QString> chatRequests() const;

private:
	void fill(const std::vector<QString> &groups);

	const not_null<Data::Session*> _session;
	std::vector<QString> _groups;
	rpl::event_stream<QString> _chatRequests;

};

} // namespace Info
