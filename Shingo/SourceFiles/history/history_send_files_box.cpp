// This file is part of Shingo, a native Signal client.
#include "history/history_send_files_box.h"

#include "base/unique_qptr.h"
#include "chat_helpers/emoji_panel.h"
#include "core/settings.h"
#include "editor/photo_editor.h"
#include "media/media_files.h"
#include "media/media_prepare.h"
#include "ui/format.h"
#include "ui/layers/generic_box.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/toast/toast.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/checkbox.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/wrap/slide_wrap.h"

#include <QtCore/QFileInfo>
#include <QtCore/QMimeData>
#include <QtWidgets/QFileDialog>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_chat_helpers.h"
#include "styles/style_history.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"

namespace History {
namespace {

constexpr auto kGridColumns = 3;
constexpr auto kGridColumnsEven = 2;
// Signal-Desktop's limit of attachments in one message.
constexpr auto kMaxAttachments = 32;

struct ItemActions {
	Fn<void(int)> edit;
	Fn<void(int)> remove;
};

[[nodiscard]] bool ShownAsPicture(const Data::OutgoingFile &file) {
	return file.contentType.startsWith(u"image/"_q)
		&& !file.dimensions.isEmpty();
}

// The file's picture filling `size`, cropped to its middle when `crop`.
[[nodiscard]] QImage LoadPreview(const QString &path, QSize size, bool crop) {
	const auto ratio = style::DevicePixelRatio();
	auto image = Media::ReadPhoto(path);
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
	if (count == 1) {
		const auto &file = files.front();
		return (file.contentType == u"image/gif"_q)
			? u"Send GIF"_q
			: ShownAsPicture(file)
			? u"Send photo"_q
			: file.contentType.startsWith(u"video/"_q)
			? u"Send video"_q
			: u"Send file"_q;
	}
	const auto video = [](const Data::OutgoingFile &file) {
		return file.contentType.startsWith(u"video/"_q);
	};
	return ranges::all_of(files, ShownAsPicture)
		? u"Send %1 photos"_q.arg(count)
		: ranges::all_of(files, video)
		? u"Send %1 videos"_q.arg(count)
		: u"Send %1 photos and videos"_q.arg(count);
}

// Signal-Desktop's processAttachment: up to 32 photos and videos, or one
// file of another kind. Returns what to say when one doesn't fit.
[[nodiscard]] QString Add(
		std::vector<Data::OutgoingFile> &to,
		std::vector<Data::OutgoingFile> files) {
	auto error = QString();
	for (auto &file : files) {
		const auto refused = Media::IsDangerous(file.fileName)
			? Media::DangerousText()
			: (int(to.size()) >= kMaxAttachments)
			? u"You cannot add any more attachments to this message."_q
			: !ranges::all_of(to, Media::IsVisualMedia)
			? u"You can only select one file at a time."_q
			: (!Media::IsVisualMedia(file) && !to.empty())
			? u"You can't select photos and videos along with files."_q
			: QString();
		if (refused.isEmpty()) {
			to.push_back(std::move(file));
		} else if (error.isEmpty()) {
			error = refused;
		}
	}
	return error;
}

// A picture with round corners, its place filled until it's loaded.
not_null<Ui::RpWidget*> AddPicture(
		not_null<Ui::RpWidget*> parent,
		const QString &path,
		QRect geometry,
		bool crop) {
	const auto widget = Ui::CreateChild<Ui::RpWidget>(parent.get());
	widget->setGeometry(geometry);
	const auto image = widget->lifetime().make_state<QImage>();
	const auto radius = st::historySendFilesRadius;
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
	const auto size = geometry.size();
	crl::async([=, weak = base::make_weak(widget)] {
		auto loaded = LoadPreview(path, size, crop);
		crl::on_main(weak, [=, loaded = std::move(loaded)]() mutable {
			*image = std::move(loaded);
			widget->update();
		});
	});
	return widget;
}

// Edit and remove in the picture's corner, on a dark pill.
void AddPictureButtons(
		not_null<Ui::RpWidget*> picture,
		int index,
		bool editable,
		const ItemActions &actions) {
	const auto skip = st::historySendFilesItemSkip;
	const auto padding = st::historySendFilesItemPadding;
	auto right = picture->width() - skip - padding;
	auto buttons = std::vector<not_null<Ui::IconButton*>>();
	const auto add = [&](const style::IconButton &st, Fn<void(int)> action) {
		const auto button = Ui::CreateChild<Ui::IconButton>(
			picture.get(),
			st);
		right -= button->width();
		button->move(right, skip);
		button->setClickedCallback([=] {
			action(index);
		});
		buttons.push_back(button);
	};
	add(st::historySendFilesRemove, actions.remove);
	if (editable) {
		add(st::historySendFilesEdit, actions.edit);
	}
	const auto pill = QRect(
		right - padding,
		skip,
		picture->width() - skip - right + padding,
		st::historySendFilesItemButton.height);
	picture->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(picture);
		auto hq = PainterHighQualityEnabler(p);
		const auto radius = pill.height() / 2.;
		p.setPen(Qt::NoPen);
		p.setBrush(st::msgDateImgBg);
		p.drawRoundedRect(pill, radius, radius);
	}, picture->lifetime());
}

