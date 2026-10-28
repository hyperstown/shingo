// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/rp_widget.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class GenericBox;
class InputField;
} // namespace Ui

namespace Contacts {

struct PeerRow {
	QString id;
	QString name;
	QString status; // Under the name, like a phone number.
	bool self = false;
};

// People or chats to pick from, like Telegram's peer lists: one by a
// click, or several with checks.
class PeerList final : public Ui::RpWidget {
public:
	enum class Mode {
		Single,
		Multiple,
	};

	PeerList(
		QWidget *parent,
		not_null<Data::Session*> session,
		std::vector<PeerRow> rows,
		Mode mode,
		QString empty);

	// Shows the rows whose name or status has all the query's words.
	void setQuery(const QString &query);
	// The first row shown: chosen, or its check toggled.
	void chooseFirst();
	[[nodiscard]] rpl::producer<QString> chosen() const;
	[[nodiscard]] const std::vector<QString> &checked() const;
	[[nodiscard]] rpl::producer<int> checkedCountValue() const;

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	[[nodiscard]] int rowAt(QPoint position) const;
	void updateOver(QPoint position);
	void choose(const PeerRow &row);
	void paintPhoto(QPainter &p, const PeerRow &row, int top, bool checked);

	const not_null<Data::Session*> _session;
	const std::vector<PeerRow> _all;
	const Mode _mode;
	const QString _empty;
	std::vector<const PeerRow*> _shown;
	std::vector<QString> _checked;
	rpl::variable<int> _checkedCount = 0;
	int _over = -1;
	int _pressed = -1;
	rpl::event_stream<QString> _chosen;

};

// Telegram's search field pinned over a box's list.
[[nodiscard]] not_null<Ui::InputField*> AddSearchField(
	not_null<Ui::GenericBox*> box);

// Our contacts, sorted by name, with their numbers.
[[nodiscard]] std::vector<PeerRow> ContactRows(
	not_null<Data::Session*> session);

} // namespace Contacts
