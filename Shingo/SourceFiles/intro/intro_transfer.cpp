// This file is part of Shingo, a native Signal client.
#include "intro/intro_transfer.h"

#include "core/core_service.h"
#include "ui/effects/animations.h"
#include "ui/effects/radial_animation.h"
#include "ui/layers/generic_box.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/labels.h"
#include "ui/format.h"
#include "ui/logo.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "styles/palette.h"
#include "styles/style_layers.h"
#include "styles/style_shingo.h"
#include "styles/style_widgets.h"

namespace Intro {
namespace {

constexpr auto kProgressDuration = crl::time(200);

using Progress = Core::TransferProgress;
using Step = Progress::Step;

[[nodiscard]] QString HintText(const Progress &progress) {
	switch (progress.step) {
	case Step::Waiting:
		return u"Preparing to download…"_q;
	case Step::Downloading:
		if (progress.total <= 0) {
			return u"Downloading…"_q;
		}
		return u"Downloading %1 of %2 (%3%)…"_q
			.arg(Ui::FormatSize(progress.current))
			.arg(Ui::FormatSize(progress.total))
			.arg(progress.current * 100 / progress.total);
	case Step::Processing:
		return u"Finalizing message transfer…"_q;
	}
	Unexpected("Step in HintText.");
}

// How much of the circle is filled, none while there's no telling.
[[nodiscard]] std::optional<float64> Fraction(const Progress &progress) {
	if (progress.step == Step::Waiting || progress.total <= 0) {
		return std::nullopt;
	}
	return std::clamp(progress.current / float64(progress.total), 0., 1.);
}

// The logo in a ring that fills up, or spins while there's no telling.
[[nodiscard]] not_null<Ui::RpWidget*> CreateProgressWidget(
		not_null<QWidget*> parent,
		rpl::producer<std::optional<float64>> fractions) {
	struct State {
		explicit State(Fn<void()> callback)
		: waiting(callback, st::transferRadial) {
		}

		QImage logo = Ui::Logo(st::transferLogoSize);
		Ui::InfiniteRadialAnimation waiting;
		Ui::Animations::Simple filled;
		float64 fraction = 0.;
		bool known = false;
	};
	const auto result = Ui::CreateChild<Ui::RpWidget>(parent.get());
	const auto state = result->lifetime().make_state<State>(
		[=] { result->update(); });
	result->resize(st::transferRadial.size);

	std::move(
		fractions
	) | rpl::on_next([=](std::optional<float64> fraction) {
		if (!fraction) {
			state->known = false;
			state->filled.stop();
			if (!state->waiting.animating()) {
				state->waiting.start();
			}
		} else {
			const auto from = state->known
				? state->filled.value(state->fraction)
				: 0.;
			state->known = true;
			state->waiting.stop(anim::type::instant);
			state->fraction = *fraction;
			state->filled.stop();
			state->filled.start(
				[=] { result->update(); },
				from,
				*fraction,
				kProgressDuration);
		}
		result->update();
	}, result->lifetime());

	result->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(result);
		auto hq = PainterHighQualityEnabler(p);

		const auto line = st::transferRadial.thickness;
		const auto ring = QRectF(result->rect()).marginsRemoved(
			{ line / 2., line / 2., line / 2., line / 2. });
		p.setPen(QPen(st::transferTrackFg->c, line));
		p.setBrush(Qt::NoBrush);
		p.drawEllipse(ring);
		if (state->known) {
			const auto value = state->filled.value(state->fraction);
			auto pen = QPen(st::transferRadial.color, line);
			pen.setCapStyle(Qt::RoundCap);
			p.setPen(pen);
			p.drawArc(
				ring,
				90 * 16,
				-int(base::SafeRound(value * 360 * 16)));
		} else {
			Ui::InfiniteRadialAnimation::Draw(
				p,
				state->waiting.computeState(),
				ring.toRect().topLeft(),
				ring.toRect().size(),
				result->width(),
				st::transferRadial.color->p,
				line);
		}
		const auto logo = st::transferLogoSize;
		p.drawImage(
			QRect(
				(result->width() - logo) / 2,
				(result->height() - logo) / 2,
				logo,
				logo),
			state->logo);
	}, result->lifetime());

	return result;
}

void CenterAt(
		not_null<Ui::RpWidget*> parent,
		not_null<Ui::RpWidget*> child,
		int top) {
	rpl::combine(
		parent->sizeValue(),
		child->widthValue()
	) | rpl::on_next([=](QSize size, int width) {
		child->moveToLeft((size.width() - width) / 2, top);
	}, child->lifetime());
}

} // namespace

