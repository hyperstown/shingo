// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/weak_ptr.h"
#include "data/data_types.h"
#include "ui/effects/animations.h"
#include "ui/rp_widget.h"

class QAudioOutput;
class QBuffer;
class QMediaPlayer;
class QVideoSink;

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class IconButton;
} // namespace Ui

namespace Media {

// Photos and videos shown over the whole window, one at a time with
// arrows to the others of the album or list they're in. Closes on Escape
// or a click beside them, and deletes itself when closed. A video plays
// with controls under it; a GIF loops without them. A view-once photo or
// video comes read already, as `viewOnce`, and can't be saved.
class Viewer final : public Ui::RpWidget, public base::has_weak_ptr {
public:
	Viewer(
		QWidget *parent,
		not_null<Data::Session*> session,
		Data::MediaGallery gallery,
		QByteArray viewOnce = QByteArray());
	~Viewer();

	void close();

protected:
	void paintEvent(QPaintEvent *e) override;
	void keyPressEvent(QKeyEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;

private:
	void showItem(int index);
	void clearPlayer();
	void load();
	void play(QByteArray data);
	void save();
	void updateGeometry();
	void updatePlayIcon();
	void togglePlayback();
	void seekBy(crl::time delta);
	void seekTo(int x);
	void toggleMute();
	void paintControls(QPainter &p);
	[[nodiscard]] bool controlled() const;
	[[nodiscard]] QRect contentRect() const;
	[[nodiscard]] QRect controlsRect() const;
	[[nodiscard]] QRect seekRect() const;

	const not_null<Data::Session*> _session;
	const std::vector<Data::Attachment> _items;
	const QByteArray _viewOnce;
	int _index = 0;
	Data::Attachment _attachment;
	// Tells files read for an item no longer shown.
	int _generation = 0;
	// The photo, or the video's frame as it plays.
	QImage _image;
	// The player goes first, before what it plays from and to.
	std::unique_ptr<QBuffer> _buffer;
	std::unique_ptr<QAudioOutput> _output;
	std::unique_ptr<QVideoSink> _sink;
	std::unique_ptr<QMediaPlayer> _player;
	crl::time _position = 0;
	crl::time _duration = 0;
	bool _playing = false;
	bool _ended = false;
	bool _seeking = false;
	Ui::Animations::Simple _shown;
	bool _closing = false;
	const QPointer<QWidget> _previousFocus;
	not_null<Ui::IconButton*> _save;
	not_null<Ui::IconButton*> _close;
	not_null<Ui::IconButton*> _previous;
	not_null<Ui::IconButton*> _next;
	not_null<Ui::IconButton*> _play;
	not_null<Ui::IconButton*> _mute;

};

} // namespace Media
