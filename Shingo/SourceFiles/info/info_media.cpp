// This file is part of Shingo, a native Signal client.
#include "info/info_media.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "info/info_load_when_seen.h"
#include "media/media_files.h"
#include "media/media_player.h"
#include "media/media_probe.h"
#include "ui/blurhash.h"
#include "ui/format.h"
#include "ui/painter.h"

#include <QtCore/QBuffer>
#include <QtGui/QDesktopServices>
#include <QtGui/QImageReader>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_info.h"

namespace Info {
namespace {

// Blur hashes are smooth, so a few pixels are enough to scale up.
constexpr auto kBlurHashSize = 32;

[[nodiscard]] QString EmptyText(Data::MediaKind kind) {
	using Kind = Data::MediaKind;
	switch (kind) {
	case Kind::Photos: return u"No photos here yet"_q;
	case Kind::Videos: return u"No videos here yet"_q;
	case Kind::Files: return u"No files here yet"_q;
	case Kind::Voice: return u"No voice messages here yet"_q;
	}
	Unexpected("Kind in EmptyText.");
}

// The image cut to a square of `size` device pixels from its middle.
[[nodiscard]] QImage CropSquare(QImage image, int size) {
	if (image.isNull()) {
		return image;
	}
	image = image.scaled(
		size,
		size,
		Qt::KeepAspectRatioByExpanding,
		Qt::SmoothTransformation);
	return image.copy(
		(image.width() - size) / 2,
		(image.height() - size) / 2,
		size,
		size);
}

[[nodiscard]] QImage ReadSquare(const QString &path, int size) {
	auto data = Media::ReadFile(path);
	auto buffer = QBuffer(&data);
	auto reader = QImageReader(&buffer);
	reader.setAutoTransform(true);
	const auto original = reader.size();
	if (original.isValid()) {
		reader.setScaledSize(original.scaled(
			size,
			size,
			Qt::KeepAspectRatioByExpanding));
	}
	return CropSquare(reader.read(), size);
}

} // namespace

MediaWidget::MediaWidget(
	QWidget *parent,
	not_null<Data::Session*> session,
	const QString &conversationId,
	Data::MediaKind kind)
: RpWidget(parent)
, _session(session)
, _id(conversationId)
, _kind(kind) {
	setMouseTracking(true);

	const auto service = _session->service();
	service->mediaLoaded(
	) | rpl::filter([=](const Data::SharedMedia &media) {
		return (media.conversationId == _id) && (media.kind == _kind);
	}) | rpl::on_next([=](Data::SharedMedia &&media) {
		_items = std::move(media.items);
		_loaded = true;
		resizeToWidth(width());
		update();
	}, lifetime());

	const auto reload = LoadWhenSeen(this, service, [=] {
		service->loadMedia(_id, _kind);
	});
	rpl::merge(
		service->messageAdded(),
		service->messageUpdated()
	) | rpl::filter([=](const Data::Message &message) {
		return (message.conversationId == _id);
	}) | rpl::on_next(reload, lifetime());
	service->messageRemoved(
	) | rpl::filter([=](const Data::MessageRemoved &removed) {
		return (removed.conversationId == _id);
	}) | rpl::on_next(reload, lifetime());
	service->loadMedia(_id, _kind);

	_session->audio().updates(
	) | rpl::filter([=] {
		return (_kind == Data::MediaKind::Voice)
			|| (_kind == Data::MediaKind::Files);
	}) | rpl::on_next([=] {
		update();
	}, lifetime());
}

rpl::producer<Data::MediaGallery> MediaWidget::openRequests() const {
	return _openRequests.events();
}

bool MediaWidget::grid() const {
	return (_kind == Data::MediaKind::Photos)
		|| (_kind == Data::MediaKind::Videos);
}

int MediaWidget::columns() const {
	const auto skip = st::infoMediaGridSkip;
	return std::max(
		(width() + skip) / (st::infoMediaGridMinSize + skip),
		st::infoMediaGridColumnsMin);
}

int MediaWidget::cellSize() const {
	const auto count = columns();
	return std::max(
		(width() - (count - 1) * st::infoMediaGridSkip) / count,
		1);
}

QRect MediaWidget::itemRect(int index) const {
	const auto top = st::infoMediaPadding.top();
	if (!grid()) {
		const auto height = st::infoMediaFileHeight;
		return QRect(0, top + index * height, width(), height);
	}
	const auto count = columns();
	const auto size = cellSize();
	const auto skip = st::infoMediaGridSkip;
	return QRect(
		(index % count) * (size + skip),
		top + (index / count) * (size + skip),
		size,
		size);
}

int MediaWidget::indexAt(QPoint position) const {
	if (_items.empty()) {
		return -1;
	}
	const auto top = st::infoMediaPadding.top();
	auto index = -1;
	if (grid()) {
		const auto skip = st::infoMediaGridSkip;
		const auto step = cellSize() + skip;
		const auto column = position.x() / step;
		const auto row = (position.y() - top) / step;
		if (position.y() >= top && column < columns()) {
			index = row * columns() + column;
		}
	} else if (position.y() >= top) {
		index = (position.y() - top) / st::infoMediaFileHeight;
	}
	return (index >= 0
		&& index < int(_items.size())
		&& itemRect(index).contains(position))
		? index
		: -1;
}

int MediaWidget::resizeGetHeight(int newWidth) {
	const auto &padding = st::infoMediaPadding;
	if (_items.empty()) {
		return st::infoMediaEmptyTop * 2 + st::normalFont->height;
	} else if (!grid()) {
		return padding.top()
			+ int(_items.size()) * st::infoMediaFileHeight
			+ padding.bottom();
	}
	const auto skip = st::infoMediaGridSkip;
	const auto count = std::max(
		(newWidth + skip) / (st::infoMediaGridMinSize + skip),
		st::infoMediaGridColumnsMin);
	const auto size = std::max((newWidth - (count - 1) * skip) / count, 1);
	const auto rows = (int(_items.size()) + count - 1) / count;
	return padding.top() + rows * size + (rows - 1) * skip + padding.bottom();
}

void MediaWidget::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	const auto clip = e->rect();
	if (_items.empty()) {
		if (_loaded) {
			p.setFont(st::normalFont);
			p.setPen(st::windowSubTextFg);
			p.drawText(
				QRect(0, st::infoMediaEmptyTop, width(), st::normalFont->height),
				EmptyText(_kind),
				style::al_top);
		}
		return;
	}
	for (auto i = 0, count = int(_items.size()); i != count; ++i) {
		const auto rect = itemRect(i);
		if (rect.top() > clip.bottom()) {
			break;
		} else if (!rect.intersects(clip)) {
			continue;
		}
		if (grid()) {
			paintCell(p, _items[i], rect);
		} else {
			paintFile(p, _items[i], rect, (i == _selected));
		}
	}
}