// Photos: one big, several in a grid. Returns the height.
int FillPictures(
		not_null<Ui::RpWidget*> content,
		const std::vector<Data::OutgoingFile> &files,
		int width,
		const ItemActions &actions) {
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
		size = QSize(std::max(size.width(), 1), std::max(size.height(), 1));
		const auto picture = AddPicture(
			content,
			file.path,
			QRect(QPoint((width - size.width()) / 2, 0), size),
			false);
		AddPictureButtons(picture, 0, Media::IsPhoto(file), actions);
		return size.height();
	}
	const auto count = int(files.size());
	const auto columns = (count == 2 || count == 4)
		? kGridColumnsEven
		: kGridColumns;
	const auto skip = st::historySendFilesThumbSkip;
	const auto side = (width - (columns - 1) * skip) / columns;
	const auto rows = (count + columns - 1) / columns;
	for (auto i = 0; i != count; ++i) {
		const auto picture = AddPicture(
			content,
			files[i].path,
			QRect(
				(i % columns) * (side + skip),
				(i / columns) * (side + skip),
				side,
				side),
			true);
		AddPictureButtons(picture, i, Media::IsPhoto(files[i]), actions);
	}
	return rows * side + (rows - 1) * skip;
}

// Like files in the chat: a picture or an icon, the name and the size,
// with edit and remove beside. Returns the height.
int FillRows(
		not_null<Ui::RpWidget*> content,
		const std::vector<Data::OutgoingFile> &files,
		int width,
		const ItemActions &actions) {
	const auto &layout = st::msgFileLayout;
	const auto &padding = st::historySendFilesRowPadding;
	const auto height = padding.top() + layout.thumbSize + padding.bottom();
	for (auto i = 0; i != int(files.size()); ++i) {
		const auto &file = files[i];
		const auto row = Ui::CreateChild<Ui::RpWidget>(content.get());
		row->setGeometry(0, i * height, width, height);
		const auto thumb = QRect(
			0,
			padding.top(),
			layout.thumbSize,
			layout.thumbSize);
		const auto picture = ShownAsPicture(file);
		if (picture) {
			AddPicture(row, file.path, thumb, true);
		}
		auto right = width;
		const auto add = [&](const style::IconButton &st, Fn<void(int)> action) {
			const auto button = Ui::CreateChild<Ui::IconButton>(row, st);
			right -= button->width();
			button->move(right, (height - button->height()) / 2);
			button->setClickedCallback([=] {
				action(i);
			});
		};
		add(st::historySendFilesRowRemove, actions.remove);
		if (Media::IsPhoto(file)) {
			add(st::historySendFilesRowEdit, actions.edit);
		}
		const auto name = file.fileName.isEmpty()
			? QFileInfo(file.path).fileName()
			: file.fileName;
		const auto size = Ui::FormatSize(QFileInfo(file.path).size());
		const auto left = layout.thumbSize + layout.thumbSkip;
		const auto available = right - left;
		row->paintRequest(
		) | rpl::on_next([=] {
			auto p = Painter(row);
			if (!picture) {
				auto hq = PainterHighQualityEnabler(p);
				p.setPen(Qt::NoPen);
				p.setBrush(st::msgFileInBg);
				p.drawEllipse(thumb);
				st::historyFileDocument.paintInCenter(p, thumb);
			}
			const auto top = padding.top() - layout.padding.top();
			p.setFont(st::semiboldFont);
			p.setPen(st::windowBoldFg);
			p.drawTextLeft(
				left,
				top + layout.nameTop,
				width,
				st::semiboldFont->elided(name, available));
			p.setFont(st::normalFont);
			p.setPen(st::windowSubTextFg);
			p.drawTextLeft(
				left,
				top + layout.statusTop,
				width,
				st::normalFont->elided(size, available));
		}, row->lifetime());
	}
	return int(files.size()) * height;
}

} // namespace

