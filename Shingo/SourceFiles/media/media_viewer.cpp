// This file is part of Shingo, a native Signal client.
#include "media/media_viewer.h"

#include "base/event_filter.h"
#include "media/media_files.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/widgets/buttons.h"

#include <QtCore/QBuffer>
#include <QtCore/QDateTime>
#include <QtCore/QDir>
#include <QtCore/QFileInfo>
#include <QtCore/QStandardPaths>
#include <QtGui/QImageReader>
#include <QtWidgets/QFileDialog>
#include "styles/palette.h"
#include "styles/style_media.h"

namespace Media {
namespace {

constexpr auto kShowDuration = crl::time(150);

} // namespace

Viewer::Viewer(QWidget *parent, const Data::Attachment &attachment)
: RpWidget(parent)
, _attachment(attachment)
, _save(Ui::CreateChild<Ui::IconButton>(this, st::mediaviewSave))
, _close(Ui::CreateChild<Ui::IconButton>(this, st::mediaviewClose)) {
	_save->setClickedCallback([=] { save(); });
	_close->setClickedCallback([=] { close(); });

	base::install_event_filter(this, parent, [=](not_null<QEvent*> e) {
		if (e->type() == QEvent::Resize) {
			updateGeometry();
		}
		return base::EventFilterResult::Continue;
	});
	updateGeometry();
	load();

	setFocusPolicy(Qt::StrongFocus);
	show();
	raise();
	setFocus();
	_shown.start([=] { update(); }, 0., 1., kShowDuration);
}

void Viewer::updateGeometry() {
	setGeometry(parentWidget()->rect());
	_close->moveToRight(0, 0);
	_save->moveToRight(_close->width(), 0);
}

void Viewer::load() {
	const auto path = _attachment.path;
	crl::async([=, weak = base::make_weak(this)] {
		auto data = Media::ReadFile(path);
		auto buffer = QBuffer(&data);
		auto reader = QImageReader(&buffer);
		reader.setAutoTransform(true);
		auto image = reader.read();
		crl::on_main(weak, [=, image = std::move(image)]() mutable {
			_image = std::move(image);
			update();
		});
	});
}

void Viewer::save() {
	const auto info = QFileInfo(_attachment.path);
	const auto name = u"shingo_"_q
		+ QDateTime::currentDateTime().toString(u"yyyy-MM-dd_HH-mm-ss"_q)
		+ (info.suffix().isEmpty() ? QString() : ('.' + info.suffix()));
	const auto target = QFileDialog::getSaveFileName(
		window(),
		u"Save Image"_q,
		QDir(QStandardPaths::writableLocation(
			QStandardPaths::PicturesLocation)).filePath(name));
	if (!target.isEmpty()) {
		Media::SaveFile(_attachment.path, target);
	}
}

void Viewer::close() {
	if (_closing) {
		return;
	}
	_closing = true;
	_shown.start([=] {
		update();
		if (!_shown.animating()) {
			deleteLater();
		}
	}, 1., 0., kShowDuration);
}

void Viewer::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	p.setOpacity(_shown.value(_closing ? 0. : 1.));
	p.fillRect(rect(), st::mediaviewBg);
	if (_image.isNull()) {
		return;
	}
	const auto area = rect().marginsRemoved(st::mediaviewPadding);
	const auto ratio = style::DevicePixelRatio();
	auto size = QSizeF(_image.size()) / ratio;
	if (size.width() > area.width() || size.height() > area.height()) {
		size.scale(QSizeF(area.size()), Qt::KeepAspectRatio);
	}
	const auto target = QRectF(
		area.x() + (area.width() - size.width()) / 2.,
		area.y() + (area.height() - size.height()) / 2.,
		size.width(),
		size.height());
	auto hq = PainterHighQualityEnabler(p);
	p.drawImage(target, _image);
}

void Viewer::keyPressEvent(QKeyEvent *e) {
	if (e->key() == Qt::Key_Escape) {
		close();
	} else if (e->matches(QKeySequence::Save)) {
		save();
	}
}

void Viewer::mouseReleaseEvent(QMouseEvent *e) {
	if (e->button() == Qt::LeftButton) {
		close();
	}
}

} // namespace Media
