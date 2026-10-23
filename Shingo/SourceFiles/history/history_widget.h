// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"
#include "ui/rp_widget.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class FlatLabel;
class IconButton;
class InputField;
class ScrollArea;
} // namespace Ui

namespace History {

class ListWidget;

// The right column: one conversation with its composer.
class Widget final : public Ui::RpWidget {
public:
	Widget(QWidget *parent, not_null<Data::Session*> session);

	void showConversation(const QString &id);

protected:
	void paintEvent(QPaintEvent *e) override;
	void dragEnterEvent(QDragEnterEvent *e) override;
	void dragMoveEvent(QDragMoveEvent *e) override;
	void dropEvent(QDropEvent *e) override;

private:
	void setupTopBar();
	void setupComposer();
	void updateGeometry();
	void updateTitle();
	[[nodiscard]] bool canSend() const;
	void send();
	void chooseFiles();
	void sendFiles(Fn<std::vector<Data::OutgoingFile>()> prepare);
	[[nodiscard]] bool sendMimeData(not_null<const QMimeData*> data);
	void showMedia(const Data::Attachment &attachment);
	void markRead();
	void paintEmpty(QPainter &p);
	[[nodiscard]] int composerHeight() const;

	const not_null<Data::Session*> _session;
	QString _id;

	not_null<Ui::RpWidget*> _topBar;
	not_null<Ui::FlatLabel*> _title;
	not_null<Ui::FlatLabel*> _status;
	not_null<Ui::ScrollArea*> _scroll;
	ListWidget *_list = nullptr;
	not_null<Ui::RpWidget*> _composer;
	not_null<Ui::IconButton*> _attach;
	not_null<Ui::InputField*> _field;
	not_null<Ui::IconButton*> _send;

	QImage _background;

};

} // namespace History