TransferWidget::TransferWidget(
	QWidget *parent,
	not_null<Core::Service*> service,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox)
: RpWidget(parent)
, _service(service)
, _showBox(std::move(showBox)) {
	setupControls();
}

void TransferWidget::setupControls() {
	const auto progress = CreateProgressWidget(
		this,
		rpl::combine(
			_service->transferProgressValue(),
			_canceling.value()
		) | rpl::map([](const Progress &progress, bool canceling) {
			return canceling ? std::nullopt : Fraction(progress);
		}));
	CenterAt(this, progress, st::transferProgressTop);

	const auto title = Ui::CreateChild<Ui::FlatLabel>(
		this,
		u"Syncing messages"_q,
		st::linkTitle);
	CenterAt(this, title, st::transferTitleTop);

	const auto hint = Ui::CreateChild<Ui::FlatLabel>(
		this,
		rpl::combine(
			_service->transferProgressValue(),
			_canceling.value()
		) | rpl::map([](const Progress &progress, bool canceling) {
			return canceling ? u"Canceling…"_q : HintText(progress);
		}),
		st::transferHint);
	CenterAt(this, hint, st::transferHintTop);

	const auto description = Ui::CreateChild<Ui::FlatLabel>(
		this,
		u"This may take a few minutes"_q,
		st::transferDescription);
	CenterAt(this, description, st::transferDescriptionTop);

	const auto security = Ui::CreateChild<Ui::FlatLabel>(
		this,
		u"Messages and chat info are protected by end-to-end "
		"encryption, including the sync process."_q,
		st::transferSecurity);
	const auto cancelLink = Ui::CreateChild<Ui::LinkButton>(
		this,
		u"Cancel"_q);
	cancelLink->setClickedCallback([=] {
		confirmCancel();
	});
	_canceling.value(
	) | rpl::on_next([=](bool canceling) {
		cancelLink->setVisible(!canceling);
		description->setVisible(!canceling);
	}, cancelLink->lifetime());
	rpl::combine(
		sizeValue(),
		security->sizeValue(),
		cancelLink->widthValue()
	) | rpl::on_next([=](QSize size, QSize securitySize, int cancelWidth) {
		security->resizeToWidth(std::min(
			size.width(),
			st::transferSecurity.minWidth));
		const auto cancelTop = size.height()
			- st::transferCancelBottom
			- cancelLink->height();
		cancelLink->moveToLeft((size.width() - cancelWidth) / 2, cancelTop);
		security->moveToLeft(
			(size.width() - security->width()) / 2,
			cancelTop - st::transferSecuritySkip - securitySize.height());
	}, cancelLink->lifetime());

	_service->transferFailures(
	) | rpl::on_next([=](const Core::TransferFailure &failure) {
		_canceling = false;
		const auto retriable = failure.retriable;
		_showBox(Box([=](not_null<Ui::GenericBox*> box) {
			box->setTitle(rpl::single(u"Error transferring your messages"_q));
			box->addRow(object_ptr<Ui::FlatLabel>(
				box,
				rpl::single(retriable
					? u"Your messages could not be transferred. Check "
						"your internet connection and try again."_q
					: u"Your messages could not be transferred due to an "
						"error. Try again by re-linking this desktop."_q),
				st::boxLabel));
			box->setCloseByEscape(false);
			box->setCloseByOutsideClick(false);
			box->addButton(rpl::single(u"Retry"_q), [=] {
				box->closeBox();
				if (retriable) {
					_service->retryTransfer();
				} else {
					cancel();
				}
			});
			if (retriable) {
				box->addButton(rpl::single(u"Cancel linking"_q), [=] {
					box->closeBox();
					confirmCancel();
				});
			}
		}));
	}, lifetime());
}

void TransferWidget::confirmCancel() {
	_showBox(Box([=](not_null<Ui::GenericBox*> box) {
		box->setTitle(rpl::single(u"Cancel device linking?"_q));
		box->addRow(object_ptr<Ui::FlatLabel>(
			box,
			rpl::single(u"If you choose to cancel, this device will not be "
				"linked and no messages or media will be transferred."_q),
			st::boxLabel));
		box->addButton(rpl::single(u"Cancel linking"_q), [=] {
			box->closeBox();
			cancel();
		}, st::attentionBoxButton);
		box->addButton(rpl::single(u"Continue linking"_q), [=] {
			box->closeBox();
		});
	}));
}

void TransferWidget::cancel() {
	if (_canceling.current()) {
		return;
	}
	_canceling = true;
	_service->cancelTransfer();
}

} // namespace Intro
