// This file is part of Shingo, a native Signal client.
#include "info/info_my_profile.h"

#include "core/core_service.h"
#include "media/media_prepare.h"
#include "window/window_settings_box.h"
#include "ui/abstract_button.h"
#include "ui/layers/generic_box.h"
#include "ui/widgets/box_content_divider.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/labels.h"
#include "ui/widgets/popup_menu.h"
#include "ui/wrap/vertical_layout.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/toast/toast.h"
#include "ui/userpic.h"
#include "styles/palette.h"
#include "styles/style_info.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"
#include "styles/style_window.h"

#include <QtCore/QDir>
#include <QtGui/QCursor>
#include <QtWidgets/QFileDialog>

namespace Info {
namespace {

// Signal's limits for profile names and the About line, from
// Signal-Desktop's ts/components/ProfileEditor.dom.tsx.
constexpr auto kNameLimit = 26;
constexpr auto kAboutLimit = 140;

// Signal-Desktop's processImageFile makes avatars at most this big.
constexpr auto kAvatarMaxSide = 512;
constexpr auto kAvatarQuality = 90;

struct Texts {
	QString given;
	QString family;
	QString about;

	friend inline bool operator==(const Texts &, const Texts &) = default;
};

[[nodiscard]] Texts TextsOf(const Core::SelfProfile &profile) {
	return {
		.given = profile.givenName.isEmpty()
			? profile.name
			: profile.givenName,
		.family = profile.familyName,
		.about = profile.about,
	};
}

// Like Signal-Desktop's processImageFile: the middle square of the image,
// at most 512 pixels a side, as a JPEG under tmp/ for the core.
[[nodiscard]] QString PrepareAvatar(const QImage &original) {
	const auto side = std::min(original.width(), original.height());
	auto square = original.copy(
		(original.width() - side) / 2,
		(original.height() - side) / 2,
		side,
		side);
	if (side > kAvatarMaxSide) {
		square = square.scaled(
			kAvatarMaxSide,
			kAvatarMaxSide,
			Qt::IgnoreAspectRatio,
			Qt::SmoothTransformation);
	}
	// Transparency turns white, as JPEG has none.
	auto opaque = QImage(square.size(), QImage::Format_RGB32);
	opaque.fill(Qt::white);
	QPainter(&opaque).drawImage(0, 0, square);

	QDir().mkpath(Media::TemporaryDir());
	const auto path = Media::TemporaryDir()
		+ u"avatar-%1.jpg"_q.arg(QString::number(crl::now()));
	return opaque.save(path, "JPG", kAvatarQuality) ? path : QString();
}

} // namespace

void MyProfileBox(
		not_null<Ui::GenericBox*> box,
		not_null<Core::Service*> service,
		bool fromSettings) {
	Window::SetupSettingsHeader(
		box,
		fromSettings ? u"My Account"_q : u"My Profile"_q,
		fromSettings);

	struct State {
		QImage userpic;
		base::unique_qptr<Ui::PopupMenu> menu;
	};
	const auto state = box->lifetime().make_state<State>();

	const auto cover = box->addRow(
		object_ptr<Ui::RpWidget>(box),
		style::margins());
	cover->resize(st::settingsBoxWidth, st::infoMyProfileCoverHeight);
	const auto name = Ui::CreateChild<Ui::FlatLabel>(
		cover,
		QString(),
		st::infoCoverName);
	const auto title = [=] {
		const auto &profile = service->selfProfile();
		return profile.name.isEmpty()
			? service->account().number
			: profile.name;
	};

	// Our picture, with Telegram's camera to change it.
	const auto badge = st::infoMyProfilePhotoBadgeSize;
	const auto border = st::infoMyProfilePhotoBadgeBorder;
	const auto size = st::infoCoverPhotoSize;
	const auto photo = Ui::CreateChild<Ui::AbstractButton>(cover);
	photo->resize(size + badge / 2, size);
	photo->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(photo);
		Ui::PaintUserpic(
			p,
			QRect(0, 0, size, size),
			state->userpic,
			service->account().aci,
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
		const auto available = width - 2 * st::infoCoverSideSkip;
		name->resizeToWidth(available);
		name->moveToLeft(
			st::infoCoverSideSkip,
			st::infoMyProfileCoverTop + st::infoCoverNameTop);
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
			: PrepareAvatar(image);
		if (prepared.isEmpty()) {
			Ui::Toast::Show(box->window(), u"Couldn't open the image."_q);
			return;
		}
		// Shown until the profile with the new one comes back.
		state->userpic = Ui::PrepareUserpic(QImage(prepared), size);
		photo->update();
		service->setAvatar(prepared);
	};
	photo->setClickedCallback([=] {
		if (service->selfProfile().avatar.isNull()) {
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
			state->userpic = QImage();
			photo->update();
			service->setAvatar(QString());
		}, &st::infoMyProfileMenuRemove);
		state->menu->popup(QCursor::pos());
	});

