// This file is part of Shingo, a native Signal client.
#include "media/media_viewer.h"

#include "base/event_filter.h"
#include "data/data_session.h"
#include "media/media_files.h"
#include "media/media_player.h"
#include "ui/format.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/widgets/buttons.h"

#include <QtCore/QBuffer>
#include <QtCore/QDateTime>
#include <QtCore/QDir>
#include <QtCore/QFileInfo>
#include <QtCore/QStandardPaths>
#include <QtGui/QImageReader>
#include <QtMultimedia/QAudioOutput>
#include <QtMultimedia/QMediaPlayer>
#include <QtMultimedia/QVideoFrame>
#include <QtMultimedia/QVideoSink>
#include <QtWidgets/QFileDialog>
#include "styles/palette.h"
#include "styles/style_media.h"

namespace Media {
namespace {

constexpr auto kShowDuration = crl::time(150);

// The arrow keys move a video this far.
constexpr auto kSeekStep = crl::time(5000);

// The time texts take the room of this one, so the bar doesn't move.
constexpr auto kTimeRoom = crl::time(10 * 60 * 1000);

[[nodiscard]] QImage DecodeImage(QByteArray data) {
	auto buffer = QBuffer(&data);
	auto reader = QImageReader(&buffer);
	reader.setAutoTransform(true);
	return reader.read();
}

[[nodiscard]] QImage ReadImage(const QString &path) {
	return DecodeImage(ReadFile(path));
}

} // namespace

Viewer::Viewer(
	QWidget *parent,
	not_null<Data::Session*> session,
	Data::MediaGallery gallery,
	QByteArray viewOnce)
: RpWidget(parent)
, _session(session)
, _items(std::move(gallery.items))
, _viewOnce(std::move(viewOnce))
, _previousFocus(parent->window()->focusWidget())
, _save(Ui::CreateChild<Ui::IconButton>(this, st::mediaviewSave))
, _close(Ui::CreateChild<Ui::IconButton>(this, st::mediaviewClose))
, _previous(Ui::CreateChild<Ui::IconButton>(this, st::mediaviewPrevious))
, _next(Ui::CreateChild<Ui::IconButton>(this, st::mediaviewNext))
, _play(Ui::CreateChild<Ui::IconButton>(this, st::mediaviewPlayButton))
, _mute(Ui::CreateChild<Ui::IconButton>(this, st::mediaviewVolumeButton)) {
	Expects(!_items.empty());

	_save->setClickedCallback([=] { save(); });
	_close->setClickedCallback([=] { close(); });
	_previous->setClickedCallback([=] { showItem(_index - 1); });
	_next->setClickedCallback([=] { showItem(_index + 1); });
	_play->setClickedCallback([=] { togglePlayback(); });
	_mute->setClickedCallback([=] { toggleMute(); });
	_index = std::clamp(gallery.index, 0, int(_items.size()) - 1);
	_attachment = _items[_index];
	_save->setVisible(_viewOnce.isEmpty());

	base::install_event_filter(this, parent, [=](not_null<QEvent*> e) {
		if (e->type() == QEvent::Resize) {
			updateGeometry();
		}
		return base::EventFilterResult::Continue;
	});
	showItem(_index);

	setMouseTracking(true);
	setFocusPolicy(Qt::StrongFocus);
	show();
	raise();
	setFocus();
	_shown.start([=] { update(); }, 0., 1., kShowDuration);
}

Viewer::~Viewer() {
	if (_player) {
		_player->stop();
	}
}

bool Viewer::controlled() const {
	return _attachment.video()
		&& (_attachment.kind != Data::AttachmentKind::Gif);
}

void Viewer::showItem(int index) {
	if (index < 0 || index >= int(_items.size())) {
		return;
	}
	++_generation;
	clearPlayer();
	_index = index;
	_attachment = _items[index];
	_image = QImage();
	_position = _duration = 0;
	_playing = _ended = _seeking = false;
	_play->setIconOverride(nullptr, nullptr);
	_mute->setIconOverride(nullptr, nullptr);
	_play->setVisible(controlled());
	_mute->setVisible(controlled());
	_previous->setVisible(_index > 0);
	_next->setVisible(_index + 1 < int(_items.size()));
	updateGeometry();
	load();
	update();
}

void Viewer::clearPlayer() {
	if (_player) {
		_player->stop();
	}
	_player = nullptr;
	_sink = nullptr;
	_output = nullptr;
	_buffer = nullptr;
}

void Viewer::updateGeometry() {
	setGeometry(parentWidget()->rect());
	_close->moveToRight(0, 0);
	_save->moveToRight(_close->width(), 0);
	const auto middle = (height() - _previous->height()) / 2;
	_previous->moveToLeft(0, middle);
	_next->moveToRight(0, middle);
	if (controlled()) {
		const auto controls = controlsRect();
		const auto &padding = st::mediaviewControlsPadding;
		_play->moveToLeft(
			controls.x() + padding.left(),
			controls.y() + (controls.height() - _play->height()) / 2);
		_mute->moveToLeft(
			controls.x() + controls.width() - padding.right() - _mute->width(),
			controls.y() + (controls.height() - _mute->height()) / 2);
	}
}

void Viewer::load() {
	const auto weak = base::make_weak(this);
	const auto generation = _generation;
	const auto current = [=] {
		return weak && (_generation == generation);
	};
	if (!_viewOnce.isEmpty()) {
		if (_attachment.video()) {
			play(_viewOnce);
			return;
		}
		crl::async([=, data = _viewOnce] {
			auto image = DecodeImage(data);
			crl::on_main(weak, [=, image = std::move(image)]() mutable {
				if (current()) {
					_image = std::move(image);
					update();
				}
			});
		});
		return;
	}
	if (!_attachment.video()) {
		const auto path = _attachment.path;
		crl::async([=] {
			auto image = ReadImage(path);
			crl::on_main(weak, [=, image = std::move(image)]() mutable {
				if (current()) {
					_image = std::move(image);
					update();
				}
			});
		});
		return;
	}
	// The first frame we kept shows until the video's own come.
	if (const auto thumbnail = _attachment.thumbnail; !thumbnail.isEmpty()) {
		crl::async([=] {
			auto image = ReadImage(thumbnail);
			crl::on_main(weak, [=, image = std::move(image)]() mutable {
				if (current() && _image.isNull()) {
					_image = std::move(image);
					update();
				}
			});
		});
	}
	const auto path = _attachment.path;
	crl::async([=] {
		auto data = ReadFile(path);
		crl::on_main(weak, [=, data = std::move(data)]() mutable {
			if (current()) {
				play(std::move(data));
			}
		});
	});
}

void Viewer::play(QByteArray data) {
	if (data.isEmpty()) {
		return;
	}
	_buffer = std::make_unique<QBuffer>();
	_buffer->setData(std::move(data));
	_buffer->open(QIODevice::ReadOnly);
	_sink = std::make_unique<QVideoSink>();
	_player = std::make_unique<QMediaPlayer>();
	if (controlled()) {
		_output = std::make_unique<QAudioOutput>();
		_player->setAudioOutput(_output.get());
	} else {
		_player->setLoops(QMediaPlayer::Infinite);
	}
	_player->setVideoSink(_sink.get());

	QObject::connect(
		_sink.get(),
		&QVideoSink::videoFrameChanged,
		[=](const QVideoFrame &frame) {
			if (frame.isValid()) {
				auto image = frame.toImage();
				if (!image.isNull()) {
					_image = std::move(image);
					update();
				}
			}
		});
	QObject::connect(
		_player.get(),
		&QMediaPlayer::positionChanged,
		[=](qint64 position) {
			if (!_seeking) {
				_position = position;
				update(controlsRect());
			}
		});
	QObject::connect(
		_player.get(),
		&QMediaPlayer::durationChanged,
		[=](qint64 duration) {
			_duration = duration;
			update(controlsRect());
		});
	QObject::connect(
		_player.get(),
		&QMediaPlayer::playbackStateChanged,
		[=](QMediaPlayer::PlaybackState state) {
			_playing = (state == QMediaPlayer::PlayingState);
			updatePlayIcon();
		});
	QObject::connect(
		_player.get(),
		&QMediaPlayer::mediaStatusChanged,
		[=](QMediaPlayer::MediaStatus status) {
			if (status == QMediaPlayer::EndOfMedia) {
				_ended = true;
				_position = _duration;
				update(controlsRect());
			}
		});
	QObject::connect(
		_player.get(),
		&QMediaPlayer::errorOccurred,
		[=](QMediaPlayer::Error error, const QString &text) {
			if (error != QMediaPlayer::NoError) {
				qWarning() << "Video player:" << text;
			}
		});
	_player->setSourceDevice(_buffer.get());
	if (controlled()) {
		// One thing plays sound at a time.
		_session->audio().pause();
	}
	_player->play();
}

void Viewer::updatePlayIcon() {
	_play->setIconOverride(
		_playing ? &st::mediaviewPauseIcon : nullptr,
		_playing ? &st::mediaviewPauseIconOver : nullptr);
}

void Viewer::togglePlayback() {
	if (!_player) {
		return;
	} else if (_playing) {
		_player->pause();
		return;
	}
	if (_ended) {
		_ended = false;
		_player->setPosition(0);
	}
	_session->audio().pause();
	_player->play();
}

void Viewer::seekBy(crl::time delta) {
	if (!_player || _duration <= 0) {
		return;
	}
	const auto position = std::clamp(
		crl::time(_player->position()) + delta,
		crl::time(0),
		_duration);
	_ended = _ended && (delta >= 0);
	_player->setPosition(position);
	_position = position;
	update(controlsRect());
}

void Viewer::seekTo(int x) {
	if (!_player || _duration <= 0) {
		return;
	}
	const auto bar = seekRect();
	const auto progress = std::clamp(
		(x - bar.x()) / float64(std::max(bar.width(), 1)),
		0.,
		1.);
	_ended = false;
	_position = crl::time(_duration * progress);
	_player->setPosition(_position);
	update(controlsRect());
}

void Viewer::toggleMute() {
	if (!_output) {
		return;
	}
	const auto muted = !_output->isMuted();
	_output->setMuted(muted);
	_mute->setIconOverride(
		muted ? &st::mediaviewVolumeOffIcon : nullptr,
		muted ? &st::mediaviewVolumeOffIconOver : nullptr);
}

void Viewer::save() {
	if (!_viewOnce.isEmpty()) {
		return;
	}
	const auto info = QFileInfo(_attachment.path);
	const auto name = u"shingo_"_q
		+ QDateTime::currentDateTime().toString(u"yyyy-MM-dd_HH-mm-ss"_q)
		+ (info.suffix().isEmpty() ? QString() : ('.' + info.suffix()));
	const auto video = _attachment.video();
	const auto target = QFileDialog::getSaveFileName(
		window(),
		video ? u"Save Video"_q : u"Save Image"_q,
		QDir(QStandardPaths::writableLocation(video
			? QStandardPaths::MoviesLocation
			: QStandardPaths::PicturesLocation)).filePath(name));
	if (!target.isEmpty()) {
		Media::SaveFile(_attachment.path, target);
	}
}

void Viewer::close() {
	if (_closing) {
		return;
	}
	_closing = true;
	if (_previousFocus) {
		_previousFocus->setFocus();
	}
	if (_player) {
		_player->pause();
	}
	_shown.start([=] {
		update();
		if (!_shown.animating()) {
			deleteLater();
		}
	}, 1., 0., kShowDuration);
}

QRect Viewer::controlsRect() const {
	const auto &size = st::mediaviewControlsSize;
	const auto &padding = st::mediaviewPadding;
	const auto available = width() - padding.left() - padding.right();
	const auto controlsWidth = std::min(size.width(), available);
	return QRect(
		(width() - controlsWidth) / 2,
		height() - st::mediaviewControlsBottom - size.height(),
		controlsWidth,
		size.height());
}

QRect Viewer::seekRect() const {
	if (!controlled()) {
		return QRect();
	}
	const auto controls = controlsRect();
	const auto &padding = st::mediaviewControlsPadding;
	const auto skip = st::mediaviewControlsSkip;
	const auto time = st::mediaviewTimeFont->width(
		Ui::FormatPlaybackTime(std::max(_duration, kTimeRoom)));
	const auto left = controls.x()
		+ padding.left()
		+ _play->width()
		+ skip
		+ time
		+ skip;
	const auto right = controls.x()
		+ controls.width()
		- padding.right()
		- _mute->width()
		- skip
		- time
		- skip;
	return QRect(
		left,
		controls.y(),
		std::max(right - left, 0),
		controls.height());
}

QRect Viewer::contentRect() const {
	auto area = rect().marginsRemoved(st::mediaviewPadding);
	if (controlled()) {
		area.setBottom(controlsRect().y() - st::mediaviewControlsBottom);
	}
	if (_image.isNull()) {
		return area;
	}
	auto size = QSizeF(_image.size());
	if (_attachment.video()) {
		// Videos fill the room they have; photos show at their size.
		size.scale(QSizeF(area.size()), Qt::KeepAspectRatio);
	} else {
		size /= style::DevicePixelRatio();
		if (size.width() > area.width() || size.height() > area.height()) {
			size.scale(QSizeF(area.size()), Qt::KeepAspectRatio);
		}
	}
	return QRect(
		area.x() + int(area.width() - size.width()) / 2,
		area.y() + int(area.height() - size.height()) / 2,
		int(size.width()),
		int(size.height()));
}

void Viewer::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	p.setOpacity(_shown.value(_closing ? 0. : 1.));
	p.fillRect(rect(), st::mediaviewBg);
	if (!_image.isNull()) {
		auto hq = PainterHighQualityEnabler(p);
		p.drawImage(contentRect(), _image);
	}
	if (controlled()) {
		paintControls(p);
	}
	if (_items.size() > 1) {
		p.setFont(st::mediaviewCounterFont);
		p.setPen(st::mediaviewControlFg);
		p.drawText(
			st::mediaviewCounterPosition,
			u"%1 of %2"_q.arg(_index + 1).arg(_items.size()));
	}
}

