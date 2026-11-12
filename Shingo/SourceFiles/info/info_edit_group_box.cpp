// This file is part of Shingo, a native Signal client.
#include "info/info_edit_group_box.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "media/media_prepare.h"
#include "ui/layers/generic_box.h"
#include "ui/toast/toast.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/labels.h"
#include "ui/widgets/popup_menu.h"
#include "ui/painter.h"
#include "ui/pill_button.h"
#include "ui/qt_object_factory.h"
#include "ui/userpic.h"
#include "styles/palette.h"
#include "styles/style_info.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"
#include "styles/style_window.h"

#include <QtGui/QCursor>
#include <QtWidgets/QFileDialog>

namespace Info {
namespace {

// Signal's limits, from Signal-Desktop's
// EditConversationAttributesModal.dom.tsx.
constexpr auto kTitleLimit = 32;
constexpr auto kDescriptionLimit = 480;

} // namespace

not_null<Ui::RpWidget*> AddGroupPhoto(
		not_null<Ui::GenericBox*> box,
		QImage current,
		const QString &id,
		Fn<QString()> title,
		Fn<void(QString)> changed) {
	struct State {
		QImage userpic;
		bool has = false;
		base::unique_qptr<Ui::PopupMenu> menu;
	};
	const auto state = box->lifetime().make_state<State>();
	const auto size = st::infoCoverPhotoSize;
	state->has = !current.isNull();
	state->userpic = std::move(current);

	// The picture with Telegram's camera to change it, like My Profile.
	const auto cover = box->addRow(
		object_ptr<Ui::RpWidget>(box),
		style::margins());
	cover->resize(st::boxWideWidth, size + 2 * st::infoMyProfileCoverTop);
	const auto badge = st::infoMyProfilePhotoBadgeSize;
	const auto border = st::infoMyProfilePhotoBadgeBorder;
	const auto photo = Ui::CreateChild<Ui::AbstractButton>(cover);
	photo->resize(size + badge / 2, size);
	photo->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(photo);
		Ui::PaintUserpic(
			p,
			QRect(0, 0, size, size),
			state->userpic,
			id,
			title());
		auto hq = PainterHighQualityEnabler(p);
		const auto circle = QRect(
			size - badge / 2 - border,
			size - badge,
			badge,
			badge);
		p.setPen(Qt::NoPen);
		p.setBrush(st::boxBg);
		p.drawEllipse(circle.marginsAdded({ border, border, border, border }));
		p.setBrush(st::activeButtonBg);
		p.drawEllipse(circle);
		st::infoMyProfilePhotoBadgeIcon.paintInCenter(p, circle);
	}, photo->lifetime());
	cover->widthValue(
	) | rpl::on_next([=](int width) {
		photo->moveToLeft((width - size) / 2, st::infoMyProfileCoverTop);
	}, cover->lifetime());

	const auto choose = [=] {
		const auto path = QFileDialog::getOpenFileName(
			box->window(),
			u"Choose a Photo"_q,
			QString(),
			u"Images (*.jpg *.jpeg *.png *.webp *.bmp *.gif)"_q);
		if (path.isEmpty()) {
			return;
		}
		const auto image = QImage(path);
		const auto prepared = image.isNull()
			? QString()
			: Media::PrepareAvatar(image);
		if (prepared.isEmpty()) {
			Ui::Toast::Show(box->window(), u"Couldn't open the image."_q);
			return;
		}
		state->has = true;
		state->userpic = Ui::PrepareUserpic(QImage(prepared), size);
		photo->update();
		changed(prepared);
	};
	photo->setClickedCallback([=] {
		if (!state->has) {
			choose();
			return;
		}
		state->menu = base::make_unique_q<Ui::PopupMenu>(
			photo,
			st::popupMenuWithIcons);
		state->menu->addAction(
			u"Choose Photo"_q,
			choose,
			&st::infoMyProfileMenuChoose);
		state->menu->addAction(u"Remove Photo"_q, [=] {
			state->has = false;
			state->userpic = QImage();
			photo->update();
			changed(QString());
		}, &st::infoMyProfileMenuRemove);
		state->menu->popup(QCursor::pos());
	});
	return photo;
}

void EditGroupBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		const QString &id,
		const QString &description) {
	const auto conversation = session->conversation(id);
	if (!conversation) {
		return;
	}
	box->setTitle(rpl::single(u"Edit group"_q));
	box->setWidth(st::boxWideWidth);

	const auto title = conversation->title;
	// The new picture under tmp/, or empty to remove it.
	const auto avatar = box->lifetime().make_state<std::optional<QString>>();
	AddGroupPhoto(
		box,
		session->userpic(id, st::infoCoverPhotoSize),
		id,
		[=] { return title; },
		[=](QString path) { *avatar = std::move(path); });

	const auto name = box->addRow(
		object_ptr<Ui::InputField>(
			box,
			st::defaultInputField,
			rpl::single(u"Group name (required)"_q),
			title),
		st::infoEditProfileFieldPadding);
	name->setMaxLength(kTitleLimit);
	const auto about = box->addRow(
		object_ptr<Ui::InputField>(
			box,
			st::defaultInputField,
			Ui::InputField::Mode::MultiLine,
			rpl::single(u"Group description"_q),
			description),
		st::infoEditProfileFieldPadding);
	about->setMaxLength(kDescriptionLimit);
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			u"Group descriptions will be visible to members of this group "
				"and people who have been invited."_q,
			st::boxDividerLabel),
		st::infoMyProfileHintPadding);

	const auto service = session->service();
	const auto save = [=] {
		const auto newTitle = name->getLastText().trimmed();
		if (newTitle.isEmpty()) {
			name->showError();
			return;
		}
		const auto newDescription = about->getLastText().trimmed();
		auto edit = Data::GroupEdit{ .avatar = *avatar };
		if (newTitle != title) {
			edit.title = newTitle;
		}
		if (newDescription != description.trimmed()) {
			edit.description = newDescription;
		}
		if (edit.title || edit.description || edit.avatar) {
			service->updateGroup(id, edit);
		}
		box->closeBox();
	};
	name->submits(
	) | rpl::on_next(save, name->lifetime());
	box->setFocusCallback([=] {
		name->setFocusFast();
	});
	box->addButton(rpl::single(u"Save"_q), save);
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
}

void GroupPermissionsBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		const QString &id) {
	box->setTitle(rpl::single(u"Permissions"_q));
	box->setWidth(st::boxWideWidth);
	const auto service = session->service();
	const auto current = [=] {
		const auto conversation = session->conversation(id);
		return conversation ? *conversation : Data::Conversation();
	};
	auto changes = rpl::single(
		rpl::empty
	) | rpl::then(session->conversationUpdated(
	) | rpl::filter([=](const Data::Conversation &conversation) {
		return (conversation.id == id);
	}) | rpl::to_empty) | rpl::start_spawning(box->lifetime());

	const auto add = [&](
			const QString &title,
			const QString &about,
			bool Data::Conversation::*admins,
			std::optional<bool> Data::GroupPermissions::*change) {
		box->addRow(
			object_ptr<Ui::FlatLabel>(box, title, st::settingsSectionTitle),
			st::settingsSectionTitlePadding);
		const auto toggle = box->addRow(
			object_ptr<Ui::PillButton>(
				box,
				rpl::single(u"Only admins"_q),
				st::settingsToggle),
			style::margins());
		toggle->toggleOn(rpl::duplicate(changes) | rpl::map([=] {
			return current().*admins;
		}));
		toggle->toggledChanges(
		) | rpl::filter([=](bool only) {
			return only != current().*admins;
		}) | rpl::on_next([=](bool only) {
			auto permissions = Data::GroupPermissions();
			permissions.*change = only;
			service->setGroupPermissions(id, permissions);
		}, toggle->lifetime());
		box->addRow(
			object_ptr<Ui::FlatLabel>(box, about, st::boxDividerLabel),
			st::settingsAboutPadding);
	};
	add(
		u"Who can edit group info"_q,
		u"Choose who can edit the group's name, photo, description and "
			"disappearing messages timer."_q,
		&Data::Conversation::editAdminsOnly,
		&Data::GroupPermissions::editAdminsOnly);
	add(
		u"Who can add members"_q,
		u"Choose who can add members to this group."_q,
		&Data::Conversation::addAdminsOnly,
		&Data::GroupPermissions::addAdminsOnly);
	add(
		u"Who can send messages"_q,
		u"Choose who can send messages to the group."_q,
		&Data::Conversation::announcementsOnly,
		&Data::GroupPermissions::sendAdminsOnly);
	box->addButton(rpl::single(u"Close"_q), [=] {
		box->closeBox();
	});
}

} // namespace Info
