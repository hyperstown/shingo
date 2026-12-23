// This file is part of Shingo, a native Signal client.
#include "window/window_captcha.h"

#include "core/core_service.h"
#include "window/window_launcher.h"
#include "ui/layers/generic_box.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/labels.h"
#include "styles/style_layers.h"

#include <QtCore/QUrl>
#include <QtGui/QDesktopServices>

namespace Window {
namespace {

// Signal-Desktop's challengeUrl in config/production.json.
const auto kPage = u"https://signalcaptchas.org/challenge/generate.html"_q;
const auto kScheme = u"signalcaptcha"_q;

void ConfirmSkipBox(not_null<Ui::GenericBox*> box, Fn<void()> skip) {
	box->setTitle(rpl::single(u"Continue without verifying?"_q));
	box->addRow(object_ptr<Ui::FlatLabel>(
		box,
		rpl::single(u"If you choose to skip verification, you may miss "
			"messages from other people and your messages may fail to "
			"send."_q),
		st::boxLabel));
	box->addButton(rpl::single(u"Skip verification"_q), [=] {
		box->closeBox();
		skip();
	}, st::attentionBoxButton);
	box->addButton(rpl::single(u"Cancel"_q), [=] { box->closeBox(); });
}

} // namespace

void CaptchaBox(
		not_null<Ui::GenericBox*> box,
		not_null<Core::Service*> service) {
	box->setTitle(rpl::single(u"Verify to continue messaging"_q));
	box->setWidth(st::boxWideWidth);
	box->setCloseByEscape(false);
	box->setCloseByOutsideClick(false);
	box->addRow(object_ptr<Ui::FlatLabel>(
		box,
		rpl::single(u"To help prevent spam on Signal, please complete "
			"verification.\n\nAfter verifying, you can continue messaging. "
			"Any paused messages will automatically be sent."_q),
		st::boxLabel));
	box->addButton(rpl::single(u"Continue"_q), [] {
		HandleLinks(kScheme);
		QDesktopServices::openUrl(QUrl(kPage));
	});
	const auto skip = box->addLeftButton(rpl::single(u"Skip"_q), [=] {
		box->getDelegate()->show(Box(ConfirmSkipBox, crl::guard(box, [=] {
			box->closeBox();
		})));
	});

	using State = Core::CaptchaState;
	service->captchaStateValue(
	) | rpl::on_next([=](State state) {
		// The animation is where the button was.
		const auto checking = (state == State::Checking);
		skip->setVisible(!checking);
		box->showLoading(checking);
		if (state == State::Solved || state == State::Failed) {
			box->closeBox();
		}
	}, box->lifetime());
}

QString CaptchaFromLink(const QString &link) {
	const auto prefix = kScheme + u"://"_q;
	if (!link.startsWith(prefix, Qt::CaseInsensitive)) {
		return QString();
	}
	auto result = link.mid(prefix.size());
	while (result.endsWith('/')) {
		result.chop(1);
	}
	return result;
}

} // namespace Window
