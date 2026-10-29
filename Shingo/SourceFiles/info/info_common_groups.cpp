// This file is part of Shingo, a native Signal client.
#include "info/info_common_groups.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "info/info_peer_list.h"
#include "ui/widgets/labels.h"
#include "styles/style_info.h"

namespace Info {

CommonGroupsWidget::CommonGroupsWidget(
	QWidget *parent,
	not_null<Data::Session*> session,
	const QString &conversationId)
: VerticalLayout(parent)
, _session(session) {
	const auto service = _session->service();
	service->infoLoaded(
	) | rpl::filter([=](const Data::ConversationInfo &info) {
		return (info.conversationId == conversationId)
			&& (info.commonGroups != _groups);
	}) | rpl::on_next([=](const Data::ConversationInfo &info) {
		fill(info.commonGroups);
	}, lifetime());
	service->loadInfo(conversationId);
}

rpl::producer<QString> CommonGroupsWidget::chatRequests() const {
	return _chatRequests.events();
}

void CommonGroupsWidget::fill(const std::vector<QString> &groups) {
	_groups = groups;
	clear();
	if (groups.empty()) {
		add(
			object_ptr<Ui::FlatLabel>(
				this,
				u"No groups in common"_q,
				st::infoMediaEmpty),
			st::infoCommonGroupsEmptyPadding);
		return;
	}
	auto rows = std::vector<Data::GroupMember>();
	rows.reserve(groups.size());
	for (const auto &id : groups) {
		rows.push_back({ .id = id });
	}
	const auto list = add(
		object_ptr<PeerList>(this, _session, std::move(rows)),
		st::infoMediaPadding);
	list->clicks(
	) | rpl::start_to_stream(_chatRequests, list->lifetime());
}

} // namespace Info
