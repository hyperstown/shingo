// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"
#include "ui/rp_widget.h"

namespace Data {
class Session;
} // namespace Data

namespace Info {

// People or groups with their userpics, like the members of a group or
// the groups in common with someone, Telegram's way.
class PeerList final : public Ui::RpWidget {
public:
	// Group rows show how many members they have; `admin` marks members.
	PeerList(
		QWidget *parent,
		not_null<Data::Session*> session,
		std::vector<Data::GroupMember> rows);

	// Instead of the phone number or member count under a name.
	void setStatus(Fn<QString(const QString &id)> status);

	// Never us.
	[[nodiscard]] rpl::producer<QString> clicks() const;
	// A right click on a row: whose, and where.
	struct MenuRequest {
		QString id;
		QPoint globalPosition;
	};
	[[nodiscard]] rpl::producer<MenuRequest> menuRequests() const;

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void contextMenuEvent(QContextMenuEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	[[nodiscard]] int indexAt(QPoint position) const;
	[[nodiscard]] QString status(const QString &id, const QString &name) const;
	void select(int index);

	const not_null<Data::Session*> _session;
	const std::vector<Data::GroupMember> _rows;
	Fn<QString(const QString &id)> _status;
	int _selected = -1;
	int _pressed = -1;
	rpl::event_stream<QString> _clicks;
	rpl::event_stream<MenuRequest> _menuRequests;

};

} // namespace Info
