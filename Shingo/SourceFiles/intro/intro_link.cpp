// This file is part of Shingo, a native Signal client.
#include "intro/intro_link.h"

#include "core/core_service.h"
#include "qr/qr_generate.h"
#include "ui/effects/animations.h"
#include "ui/effects/radial_animation.h"
#include "ui/layers/generic_box.h"
#include "ui/text/text_utilities.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/labels.h"
#include "ui/wrap/vertical_layout.h"
#include "ui/logo.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "styles/palette.h"
#include "styles/style_dialogs.h"
#include "styles/style_layers.h"
#include "styles/style_shingo.h"
#include "styles/style_widgets.h"

namespace Intro {
namespace {

constexpr auto kQrShowDuration = crl::time(200);

[[nodiscard]] QImage RenderQr(const Qr::Data &data, int pixel, int max) {
	Expects(data.size > 0);

	if (max > 0 && data.size * pixel > max) {
		pixel = std::max(max / data.size, 1);
	}
	const auto qr = Qr::Generate(
		data,
		pixel * style::DevicePixelRatio(),
		Qt::black);
	auto result = QImage(qr.size(), QImage::Format_ARGB32_Premultiplied);
	result.fill(Qt::white);
	{
		auto p = QPainter(&result);
		p.drawImage(QRect(QPoint(), qr.size()), qr);
	}
	return result;
}

[[nodiscard]] QString DefaultDeviceName() {
	const auto host = QSysInfo::machineHostName();
	return host.isEmpty() ? u"Shingo"_q : host;
}

// Shows a spinner until the first url arrives and again after each restart.
[[nodiscard]] not_null<Ui::RpWidget*> CreateQrWidget(
		not_null<QWidget*> parent,
		rpl::producer<QString> urls,
		rpl::producer<> restarts) {
	struct State {
		explicit State(Fn<void()> callback)
		: waiting(callback, st::defaultInfiniteRadialAnimation) {
		}

		QImage previous;
		QImage qr;
		QImage logo = Ui::Logo(st::linkQrCenterSize);
		Ui::Animations::Simple shown;
		Ui::InfiniteRadialAnimation waiting;
	};
	const auto result = Ui::CreateChild<Ui::RpWidget>(parent.get());
	const auto state = result->lifetime().make_state<State>(
		[=] { result->update(); });
	state->waiting.start();

	const auto size = st::linkQrMaxSize + 2 * st::linkQrBackgroundSkip;
	result->resize(size, size);

	std::move(
		urls
	) | rpl::map([](const QString &url) {
		return RenderQr(
			Qr::Encode(url, Qr::Redundancy::Quartile),
			st::linkQrPixel,
			st::linkQrMaxSize);
	}) | rpl::on_next([=](QImage &&image) {
		state->previous = std::move(state->qr);
		state->qr = std::move(image);
		state->waiting.stop();
		state->shown.stop();
		state->shown.start(
			[=] { result->update(); },
			0.,
			1.,
			kQrShowDuration);
	}, result->lifetime());

	std::move(
		restarts
	) | rpl::on_next([=] {
		state->previous = QImage();
		state->qr = QImage();
		state->shown.stop();
		state->waiting.start();
		result->update();
	}, result->lifetime());

	result->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(result);
		auto hq = PainterHighQualityEnabler(p);

		const auto has = !state->qr.isNull();
		const auto shown = has ? state->shown.value(1.) : 0.;
		const auto side = st::linkQrMaxSize;
		const auto size = has
			? (state->qr.size() / style::DevicePixelRatio())
			: QSize(side, side);
		const auto qr = QRect(
			(result->width() - size.width()) / 2,
			(result->height() - size.height()) / 2,
			size.width(),
			size.height());
		const auto skip = st::linkQrBackgroundSkip;
		const auto radius = st::linkQrBackgroundRadius;
		p.setPen(Qt::NoPen);
		p.setBrush(Qt::white);
		p.drawRoundedRect(
			qr.marginsAdded({ skip, skip, skip, skip }),
			radius,
			radius);
		if (has) {
			if (shown == 1.) {
				state->previous = QImage();
			} else if (!state->previous.isNull()) {
				p.drawImage(qr, state->previous);
			}
			p.setOpacity(shown);
			p.drawImage(qr, state->qr);
			p.setOpacity(1.);
			const auto center = st::linkQrCenterSize;
			const auto logo = QRect(
				qr.x() + (qr.width() - center) / 2,
				qr.y() + (qr.height() - center) / 2,
				center,
				center);
			const auto ring = st::linkQrCenterRing;
			p.setBrush(Qt::white);
			p.drawEllipse(logo.marginsAdded({ ring, ring, ring, ring }));
			p.drawImage(logo.topLeft(), state->logo);
		}
		if (!anim::Disabled() && state->waiting.animating()) {
			const auto line = st::radialLine;
			const auto radial = state->waiting.computeState();
			const auto center = QRect(
				(result->width() - st::radialSize.width()) / 2,
				(result->height() - st::radialSize.height()) / 2,
				st::radialSize.width(),
				st::radialSize.height());
			auto pen = QPen(st::windowBgActive->c);
			pen.setWidth(line);
			pen.setCapStyle(Qt::RoundCap);
			p.setOpacity(radial.shown * (1. - shown));
			p.setPen(pen);
			p.drawArc(center, radial.arcFrom, radial.arcLength);
			p.setOpacity(1.);
		}
	}, result->lifetime());

