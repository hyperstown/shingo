// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/rp_widget.h"
#include "ui/text/text.h"

namespace Data {
class Session;
struct Conversation;
} // namespace Data

namespace Dialogs {

class List final : public Ui::RpWidget {
public:
	List(QWidget *parent, not_null<Data::Session*> session);

	void setActive(const QString &id);
	[[nodiscard]] rpl::producer<QString> chosen() const;

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	struct Row {
		QString id;
		bool group = false;
		bool self = false;
		Ui::Text::String name;
		QString author;
		QString media;
		Ui::Text::String preview;
		QString date;
		int unread = 0;
		bool muted = false;
	};

	void rebuild();
	void paintRow(Painter &p, const Row &row, int top, bool over, bool active);
	void updateOver(QPoint position);
	[[nodiscard]] int rowAt(QPoint position) const;
	void updateRow(int index);

	const not_null<Data::Session*> _session;
	std::vector<Row> _rows;
	QString _active;
	int _over = -1;
	int _pressed = -1;
	rpl::event_stream<QString> _chosen;

};

} // namespace Dialogs
