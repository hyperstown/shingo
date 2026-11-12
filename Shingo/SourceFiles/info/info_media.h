// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"
#include "ui/rp_widget.h"

class Painter;

namespace Data {
class Session;
} // namespace Data

namespace Info {

// Media shared in a chat, newest first: photos and videos as a grid,
// files and voice messages as a list.
class MediaWidget final : public Ui::RpWidget {
public:
	MediaWidget(
		QWidget *parent,
		not_null<Data::Session*> session,
		const QString &conversationId,
		Data::MediaKind kind);

	// Photos and videos to show in the viewer, with the others shown
	// here to go through.
	[[nodiscard]] rpl::producer<Data::MediaGallery> openRequests() const;

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	struct Thumbnail {
		QPixmap pixmap;
		// The file it was made from, empty for a placeholder.
		QString source;
	};

	[[nodiscard]] bool grid() const;
	[[nodiscard]] int columns() const;
	[[nodiscard]] int cellSize() const;
	[[nodiscard]] QRect itemRect(int index) const;
	[[nodiscard]] int indexAt(QPoint position) const;
	void select(int index);
	void activate(const Data::MediaItem &item);
	void paintCell(Painter &p, const Data::MediaItem &item, QRect rect);
	void paintFile(
		Painter &p,
		const Data::MediaItem &item,
		QRect rect,
		bool selected);
	[[nodiscard]] const QPixmap &thumbnail(
		const Data::Attachment &attachment,
		int size);

	const not_null<Data::Session*> _session;
	const QString _id;
	const Data::MediaKind _kind;
	std::vector<Data::MediaItem> _items;
	bool _loaded = false;
	base::flat_map<int64, Thumbnail> _thumbnails;
	int _selected = -1;
	int _pressed = -1;
	rpl::event_stream<Data::MediaGallery> _openRequests;

};

} // namespace Info