	return result;
}

} // namespace

LinkWidget::LinkWidget(QWidget *parent, not_null<Core::Service*> service)
: RpWidget(parent)
, _service(service) {
	setupControls();
	if (_service->state() == Core::State::Relinking) {
		setupBack();
	}
	start();
}

LinkWidget::~LinkWidget() {
	_service->cancelLinking();
}

void LinkWidget::setTitleControlsSkip(int skip) {
	_titleControlsSkip = skip;
}

void LinkWidget::setupBack() {
	const auto back = Ui::CreateChild<Ui::IconButton>(this, st::dialogsBack);
	back->setClickedCallback([service = _service] {
		// It takes this widget away.
		crl::on_main(service, [=] { service->cancelRelinking(); });
	});
	_titleControlsSkip.value(
	) | rpl::on_next([=](int skip) {
		back->moveToLeft(
			skip + st::dialogsMenuToggleLeft,
			(st::dialogsHeaderHeight - back->height()) / 2);
	}, back->lifetime());
}

void LinkWidget::start() {
	_restarts.fire({});
	_service->startLinking(DefaultDeviceName());
}

void LinkWidget::setupControls() {
	const auto qr = CreateQrWidget(
		this,
		_service->linkUrls(),
		_restarts.events());
	sizeValue(
	) | rpl::on_next([=](QSize size) {
		qr->moveToLeft((size.width() - qr->width()) / 2, st::linkQrTop);
	}, qr->lifetime());

	const auto title = Ui::CreateChild<Ui::FlatLabel>(
		this,
		u"Scan this code with Signal on your phone"_q,
		st::linkTitle);
	rpl::combine(
		sizeValue(),
		title->widthValue()
	) | rpl::on_next([=](QSize size, int titleWidth) {
		title->moveToLeft((size.width() - titleWidth) / 2, st::linkTitleTop);
	}, title->lifetime());

	const auto steps = Ui::CreateChild<Ui::VerticalLayout>(this);
	const auto texts = {
		u"Open Signal on your phone."_q,
		u"Go to Settings → Linked devices."_q,
		u"Tap “Link a new device” and scan the code."_q,
	};
	auto index = 0;
	for (const auto &text : texts) {
		const auto label = steps->add(
			object_ptr<Ui::FlatLabel>(steps, text, st::linkStep),
			st::linkStepMargins);
		const auto number = Ui::CreateChild<Ui::FlatLabel>(
			steps,
			QString::number(++index) + '.',
			st::defaultFlatLabel);
		rpl::combine(
			number->widthValue(),
			label->positionValue()
		) | rpl::on_next([=](int width, QPoint position) {
			number->moveToLeft(
				position.x() - width - st::normalFont->spacew,
				position.y());
		}, number->lifetime());
	}
	steps->resizeToWidth(st::linkStepsWidth);
	rpl::combine(
		sizeValue(),
		steps->widthValue()
	) | rpl::on_next([=](QSize size, int stepsWidth) {
		steps->moveToLeft((size.width() - stepsWidth) / 2, st::linkStepsTop);
	}, steps->lifetime());

	const auto error = Ui::CreateChild<Ui::FlatLabel>(
		this,
		QString(),
		st::linkError);
	const auto retry = Ui::CreateChild<Ui::LinkButton>(
		this,
		u"Get a new code"_q);
	error->hide();
	retry->hide();
	retry->setClickedCallback([=] {
		error->hide();
		retry->hide();
		start();
	});
	_service->linkFailures(
	) | rpl::on_next([=](const Core::LinkFailure &failure) {
		error->setText(failure.expired
			? u"The code expired."_q
			: failure.otherAccount
			? u"The chats here belong to another account."_q
			: (u"Couldn't link: "_q + failure.reason));
		error->show();
		retry->show();
	}, lifetime());
	rpl::combine(
		sizeValue(),
		error->sizeValue(),
		retry->widthValue()
	) | rpl::on_next([=](QSize size, QSize errorSize, int retryWidth) {
		error->resizeToWidth(std::min(size.width(), st::linkError.minWidth));
		error->moveToLeft(
			(size.width() - error->width()) / 2,
			st::linkErrorTop);
		retry->moveToLeft(
			(size.width() - retryWidth) / 2,
			st::linkErrorTop + error->height() + st::linkRetrySkip);
	}, retry->lifetime());
}

void RelinkBox(
		not_null<Ui::GenericBox*> box,
		not_null<Core::Service*> service) {
	box->setTitle(rpl::single(u"Link Shingo again"_q));
	box->setWidth(st::boxWideWidth);
	box->addRow(object_ptr<Ui::FlatLabel>(
		box,
		rpl::single(TextWithEntities{ u"You can keep the chats on this "
			"computer as they are, or transfer your phone's message "
			"history, which will "_q }.append(
				Ui::Text::Bold(u"replace"_q)
			).append(u" them. A transfer brings the media of the last 45 "
				"days."_q)),
		st::boxLabel));
	const auto relink = [=](bool keep) {
		box->closeBox();
		// The chats' windows close then, and this box may be in one.
		crl::on_main(service, [=] { service->relink(keep); });
	};
	box->addButton(rpl::single(u"Keep chats"_q), [=] { relink(true); });
	box->addButton(rpl::single(u"Transfer"_q), [=] { relink(false); });
	box->addLeftButton(rpl::single(u"Cancel"_q), [=] { box->closeBox(); });
}

} // namespace Intro