void Viewer::paintControls(QPainter &p) {
	const auto controls = controlsRect();
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(st::mediaviewControlBg);
		p.drawRoundedRect(
			controls,
			st::mediaviewControlsRadius,
			st::mediaviewControlsRadius);
	}
	const auto bar = seekRect();
	const auto &font = st::mediaviewTimeFont;
	const auto skip = st::mediaviewControlsSkip;
	const auto time = font->width(
		Ui::FormatPlaybackTime(std::max(_duration, kTimeRoom)));
	p.setFont(font);
	p.setPen(st::mediaviewPlaybackProgressFg);
	p.drawText(
		QRect(bar.x() - skip - time, bar.y(), time, bar.height()),
		Ui::FormatPlaybackTime(_position),
		QTextOption(Qt::AlignRight | Qt::AlignVCenter));
	p.drawText(
		QRect(bar.x() + bar.width() + skip, bar.y(), time, bar.height()),
		Ui::FormatPlaybackTime(_duration),
		QTextOption(Qt::AlignLeft | Qt::AlignVCenter));

	const auto progress = (_duration > 0)
		? std::clamp(_position / float64(_duration), 0., 1.)
		: 0.;
	const auto height = st::mediaviewSeekHeight;
	const auto line = QRectF(
		bar.x(),
		bar.y() + (bar.height() - height) / 2.,
		bar.width(),
		height);
	auto hq = PainterHighQualityEnabler(p);
	p.setPen(Qt::NoPen);
	p.setBrush(st::mediaviewPlaybackInactiveOver);
	p.drawRoundedRect(line, height / 2., height / 2.);
	p.setBrush(st::mediaviewPlaybackActive);
	p.drawRoundedRect(
		QRectF(line.x(), line.y(), line.width() * progress, height),
		height / 2.,
		height / 2.);
	const auto knob = st::mediaviewSeekKnob;
	p.setBrush(st::mediaviewPlaybackActiveOver);
	p.drawEllipse(QRectF(
		line.x() + line.width() * progress - knob / 2.,
		line.center().y() - knob / 2.,
		knob,
		knob));
}