const QPixmap &MediaWidget::thumbnail(
		const Data::Attachment &attachment,
		int size) {
	const auto ratio = style::DevicePixelRatio();
	const auto ready = (attachment.state == Data::AttachmentState::Ready);
	// A video shows a picture of its first frame, once we made one.
	const auto source = !ready
		? QString()
		: attachment.video()
		? attachment.thumbnail
		: attachment.path;
	auto &cached = _thumbnails[attachment.id];
	if (!cached.pixmap.isNull()
		&& cached.source == source
		&& cached.pixmap.width() == size * ratio) {
		return cached.pixmap;
	}
	auto image = QImage();
	if (!source.isEmpty()) {
		image = ReadSquare(source, size * ratio);
	}
	if (image.isNull() && !attachment.blurHash.isEmpty()) {
		image = CropSquare(
			Ui::DecodeBlurHash(
				attachment.blurHash,
				QSize(kBlurHashSize, kBlurHashSize)),
			size * ratio);
	}
	if (image.isNull()) {
		image = QImage(
			QSize(size, size) * ratio,
			QImage::Format_ARGB32_Premultiplied);
		image.fill(st::windowBgOver->c);
	}
	image.setDevicePixelRatio(ratio);
	cached = Thumbnail{
		.pixmap = QPixmap::fromImage(std::move(image)),
		.source = source,
	};
	return cached.pixmap;
}

void MediaWidget::paintCell(
		Painter &p,
		const Data::MediaItem &item,
		QRect rect) {
	const auto &attachment = item.attachment;
	if (Media::Prober::Wanted(attachment)) {
		_session->prober().request(attachment);
	}
	p.drawPixmap(rect.topLeft(), thumbnail(attachment, rect.width()));
	const auto ready = (attachment.state == Data::AttachmentState::Ready);
	if (ready && !attachment.video()) {
		return;
	}
	const auto size = st::infoMediaGridPlaySize;
	const auto circle = QRect(
		rect.x() + (rect.width() - size) / 2,
		rect.y() + (rect.height() - size) / 2,
		size,
		size);
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(st::msgDateImgBg);
		p.drawEllipse(circle);
	}
	const auto &icon = (ready || attachment.loading())
		? st::infoMediaPlay
		: st::infoMediaFileDownload;
	icon.paintInCenter(p, circle, st::msgDateImgFg->c);
}

