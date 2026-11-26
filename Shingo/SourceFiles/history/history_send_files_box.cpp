// This file is part of Shingo, a native Signal client.
#include "history/history_send_files_box.h"

#include "ui/format.h"
#include "ui/layers/generic_box.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/widgets/labels.h"

#include <QtCore/QFileInfo>
#include <QtGui/QImageReader>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_history.h"
#include "styles/style_layers.h"

namespace History {
namespace {

constexpr auto kGridColumns = 3;

[[nodiscard]] bool IsImage(const Data::OutgoingFile &file) {
	return file.contentType.startsWith(u"image/"_q)
		&& !file.dimensions.isEmpty();
}

// The file's picture filling `size`, cropped to its middle when `crop`.
[[nodiscard]] QImage LoadPreview(const QString &path, QSize size, bool crop) {
	const auto ratio = style::DevicePixelRatio();
	auto reader = QImageReader(path);
	reader.setAutoTransform(true);
	auto image = reader.read();
	if (image.isNull()) {
		return image;
	}
	const auto pixels = size * ratio;
	image = image.scaled(
		pixels,
		crop ? Qt::KeepAspectRatioByExpanding : Qt::KeepAspectRatio,
		Qt::SmoothTransformation);
	if (crop) {
		image = image.copy(
			(image.width() - pixels.width()) / 2,
			(image.height() - pixels.height()) / 2,
			pixels.width(),
			pixels.height());
	}
	image = image.convertToFormat(QImage::Format_ARGB32_Premultiplied);
	image.setDevicePixelRatio(ratio);
	return image;
}

[[nodiscard]] QString Title(const std::vector<Data::OutgoingFile> &files) {
	const auto count = int(files.size());
	if (ranges::all_of(files, IsImage)) {
		return (count == 1)
			? (files.front().contentType == u"image/gif"_q
				? u"Send GIF"_q
				: u"Send photo"_q)
			: u"Send %1 photos"_q.arg(count);
	}
	return (count == 1) ? u"Send file"_q : u"Send %1 files"_q.arg(count);
}

// A picture with round corners, its place filled until it's loaded.
not_null<Ui::RpWidget*> AddPicture(
		not_null<Ui::RpWidget*> parent,
		const QString &path,
		QSize size,
		bool crop,
		int radius) {
	const auto widget = Ui::CreateChild<Ui::RpWidget>(parent.get());
	widget->resize(size);
	const auto image = widget->lifetime().make_state<QImage>();
	widget->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(widget);
		auto hq = PainterHighQualityEnabler(p);
		auto path = QPainterPath();
		path.addRoundedRect(widget->rect(), radius, radius);
		if (image->isNull()) {
			p.fillPath(path, st::windowBgOver);
		} else {
			p.setClipPath(path);
			p.drawImage(widget->rect(), *image);
		}
	}, widget->lifetime());
	crl::async([=, weak = base::make_weak(widget)] {
		auto loaded = LoadPreview(path, size, crop);
		crl::on_main(weak, [=, loaded = std::move(loaded)]() mutable {
			*image = std::move(loaded);
			widget->update();
		});
	});
	return widget;
}

void AddPhotos(
		not_null<Ui::GenericBox*> box,
		const std::vector<Data::OutgoingFile> &files,
		int width) {
	const auto radius = st::historySendFilesRadius;
	if (files.size() == 1) {
		const auto &file = files.front();
		auto size = file.dimensions;
		if (size.width() > width
			|| size.height() > st::historySendFilesPreviewMaxHeight) {
			size = size.scaled(
				width,
				st::historySendFilesPreviewMaxHeight,
				Qt::KeepAspectRatio);
		}
		const auto row = box->addRow(
			object_ptr<Ui::RpWidget>(box),
			st::boxPadding);
		row->resize(width, std::max(size.height(), 1));
		const auto picture = AddPicture(row, file.path, size, false, radius);
		picture->move((width - size.width()) / 2, 0);
		return;
	}
	const auto skip = st::historySendFilesThumbSkip;
	const auto side = (width - (kGridColumns - 1) * skip) / kGridColumns;
	const auto rows = (int(files.size()) + kGridColumns - 1) / kGridColumns;
	const auto grid = box->addRow(
		object_ptr<Ui::RpWidget>(box),
		st::boxPadding);
	grid->resize(width, rows * side + (rows - 1) * skip);
	for (auto i = 0; i != int(files.size()); ++i) {
		const auto picture = AddPicture(
			grid,
			files[i].path,
			QSize(side, side),
			true,
			radius);
		picture->move(
			(i % kGridColumns) * (side + skip),
			(i / kGridColumns) * (side + skip));
	}
}