void Viewer::keyPressEvent(QKeyEvent *e) {
	const auto key = e->key();
	if (key == Qt::Key_Escape) {
		close();
	} else if (e->matches(QKeySequence::Save)) {
		save();
	} else if ((key == Qt::Key_Left || key == Qt::Key_Right)
		&& _items.size() > 1) {
		// Like Signal-Desktop's lightbox, the arrows go through the album.
		showItem(_index + ((key == Qt::Key_Left) ? -1 : 1));
	} else if (!controlled()) {
		return;
	} else if (key == Qt::Key_Space || key == Qt::Key_K) {
		togglePlayback();
	} else if (key == Qt::Key_Left) {
		seekBy(-kSeekStep);
	} else if (key == Qt::Key_Right) {
		seekBy(kSeekStep);
	}
}

void Viewer::mousePressEvent(QMouseEvent *e) {
	if (e->button() == Qt::LeftButton
		&& controlled()
		&& seekRect().contains(e->pos())) {
		_seeking = true;
		seekTo(e->pos().x());
	}
}

void Viewer::mouseMoveEvent(QMouseEvent *e) {
	if (_seeking) {
		seekTo(e->pos().x());
		return;
	}
	const auto pointer = controlled()
		&& (seekRect().contains(e->pos())
			|| contentRect().contains(e->pos()));
	setCursor(pointer ? style::cur_pointer : style::cur_default);
}

void Viewer::mouseReleaseEvent(QMouseEvent *e) {
	if (e->button() != Qt::LeftButton) {
		return;
	} else if (std::exchange(_seeking, false)) {
		return;
	} else if (controlled()) {
		// The video pauses and plays on a click; the controls are theirs.
		if (contentRect().contains(e->pos())) {
			togglePlayback();
			return;
		} else if (controlsRect().contains(e->pos())) {
			return;
		}
	}
	close();
}

} // namespace Media