void MediaWidget::paintFile(
		Painter &p,
		const Data::MediaItem &item,
		QRect rect,
		bool selected) {
	const auto &attachment = item.attachment;
	if (selected) {
		p.fillRect(rect, st::windowBgOver);
	}
	const auto size = st::infoMediaFileIconSize;
	const auto circle = QRect(
		rect.topLeft() + st::infoMediaFileIconPosition,
		QSize(size, size));
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(st::msgFileInBg);
		p.drawEllipse(circle);
	}
	const auto ready = (attachment.state == Data::AttachmentState::Ready);
	const auto &audio = _session->audio().state();
	const auto active = (audio.attachmentId == attachment.id);
	const auto &icon = !ready
		? st::infoMediaFileDownload
		: (active && audio.playing)
		? st::infoMediaPause
		: attachment.audio()
		? st::infoMediaPlay
		: st::infoMediaFileDocument;
	icon.paintInCenter(p, circle);

	const auto left = rect.x() + st::infoMediaFileNamePosition.x();
	const auto available = std::max(
		rect.width() - (left - rect.x()) - st::infoMediaFileRight,
		0);
	const auto name = (_kind == Data::MediaKind::Voice)
		? u"Voice message"_q
		: attachment.fileName.isEmpty()
		? u"File"_q
		: attachment.fileName;
	p.setFont(st::semiboldFont);
	p.setPen(st::windowBoldFg);
	p.drawTextLeft(
		left,
		rect.y() + st::infoMediaFileNamePosition.y(),
		width(),
		st::semiboldFont->elided(name, available));

	const auto status = (active && audio.duration > 0)
		? (Ui::FormatPlaybackTime(audio.position)
			+ u" / "_q
			+ Ui::FormatPlaybackTime(audio.duration))
		: ((ready && attachment.duration > 0.)
			? Ui::FormatPlaybackTime(crl::time(attachment.duration * 1000.))
			: Ui::FormatSize(int64(attachment.size)))
			+ u" \u00B7 "_q
			+ Ui::FormatDialogDate(item.sentAt);
	p.setFont(st::normalFont);
	p.setPen(st::windowSubTextFg);
	p.drawTextLeft(
		left,
		rect.y() + st::infoMediaFileStatusPosition.y(),
		width(),
		st::normalFont->elided(status, available));
}

void MediaWidget::activate(const Data::MediaItem &item) {
	using State = Data::AttachmentState;
	const auto &attachment = item.attachment;
	switch (attachment.state) {
	case State::Ready:
		if (attachment.shownInline()) {
			auto gallery = Data::MediaGallery();
			for (const auto &item : _items) {
				const auto &shown = item.attachment;
				if (shown.shownInline()
					&& shown.state == State::Ready
					&& !shown.path.isEmpty()) {
					if (shown.id == attachment.id) {
						gallery.index = int(gallery.items.size());
					}
					gallery.items.push_back(shown);
				}
			}
			_openRequests.fire(std::move(gallery));
		} else if (attachment.audio() && !attachment.path.isEmpty()) {
			auto &player = _session->audio();
			const auto &state = player.state();
			if (state.attachmentId == attachment.id && state.playing) {
				player.pause();
			} else {
				// The core knows whether it was played already. Without
				// the chat, the next voice message doesn't follow, like
				// Signal-Desktop's media view.
				player.play(Data::Message{ .id = item.messageId }, attachment);
			}
		} else if (!attachment.path.isEmpty()) {
			Media::OpenFile(attachment.path, attachment.fileName);
		}
		break;
	case State::Pending:
	case State::Failed:
		_session->service()->downloadAttachment(attachment.id);
		break;
	default:
		break;
	}
}

void MediaWidget::select(int index) {
	if (_selected == index) {
		return;
	}
	if (!grid()) {
		if (_selected >= 0) {
			update(itemRect(_selected));
		}
		if (index >= 0) {
			update(itemRect(index));
		}
	}
	_selected = index;
	setCursor((index >= 0) ? style::cur_pointer : style::cur_default);
}

void MediaWidget::mouseMoveEvent(QMouseEvent *e) {
	select(indexAt(e->pos()));
}

void MediaWidget::mousePressEvent(QMouseEvent *e) {
	_pressed = (e->button() == Qt::LeftButton) ? indexAt(e->pos()) : -1;
}

void MediaWidget::mouseReleaseEvent(QMouseEvent *e) {
	const auto pressed = std::exchange(_pressed, -1);
	if (pressed >= 0 && pressed == indexAt(e->pos())) {
		activate(_items[pressed]);
	}
}

void MediaWidget::leaveEventHook(QEvent *e) {
	select(-1);
}

} // namespace Info
