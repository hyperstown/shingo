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

	// Never us.
	[[nodiscard]] rpl::producer<QString> clicks() const;

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	[[nodiscard]] int indexAt(QPoint position) const;
	[[nodiscard]] QString status(const QString &id, const QString &name) const;
	void select(int index);

	const not_null<Data::Session*> _session;
	const std::vector<Data::GroupMember> _rows;
	int _selected = -1;
	int _pressed = -1;
	rpl::event_stream<QString> _clicks;

};

} // namespace Info