// Like a file in the chat: its picture or an icon, its name and size.
void AddFileRow(
		not_null<Ui::GenericBox*> box,
		const Data::OutgoingFile &file,
		int width) {
	const auto &layout = st::msgFileLayout;
	const auto row = box->addRow(
		object_ptr<Ui::RpWidget>(box),
		st::historySendFilesRowPadding);
	row->resize(width, layout.thumbSize);
	const auto thumb = QRect(0, 0, layout.thumbSize, layout.thumbSize);
	if (IsImage(file)) {
		AddPicture(
			row,
			file.path,
			thumb.size(),
			true,
			st::historySendFilesRadius);
	}
	const auto image = IsImage(file);
	const auto name = file.fileName.isEmpty()
		? QFileInfo(file.path).fileName()
		: file.fileName;
	const auto size = Ui::FormatSize(QFileInfo(file.path).size());
	row->paintRequest(
	) | rpl::on_next([=] {
		auto p = Painter(row);
		if (!image) {
			auto hq = PainterHighQualityEnabler(p);
			p.setPen(Qt::NoPen);
			p.setBrush(st::msgFileInBg);
			p.drawEllipse(thumb);
			st::historyFileDocument.paintInCenter(p, thumb);
		}
		const auto left = layout.thumbSize + layout.thumbSkip;
		const auto available = width - left;
		const auto top = layout.nameTop - layout.padding.top();
		p.setFont(st::semiboldFont);
		p.setPen(st::windowBoldFg);
		p.drawTextLeft(
			left,
			top,
			width,
			st::semiboldFont->elided(name, available));
		p.setFont(st::normalFont);
		p.setPen(st::windowSubTextFg);
		p.drawTextLeft(
			left,
			layout.statusTop - layout.padding.top(),
			width,
			st::normalFont->elided(size, available));
	}, row->lifetime());
}

} // namespace

void SendFilesBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		std::vector<Data::OutgoingFile> files,
		Data::FormattedText caption,
		Fn<void()> send) {
	box->setWidth(st::boxWideWidth);
	box->setTitle(rpl::single(Title(files)));
	const auto &padding = st::boxPadding;
	const auto width = st::boxWideWidth - padding.left() - padding.right();
	if (ranges::all_of(files, IsImage)) {
		AddPhotos(box, files, width);
	} else {
		for (const auto &file : files) {
			AddFileRow(box, file, width);
		}
	}
	if (!caption.body.isEmpty()) {
		box->addRow(
			object_ptr<Ui::FlatLabel>(
				box,
				Data::PlainText(session, caption, false),
				st::boxLabel),
			st::historySendFilesCaptionPadding);
	}

	const auto sent = box->lifetime().make_state<bool>(false);
	const auto submit = [=] {
		if (*sent) {
			return;
		}
		*sent = true;
		// Sending may show a box of its own, so this one goes first.
		const auto callback = send;
		box->closeBox();
		callback();
	};
	box->addButton(rpl::single(u"Send"_q), submit);
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
	box->setFocusCallback([=] {
		box->setFocus();
	});
	box->events(
	) | rpl::filter([](not_null<QEvent*> e) {
		return (e->type() == QEvent::KeyPress);
	}) | rpl::on_next([=](not_null<QEvent*> e) {
		const auto key = static_cast<QKeyEvent*>(e.get())->key();
		if (key == Qt::Key_Return || key == Qt::Key_Enter) {
			submit();
		}
	}, box->lifetime());
}

} // namespace History