void SendFilesBox(
		not_null<Ui::GenericBox*> box,
		SendFilesDescriptor descriptor) {
	struct State {
		std::vector<Data::OutgoingFile> files;
		rpl::event_stream<> changes;
		base::unique_qptr<Ui::RpWidget> content;
		base::unique_qptr<ChatHelpers::EmojiPanel> emojiPanel;
		bool sent = false;
	};
	const auto state = box->lifetime().make_state<State>();
	// Over the box, inside the window's shadow.
	const auto container = [=]() -> not_null<QWidget*> {
		const auto result = box->getDelegate()->outerContainer();
		return result ? result.data() : box->window();
	};
	const auto refuse = [=](const QString &error) {
		if (!error.isEmpty()) {
			Ui::Toast::Show(container(), error);
		}
	};
	refuse(Add(state->files, std::move(descriptor.files)));
	const auto keepCaption = descriptor.keepCaption;
	const auto send = descriptor.send;
	const auto canViewOnce = descriptor.canViewOnce;
	const auto changes = [=] {
		return state->changes.events_starting_with({});
	};
	const auto viewOnceAllowed = [=] {
		return canViewOnce
			&& (state->files.size() == 1)
			&& Media::IsVisualMedia(state->files.front());
	};

	box->setWidth(st::boxWideWidth);
	box->setTitle(changes() | rpl::map([=] {
		return Title(state->files);
	}));

	const auto &padding = st::boxPadding;
	const auto width = st::boxWideWidth - padding.left() - padding.right();
	const auto previews = box->addRow(
		object_ptr<Ui::RpWidget>(box),
		style::margins(padding.left(), 0, padding.right(), 0));

	const auto quality = box->addRow(
		object_ptr<Ui::SlideWrap<Ui::Checkbox>>(
			box,
			object_ptr<Ui::Checkbox>(
				box,
				u"High quality"_q,
				Core::HighQualityMediaSetting(),
				st::defaultBoxCheckbox),
			st::historySendFilesOptionPadding),
		style::margins());
	quality->toggleOn(changes() | rpl::map([=] {
		return ranges::any_of(state->files, Media::IsPhoto);
	}), anim::type::instant);

	const auto viewOnce = box->addRow(
		object_ptr<Ui::SlideWrap<Ui::Checkbox>>(
			box,
			object_ptr<Ui::Checkbox>(
				box,
				u"View once"_q,
				false,
				st::defaultBoxCheckbox),
			st::historySendFilesOptionPadding),
		style::margins());
	viewOnce->toggleOn(
		changes() | rpl::map(viewOnceAllowed),
		anim::type::instant);
	const auto viewingOnce = [=] {
		return viewOnceAllowed() && viewOnce->entity()->checked();
	};

	const auto captionWrap = box->addRow(
		object_ptr<Ui::SlideWrap<Ui::RpWidget>>(
			box,
			object_ptr<Ui::RpWidget>(box),
			st::historySendFilesCaptionPadding),
		style::margins());
	const auto captionRow = captionWrap->entity();
	const auto field = Ui::CreateChild<Ui::InputField>(
		captionRow,
		st::historySendFilesCaption,
		Ui::InputField::Mode::MultiLine,
		rpl::single(u"Caption"_q));
	const auto emoji = Ui::CreateChild<ChatHelpers::EmojiButton>(
		captionRow,
		st::historySendFilesEmoji);
	field->resizeToWidth(width);
	field->heightValue(
	) | rpl::on_next([=](int height) {
		captionRow->resize(width, height);
		emoji->moveToRight(
			0,
			height - emoji->height() - st::historySendFilesEmojiBottom);
	}, field->lifetime());
	// Only what Signal has, like the composer.
	field->setMarkdownReplacesEnabled(rpl::single(Ui::MarkdownEnabledState{
		Ui::MarkdownEnabled{
			.tagsSubset = {
				Ui::InputField::kTagBold,
				Ui::InputField::kTagItalic,
				Ui::InputField::kTagStrikeOut,
				Ui::InputField::kTagCode,
				Ui::InputField::kTagPre,
				Ui::InputField::kTagSpoiler,
			},
		},
	}));
	field->setSubmitSettings(Ui::InputField::SubmitSettings::Enter);
	field->setTextWithTags(descriptor.caption);
	field->setCursorPosition(descriptor.caption.text.size());
	captionWrap->toggleOn(rpl::combine(
		changes(),
		viewOnce->entity()->checkedValue()
	) | rpl::map([=] {
		return !viewingOnce();
	}), anim::type::instant);

	{
		using EmojiPanel = ChatHelpers::EmojiPanel;
		const auto parent = container();
		state->emojiPanel = base::make_unique_q<EmojiPanel>(
			parent.get(),
			EmojiPanel::Mode::Popup);
		const auto panel = state->emojiPanel.get();
		panel->hide();
		panel->chosen(
		) | rpl::on_next([=](EmojiPtr chosen) {
			Ui::InsertEmojiAtCursor(field->textCursor(), chosen);
		}, panel->lifetime());
		emoji->setClickedCallback([=] {
			const auto corner = parent->mapFromGlobal(
				emoji->mapToGlobal(QPoint(emoji->width(), 0)));
			panel->moveBottomRight(corner.y(), corner.x());
			panel->raise();
			panel->toggleAnimated();
		});
	}

	const auto add = [=](std::vector<Data::OutgoingFile> files) {
		refuse(Add(state->files, std::move(files)));
		state->changes.fire({});
	};
	const auto addAsync = [=](Fn<std::vector<Data::OutgoingFile>()> read) {
		crl::async([=, weak = base::make_weak(box)] {
			auto files = read();
			crl::on_main(weak, [=, files = std::move(files)]() mutable {
				add(std::move(files));
			});
		});
	};
	field->setMimeDataHook([=](
			not_null<const QMimeData*> data,
			Ui::InputField::MimeAction action) {
		auto read = Media::FilesFromMimeData(data);
		if (action == Ui::InputField::MimeAction::Check || !read) {
			return bool(read);
		}
		addAsync(std::move(read));
		return true;
	});

	const auto actions = ItemActions{
		.edit = [=](int index) {
			const auto path = state->files[index].path;
			crl::async([=, weak = base::make_weak(box)] {
				auto image = Media::ReadPhoto(path);
				crl::on_main(weak, [=, image = std::move(image)]() mutable {
					const auto done = [=](QImage edited) {
						crl::async([=, weak = base::make_weak(box)] {
							auto saved = Media::SaveImage(edited);
							crl::on_main(weak, [=] {
								auto &files = state->files;
								if (saved
									&& index < int(files.size())
									&& files[index].path == path) {
									files[index] = *saved;
									state->changes.fire({});
								}
							});
						});
					};
					Editor::Show(container(), std::move(image), done);
				});
			});
		},
		.remove = [=](int index) {
			if (index < int(state->files.size())) {
				state->files.erase(state->files.begin() + index);
				state->changes.fire({});
			}
		},
	};
	changes(
	) | rpl::on_next([=] {
		if (state->files.empty()) {
			box->closeBox();
			return;
		}
		state->content = base::make_unique_q<Ui::RpWidget>(previews);
		const auto content = state->content.get();
		const auto height = ranges::all_of(state->files, ShownAsPicture)
			? FillPictures(content, state->files, width, actions)
			: FillRows(content, state->files, width, actions);
		content->setGeometry(0, 0, width, height);
		content->show();
		previews->resize(width, height);
	}, box->lifetime());

	box->boxClosing(
	) | rpl::on_next([=] {
		if (!state->sent) {
			keepCaption(field->getTextWithTags());
		}
	}, box->lifetime());
	const auto submit = [=] {
		if (state->sent || state->files.empty()) {
			return;
		}
		state->sent = true;
		auto options = SendFilesOptions{
			.files = state->files,
			.highQuality = quality->entity()->checked(),
			.viewOnce = viewingOnce(),
		};
		keepCaption(field->getTextWithTags());
		// Sending may show a box of its own, so this one goes first.
		box->closeBox();
		send(std::move(options));
	};
	field->submits(
	) | rpl::on_next(submit, field->lifetime());
	box->addButton(rpl::single(u"Send"_q), submit);
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
	box->addLeftButton(rpl::single(u"Add"_q), [=] {
		const auto paths = QFileDialog::getOpenFileNames(
			box->window(),
			u"Choose Files"_q);
		if (!paths.isEmpty()) {
			addAsync([=] { return Media::DescribeFiles(paths); });
		}
	});
	box->setFocusCallback([=] {
		if (viewingOnce()) {
			box->setFocus();
		} else {
			field->setFocusFast();
		}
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
