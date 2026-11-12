// This file is part of Shingo, a native Signal client.
#include "history/history_contact_box.h"

#include "info/info_labeled_row.h"
#include "media/media_files.h"
#include "ui/layers/generic_box.h"
#include "ui/toast/toast.h"
#include "ui/userpic.h"
#include "ui/widgets/labels.h"

#include <QtCore/QBuffer>
#include <QtGui/QClipboard>
#include <QtGui/QGuiApplication>
#include <QtGui/QImageReader>
#include "styles/style_info.h"
#include "styles/style_layers.h"

namespace History {
namespace {

// "mobile" as "Mobile"; the sharer's own labels stay as they wrote them.
[[nodiscard]] QString Label(const QString &label) {
	return label.isEmpty() ? label : (label.front().toUpper() + label.mid(1));
}

} // namespace

void ContactBox(
		not_null<Ui::GenericBox*> box,
		const Data::SharedContact &contact,
		Fn<void()> message) {
	box->setWidth(st::boxWidth);
	box->setTitle(rpl::single(contact.name));

	struct State {
		QImage userpic;
	};
	const auto state = box->lifetime().make_state<State>();
	const auto size = st::infoCoverPhotoSize;
	const auto photo = box->addRow(
		object_ptr<Ui::RpWidget>(box),
		st::boxPadding);
	photo->resize(size, size);
	const auto id = contact.chat.isEmpty() ? contact.name : contact.chat;
	const auto name = contact.name;
	photo->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(photo);
		Ui::PaintUserpic(
			p,
			QRect((photo->width() - size) / 2, 0, size, size),
			state->userpic,
			id,
			name);
	}, photo->lifetime());
	if (const auto &avatar = contact.avatar
		; avatar
			&& avatar->state == Data::AttachmentState::Ready
			&& !avatar->path.isEmpty()) {
		const auto path = avatar->path;
		crl::async([=, weak = base::make_weak(photo)] {
			auto data = ::Media::ReadFile(path);
			auto buffer = QBuffer(&data);
			auto reader = QImageReader(&buffer);
			reader.setAutoTransform(true);
			auto image = Ui::PrepareUserpic(reader.read(), size);
			crl::on_main(weak, [=, image = std::move(image)]() mutable {
				state->userpic = std::move(image);
				photo->update();
			});
		});
	}
	if (!contact.organization.isEmpty()) {
		box->addRow(
			object_ptr<Ui::FlatLabel>(
				box,
				contact.organization,
				st::infoLabeledLabel),
			st::boxPadding,
			style::al_top);
	}

	const auto copy = [=](const QString &text) {
		QGuiApplication::clipboard()->setText(text);
		Ui::Toast::Show(box->window(), u"Copied to clipboard"_q);
	};
	const auto add = [&](const std::vector<Data::ContactEntry> &entries) {
		for (const auto &entry : entries) {
			const auto value = entry.value;
			box->addRow(
				object_ptr<Info::LabeledRow>(box, value, Label(entry.label)),
				style::margins()
			)->setClickedCallback([=] {
				copy(value);
			});
		}
	};
	add(contact.numbers);
	add(contact.emails);
	add(contact.addresses);

	if (!contact.chat.isEmpty()) {
		box->addButton(rpl::single(u"Message"_q), [=] {
			box->closeBox();
			message();
		});
	}
	box->addButton(rpl::single(u"Close"_q), [=] {
		box->closeBox();
	});
}

} // namespace History
