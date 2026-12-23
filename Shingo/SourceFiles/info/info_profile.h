// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"
#include "base/unique_qptr.h"
#include "data/data_types.h"
#include "ui/wrap/vertical_layout.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class BoxContent;
class PopupMenu;
} // namespace Ui

namespace Info {

// A chat's profile: the cover with its actions, then the contact's or the
// group's details, shared media and members.
class ProfileWidget final : public Ui::VerticalLayout {
public:
	// `chatOpen` tells whether this chat is the one open next to the panel.
	ProfileWidget(
		QWidget *parent,
		not_null<Data::Session*> session,
		const QString &conversationId,
		bool chatOpen,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox);
	~ProfileWidget();

	[[nodiscard]] rpl::producer<Data::MediaKind> mediaRequests() const;
	[[nodiscard]] rpl::producer<QString> memberRequests() const;
	[[nodiscard]] rpl::producer<QString> chatRequests() const;
	[[nodiscard]] rpl::producer<> commonGroupsRequests() const;
	// The chat's colors, from Color on the open chat's profile.
	[[nodiscard]] rpl::producer<> colorRequests() const;
	[[nodiscard]] rpl::producer<> deleteChatRequests() const;

private:
	void setupCover(bool chatOpen);
	void refresh();
	void addDetails();
	void addMedia();
	void addMembers();
	void showMemberMenu(const QString &member, QPoint position);
	void showInvitedMenu(const QString &invited, QPoint position);
	void showRequestMenu(const QString &member, QPoint position);
	void addActions();
	void addGroupActions();
	[[nodiscard]] not_null<Ui::VerticalLayout*> addCard();
	void finishCard(not_null<Ui::VerticalLayout*> card);
	void confirmBlock(bool blocked);
	void confirmReportSpam();
	void showMuteMenu();
	void showTimerMenu();

	const not_null<Data::Session*> _session;
	const QString _id;
	const Fn<void(object_ptr<Ui::BoxContent>)> _showBox;
	Data::ConversationInfo _info;
	int _timer = 0;
	Data::VerifiedState _verified = Data::VerifiedState::Default;
	bool _blocked = false;
	bool _ended = false;
	bool _archived = false;
	not_null<Ui::VerticalLayout*> _sections;
	base::unique_qptr<Ui::PopupMenu> _menu;

	rpl::event_stream<Data::MediaKind> _mediaRequests;
	rpl::event_stream<QString> _memberRequests;
	rpl::event_stream<QString> _chatRequests;
	rpl::event_stream<> _commonGroupsRequests;
	rpl::event_stream<> _colorRequests;
	rpl::event_stream<> _deleteChatRequests;

};

} // namespace Info
