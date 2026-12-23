// This file is part of Shingo, a native Signal client.
#include "info/info_safety_box.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "qr/qr_generate.h"
#include "ui/layers/generic_box.h"
#include "ui/widgets/labels.h"
#include "ui/painter.h"

#if __has_include(<qrcodegen.hpp>)
#include <qrcodegen.hpp>
#else
#include <QrCode.hpp>
#endif

#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_info.h"
#include "styles/style_layers.h"

namespace Info {
namespace {

// Signal shows the sixty digits in twelve blocks of five.
constexpr auto kBlockSize = 5;
constexpr auto kBlocksPerLine = 4;

// The scannable safety number is binary, which Qr::Encode can't take.
[[nodiscard]] QImage RenderQr(const QByteArray &bytes, int size) {
	using namespace qrcodegen;
	const auto qr = QrCode::encodeBinary(
		std::vector<std::uint8_t>(bytes.begin(), bytes.end()),
		QrCode::Ecc::MEDIUM);
	auto data = Qr::Data{ .size = qr.getSize() };
	data.values.reserve(data.size * data.size);
	for (auto row = 0; row != data.size; ++row) {
		for (auto column = 0; column != data.size; ++column) {
			data.values.push_back(qr.getModule(row, column));
		}
	}
	const auto pixel = std::max(size / data.size, 1)
		* style::DevicePixelRatio();
	auto image = Qr::Generate(data, pixel, Qt::black, Qt::white);
	image.setDevicePixelRatio(style::DevicePixelRatio());
	return image;
}

[[nodiscard]] QStringList DigitLines(const QString &digits) {
	auto lines = QStringList();
	auto blocks = QStringList();
	for (auto start = 0; start < digits.size(); start += kBlockSize) {
		blocks.push_back(digits.mid(start, kBlockSize));
		if (blocks.size() == kBlocksPerLine) {
			lines.push_back(blocks.join(u"  "_q));
			blocks.clear();
		}
	}
	if (!blocks.isEmpty()) {
		lines.push_back(blocks.join(u"  "_q));
	}
	return lines;
}

// The code to scan with the digits under it.
class NumberWidget final : public Ui::RpWidget {
public:
	using RpWidget::RpWidget;

	void setNumber(const Data::SafetyNumber &number);

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;

private:
	QImage _qr;
	QStringList _lines;

};

void NumberWidget::setNumber(const Data::SafetyNumber &number) {
	_qr = number.digits.isEmpty()
		? QImage()
		: RenderQr(
			number.qr,
			st::infoSafetyQrSize - 2 * st::infoSafetyQrPadding);
	_lines = DigitLines(number.digits);
	resizeToWidth(width());
	update();
}

int NumberWidget::resizeGetHeight(int newWidth) {
	if (_lines.isEmpty()) {
		return 0;
	}
	const auto font = st::infoSafetyDigitsFont->monospace();
	return st::infoSafetyQrSize
		+ st::infoSafetyDigitsSkip
		+ int(_lines.size()) * font->height
		+ st::infoSafetyDigitsSkip;
}

void NumberWidget::paintEvent(QPaintEvent *e) {
	if (_lines.isEmpty()) {
		return;
	}
	auto p = QPainter(this);
	const auto size = st::infoSafetyQrSize;
	const auto qr = QRect((width() - size) / 2, 0, size, size);
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(Qt::white);
		p.drawRoundedRect(qr, st::boxRadius, st::boxRadius);
	}
	const auto image = _qr.size() / style::DevicePixelRatio();
	p.drawImage(
		qr.x() + (size - image.width()) / 2,
		qr.y() + (size - image.height()) / 2,
		_qr);

	const auto font = st::infoSafetyDigitsFont->monospace();
	p.setFont(font);
	p.setPen(st::windowBoldFg);
	auto top = size + st::infoSafetyDigitsSkip;
	for (const auto &line : _lines) {
		p.drawText(
			QRect(0, top, width(), font->height),
			line,
			style::al_top);
		top += font->height;
	}
}

} // namespace

void SafetyNumberBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		const QString &conversationId) {
	box->setTitle(rpl::single(u"Safety number"_q));
	box->setWidth(st::boxWideWidth);
	const auto name = session->name(conversationId);
	const auto number = box->addRow(
		object_ptr<NumberWidget>(box),
		st::infoSafetyNumberPadding);
	const auto label = box->addRow(object_ptr<Ui::FlatLabel>(
		box,
		QString(),
		st::boxLabel));
	const auto service = session->service();
	const auto close = [=] {
		box->addButton(rpl::single(u"Close"_q), [=] {
			box->closeBox();
		});
	};
	service->safetyNumberLoaded(
	) | rpl::filter([=](const Data::SafetyNumber &loaded) {
		return (loaded.conversationId == conversationId);
	}) | rpl::on_next([=](const Data::SafetyNumber &loaded) {
		number->setNumber(loaded);
		box->clearButtons();
		if (loaded.digits.isEmpty()) {
			label->setText(u"You'll see your safety number with %1 once "
				"one of you sends a message."_q.arg(name));
			close();
			return;
		}
		label->setText(u"To verify the security of your end-to-end "
			"encryption with %1, compare the numbers above with their "
			"device. They can also scan your code with their device."_q
			.arg(name));
		const auto verified = (loaded.verified
			== Data::VerifiedState::Verified);
		box->addButton(
			rpl::single(verified
				? u"Clear verification"_q
				: u"Mark as verified"_q),
			[=] { service->setVerified(conversationId, !verified); });
		close();
	}, box->lifetime());
	close();
	service->loadSafetyNumber(conversationId);
}

void SafetyChangedBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		const QString &conversationId,
		Fn<void()> send,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox) {
	const auto conversation = session->conversation(conversationId);
	if (!conversation) {
		return;
	}
	const auto untrusted = conversation->untrusted;
	auto names = QStringList();
	for (const auto &id : untrusted) {
		names.push_back(session->name(id));
	}
	box->setTitle(rpl::single(u"Safety number changed"_q));
	const auto text = (untrusted.size() == 1)
		? u"Your safety number with %1 changed. They may have "
			"reinstalled Signal or switched phones, or someone may be "
			"listening in."_q.arg(names.front())
		: u"Your safety numbers with %1 changed. They may have "
			"reinstalled Signal or switched phones, or someone may be "
			"listening in."_q.arg(names.join(u", "_q));
	box->addRow(object_ptr<Ui::FlatLabel>(box, text, st::boxLabel));
	const auto service = session->service();
	const auto answered = box->lifetime().make_state<bool>(false);
	box->addButton(rpl::single(u"Send anyway"_q), [=] {
		*answered = true;
		service->approveSafetyNumbers(conversationId);
		box->closeBox();
		send();
	});
	if (untrusted.size() == 1) {
		// What waits goes once it's verified, or is asked about again.
		const auto contact = untrusted.front();
		box->addButton(rpl::single(u"Verify"_q), [=] {
			*answered = true;
			box->closeBox();
			showBox(Box(SafetyNumberBox, session, contact));
		});
	}
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
	box->boxClosing() | rpl::on_next([=] {
		if (!*answered) {
			service->declineSafetyNumbers(conversationId);
		}
	}, box->lifetime());
}

} // namespace Info