	// The name and About line are edited right here, and saved with Enter
	// or as the page closes, like Telegram's bio.
	const auto texts = std::make_shared<Texts>(
		TextsOf(service->selfProfile()));
	const auto saved = std::make_shared<Texts>(*texts);
	const auto save = [=] {
		if (*texts == *saved || texts->given.trimmed().isEmpty()) {
			return;
		}
		*saved = *texts;
		service->setProfile(
			texts->given.trimmed(),
			texts->family.trimmed(),
			texts->about.trimmed());
	};
	box->lifetime().add(save);

	const auto section = [&](const QString &text) {
		box->addSkip(st::settingsDividerSkip);
		box->addRow(object_ptr<Ui::BoxContentDivider>(box), style::margins());
		box->addRow(
			object_ptr<Ui::FlatLabel>(box, text, st::settingsSectionTitle),
			st::settingsSectionTitlePadding);
	};
	const auto field = [&](
			const QString &placeholder,
			QString Texts::*value,
			int limit) {
		const auto result = box->addRow(
			object_ptr<Ui::InputField>(
				box,
				st::defaultInputField,
				rpl::single(placeholder),
				(*texts).*value),
			st::infoEditProfileFieldPadding);
		result->setMaxLength(limit);
		result->changes(
		) | rpl::on_next([=] {
			(*texts).*value = result->getLastText();
		}, result->lifetime());
		result->submits(
		) | rpl::on_next([=] {
			if (texts->given.trimmed().isEmpty()) {
				Ui::Toast::Show(
					box->window(),
					u"Your name can't be empty."_q);
			} else {
				save();
			}
		}, result->lifetime());
	};
	section(u"Your name"_q);
	field(u"First name (required)"_q, &Texts::given, kNameLimit);
	field(u"Last name (optional)"_q, &Texts::family, kNameLimit);
	section(u"About"_q);
	field(u"About"_q, &Texts::about, kAboutLimit);
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			u"Your name and About line change on all your devices "
				"and show to the people you talk to."_q,
			st::boxDividerLabel),
		st::infoMyProfileHintPadding);

	box->addSkip(st::settingsDividerSkip);
	box->addRow(object_ptr<Ui::BoxContentDivider>(box), style::margins());
	const auto rows = box->addRow(
		object_ptr<Ui::VerticalLayout>(box),
		st::infoMyProfileRowsPadding);
	const auto refresh = [=] {
		const auto &profile = service->selfProfile();
		name->setText(title());
		state->userpic = profile.avatar.isNull()
			? QImage()
			: Ui::PrepareUserpic(profile.avatar, size);
		photo->update();

		rows->clear();
		const auto add = [&](const QString &text, const QString &label) {
			if (text.isEmpty()) {
				return;
			}
			const auto row = rows->add(
				object_ptr<Ui::VerticalLayout>(rows),
				st::infoLabeledPadding);
			row->add(object_ptr<Ui::FlatLabel>(
				row,
				text,
				st::infoLabeledText))->setSelectable(true);
			row->add(
				object_ptr<Ui::FlatLabel>(row, label, st::infoLabeledLabel),
				style::margins(0, st::infoLabeledLabelSkip, 0, 0));
		};
		add(service->account().number, u"Mobile"_q);
		if (!profile.username.isEmpty()) {
			add(u"@"_q + profile.username, u"Username"_q);
		}
		rows->resizeToWidth(st::settingsBoxWidth);
	};
	refresh();
	service->selfProfileChanges(
	) | rpl::on_next(refresh, box->lifetime());
}

} // namespace Info
