// This file is part of Shingo, a native Signal client.
#include "ui/blurhash.h"

#include <cmath>

namespace Ui {
namespace {

constexpr auto kAlphabet = std::string_view(
	"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
	"#$%*+,-.:;=?@[]^_{|}~");

[[nodiscard]] std::optional<int> Decode83(QStringView text) {
	auto result = 0;
	for (const auto ch : text) {
		const auto index = kAlphabet.find(char(ch.unicode()));
		if (ch.unicode() > 127 || index == std::string_view::npos) {
			return std::nullopt;
		}
		result = result * 83 + int(index);
	}
	return result;
}

[[nodiscard]] double SrgbToLinear(int value) {
	const auto v = value / 255.;
	return (v <= 0.04045) ? (v / 12.92) : std::pow((v + 0.055) / 1.055, 2.4);
}

[[nodiscard]] int LinearToSrgb(double value) {
	const auto v = std::clamp(value, 0., 1.);
	const auto result = (v <= 0.0031308)
		? (v * 12.92)
		: (1.055 * std::pow(v, 1. / 2.4) - 0.055);
	return std::clamp(int(std::lround(result * 255.)), 0, 255);
}

[[nodiscard]] double SignPow(double value, double exponent) {
	return std::copysign(std::pow(std::abs(value), exponent), value);
}

} // namespace

QImage DecodeBlurHash(const QString &hash, QSize size) {
	if (hash.size() < 6 || size.isEmpty()) {
		return QImage();
	}
	const auto sizeFlag = Decode83(QStringView(hash).mid(0, 1));
	const auto maximum = Decode83(QStringView(hash).mid(1, 1));
	if (!sizeFlag || !maximum) {
		return QImage();
	}
	const auto countX = (*sizeFlag % 9) + 1;
	const auto countY = (*sizeFlag / 9) + 1;
	if (hash.size() != 4 + 2 * countX * countY) {
		return QImage();
	}
	const auto maximumValue = (*maximum + 1) / 166.;

	struct Color {
		double r = 0.;
		double g = 0.;
		double b = 0.;
	};
	auto colors = std::vector<Color>(countX * countY);
	for (auto i = 0; i != countX * countY; ++i) {
		if (!i) {
			const auto value = Decode83(QStringView(hash).mid(2, 4));
			if (!value) {
				return QImage();
			}
			colors[i] = {
				SrgbToLinear(*value >> 16),
				SrgbToLinear((*value >> 8) & 255),
				SrgbToLinear(*value & 255),
			};
		} else {
			const auto value = Decode83(QStringView(hash).mid(4 + i * 2, 2));
			if (!value) {
				return QImage();
			}
			const auto component = [&](int quantized) {
				return SignPow((quantized - 9) / 9., 2.) * maximumValue;
			};
			colors[i] = {
				component(*value / (19 * 19)),
				component((*value / 19) % 19),
				component(*value % 19),
			};
		}
	}

	auto result = QImage(size, QImage::Format_RGB32);
	const auto width = size.width();
	const auto height = size.height();
	for (auto y = 0; y != height; ++y) {
		auto line = reinterpret_cast<QRgb*>(result.scanLine(y));
		for (auto x = 0; x != width; ++x) {
			auto color = Color();
			for (auto j = 0; j != countY; ++j) {
				const auto basisY = std::cos(M_PI * y * j / height);
				for (auto i = 0; i != countX; ++i) {
					const auto basis = std::cos(M_PI * x * i / width) * basisY;
					const auto &component = colors[i + j * countX];
					color.r += component.r * basis;
					color.g += component.g * basis;
					color.b += component.b * basis;
				}
			}
			line[x] = qRgb(
				LinearToSrgb(color.r),
				LinearToSrgb(color.g),
				LinearToSrgb(color.b));
		}
	}
	return result;
}

} // namespace Ui
