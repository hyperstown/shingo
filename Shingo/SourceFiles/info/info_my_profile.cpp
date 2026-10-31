// This file is part of Shingo, a native Signal client.
#include "info/info_my_profile.h"

#include "core/core_service.h"
#include "window/window_settings_box.h"
#include "ui/layers/generic_box.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/labels.h"
#include "ui/wrap/vertical_layout.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/userpic.h"
#include "styles/palette.h"
#include "styles/style_info.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"
#include "styles/style_window.h"

namespace Info {
namespace {

// Signal's limits for profile names and the About line, from
// Signal-Desktop's ts/components/ProfileEditor.dom.tsx.
constexpr auto kNameLimit = 26;
constexpr auto kAboutLimit = 140;

[[nodiscard]] QString AboutText(const Core::SelfProfile &profile) {
	return profile.aboutEmoji.isEmpty()
		? profile.about
		: (profile.aboutEmoji + ' ' + profile.about);
}

} // namespace

void MyProfileBox(
		not_null<Ui::GenericBox*> box,
		not_null<Core::Service*> service,
		bool fromSettings,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox) {
	Window::SetupSettingsHeader(
		box,
		fromSettings ? u"My Account"_q : u"My Profile"_q,
		fromSettings);
	box->addTopButton(st::settingsHeaderEdit, [=] {
		showBox(Box(EditProfileBox, service));
	});

	const auto cover = box->addRow(
		object_ptr<Ui::RpWidget>(box),
		style::margins());
	cover->resize(st::settingsBoxWidth, st::infoMyProfileCoverHeight);
	const auto name = Ui::CreateChild<Ui::FlatLabel>(
		cover,
		QString(),
		st::infoCoverName);
	struct State {
		QImage userpic;
	};
	const auto state = cover->lifetime().make_state<State>();
	cover->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(cover);
		const auto size = st::infoCoverPhotoSize;
		const auto photo = QRect(
			(cover->width() - size) / 2,
			st::infoMyProfileCoverTop,
			size,
			size);
		const auto &profile = service->selfProfile();
		Ui::PaintUserpic(
			p,
			photo,
			state->userpic,
			service->account().aci,
			profile.name.isEmpty() ? service->account().number : profile.name);
	}, cover->lifetime());
	cover->widthValue(
	) | rpl::on_next([=](int width) {
		const auto available = width - 2 * st::infoCoverSideSkip;
		name->resizeToWidth(available);
		name->moveToLeft(
			st::infoCoverSideSkip,
			st::infoMyProfileCoverTop + st::infoCoverNameTop);
	}, cover->lifetime());

	const auto rows = box->addRow(
		object_ptr<Ui::VerticalLayout>(box),
		st::infoMyProfileRowsPadding);
	const auto refresh = [=] {
		const auto &profile = service->selfProfile();
		const auto number = service->account().number;
		name->setText(profile.name.isEmpty() ? number : profile.name);
		state->userpic = profile.avatar.isNull()
			? QImage()
			: Ui::PrepareUserpic(profile.avatar, st::infoCoverPhotoSize);
		cover->update();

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
		add(number, u"Mobile"_q);
		if (!profile.username.isEmpty()) {
			add(u"@"_q + profile.username, u"Username"_q);
		}
		add(AboutText(profile), u"About"_q);
		rows->resizeToWidth(st::settingsBoxWidth);
	};
	refresh();
	service->selfProfileChanges(
	) | rpl::on_next(refresh, box->lifetime());
}

void EditProfileBox(
		not_null<Ui::GenericBox*> box,
		not_null<Core::Service*> service) {
	box->setTitle(rpl::single(u"Edit Profile"_q));
	box->setWidth(st::boxWideWidth);

	const auto &profile = service->selfProfile();
	const auto field = [&](
			const QString &placeholder,
			const QString &value,
			int limit) {
		const auto result = box->addRow(
			object_ptr<Ui::InputField>(
				box,
				st::defaultInputField,
				rpl::single(placeholder),
				value),
			st::infoEditProfileFieldPadding);
		result->setMaxLength(limit);
		return result;
	};
	const auto given = field(
		u"First name (required)"_q,
		profile.givenName.isEmpty() ? profile.name : profile.givenName,
		kNameLimit);
	const auto family = field(
		u"Last name (optional)"_q,
		profile.familyName,
		kNameLimit);
	const auto about = field(u"About"_q, profile.about, kAboutLimit);
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			u"Your name and About line change on all your devices "
				"and show to the people you talk to."_q,
			st::boxDividerLabel),
		st::infoEditProfileFieldPadding);

	const auto save = [=] {
		const auto first = given->getLastText().trimmed();
		if (first.isEmpty()) {
			given->showError();
			return;
		}
		service->setProfile(
			first,
			family->getLastText().trimmed(),
			about->getLastText().trimmed());
		box->closeBox();
	};
	for (const auto input : { given, family, about }) {
		input->submits(
		) | rpl::on_next(save, input->lifetime());
	}
	box->setFocusCallback([=] {
		given->setFocusFast();
	});
	box->addButton(rpl::single(u"Save"_q), save);
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
}

} // namespace Info
