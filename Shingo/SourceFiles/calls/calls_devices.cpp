// This file is part of Shingo, a native Signal client.
#include "calls/calls_devices.h"

#include "core/settings.h"

#include <QtCore/QCborArray>
#include <QtCore/QCborMap>

namespace Calls {
namespace {

// Like Signal-Desktop's findBestMatchingAudioDeviceIndex: the default
// stays the default; another device is found by its id, else by name,
// else the default stands in for it.
template <typename List>
[[nodiscard]] int Match(
		const List &list,
		const Core::CallAudioDevice &chosen) {
	if (list.empty() || chosen.index <= 0) {
		return 0;
	}
	for (auto i = 1; i < int(list.size()); ++i) {
		if (!chosen.id.isEmpty() && list[i].id == chosen.id) {
			return i;
		}
	}
	for (auto i = 1; i < int(list.size()); ++i) {
		if (list[i].name == chosen.name) {
			return i;
		}
	}
	return 0;
}

// The calls library names the first "default (…)", Signal-Desktop's
// localizeDefault shows it as "Default (…)".
[[nodiscard]] QString DisplayName(const QString &name, int index) {
	return (index == 0 && name.startsWith(u"default"_q))
		? (u"Default"_q + name.mid(7))
		: name;
}

} // namespace

Devices::Devices(Fn<void(QCborMap)> send)
: _send(std::move(send)) {
	QObject::connect(&_media, &QMediaDevices::videoInputsChanged, [=] {
		_changes.fire({});
	});
	refresh();
}

void Devices::refresh() {
	if (_send) {
		_send(QCborMap{ { u"type"_q, u"list_audio_devices"_q } });
	}
}

void Devices::applyAudioDevices(const QCborMap &event) {
	const auto parse = [](const QCborValue &value) {
		auto result = std::vector<AudioDevice>();
		for (const auto &device : value.toArray()) {
			const auto map = device.toMap();
			result.push_back({
				.name = map[u"name"_q].toString(),
				.id = map[u"id"_q].toString(),
			});
		}
		return result;
	};
	_inputs = parse(event[u"inputs"_q]);
	_outputs = parse(event[u"outputs"_q]);
	apply();
	_changes.fire({});
}

void Devices::apply() {
	if (!_send) {
		return;
	}
	// Signal-Desktop's #selectPreferredDevices.
	if (!_inputs.empty()) {
		_send(QCborMap{
			{ u"type"_q, u"set_audio_input"_q },
			{ u"index"_q, microphone() },
		});
	}
	if (!_outputs.empty()) {
		_send(QCborMap{
			{ u"type"_q, u"set_audio_output"_q },
			{ u"index"_q, speaker() },
		});
	}
}

std::vector<QString> Devices::Names(const std::vector<AudioDevice> &list) {
	auto result = std::vector<QString>();
	for (auto i = 0; i != int(list.size()); ++i) {
		result.push_back(DisplayName(list[i].name, i));
	}
	return result;
}

std::vector<QString> Devices::microphones() const {
	return Names(_inputs);
}

std::vector<QString> Devices::speakers() const {
	return Names(_outputs);
}

std::vector<QString> Devices::cameras() const {
	const auto inputs = QMediaDevices::videoInputs();
	if (inputs.isEmpty()) {
		return {};
	}
	const auto fallback = QMediaDevices::defaultVideoInput();
	auto result = std::vector<QString>{ fallback.isNull()
		? u"Default"_q
		: u"Default (%1)"_q.arg(fallback.description()) };
	for (const auto &device : inputs) {
		result.push_back(device.description());
	}
	return result;
}

int Devices::microphone() const {
	return Match(_inputs, Core::CallMicrophoneSetting());
}

int Devices::speaker() const {
	return Match(_outputs, Core::CallSpeakerSetting());
}

int Devices::camera() const {
	const auto id = Core::CallCameraSetting();
	if (id.isEmpty()) {
		return 0;
	}
	const auto inputs = QMediaDevices::videoInputs();
	for (auto i = 0; i != int(inputs.size()); ++i) {
		if (inputs[i].id() == id) {
			return i + 1;
		}
	}
	return 0;
}

void Devices::chooseMicrophone(int index) {
	if (index < 0 || index >= int(_inputs.size())) {
		return;
	}
	Core::SetCallMicrophoneSetting({
		.index = index,
		.name = _inputs[index].name,
		.id = _inputs[index].id,
	});
	apply();
	_changes.fire({});
}

void Devices::chooseSpeaker(int index) {
	if (index < 0 || index >= int(_outputs.size())) {
		return;
	}
	Core::SetCallSpeakerSetting({
		.index = index,
		.name = _outputs[index].name,
		.id = _outputs[index].id,
	});
	apply();
	_changes.fire({});
}

void Devices::chooseCamera(int index) {
	const auto inputs = QMediaDevices::videoInputs();
	Core::SetCallCameraSetting((index > 0 && index <= int(inputs.size()))
		? inputs[index - 1].id()
		: QByteArray());
	_changes.fire({});
}

rpl::producer<> Devices::changes() const {
	return _changes.events();
}

QAudioDevice Devices::soundOutput() const {
	// Qt and the calls library both name PulseAudio's sinks.
	const auto index = speaker();
	if (index > 0 && index < int(_outputs.size())) {
		for (const auto &device : QMediaDevices::audioOutputs()) {
			if (QString::fromUtf8(device.id()) == _outputs[index].id) {
				return device;
			}
		}
	}
	return QMediaDevices::defaultAudioOutput();
}

QCameraDevice ChosenCamera() {
	const auto id = Core::CallCameraSetting();
	if (!id.isEmpty()) {
		for (const auto &device : QMediaDevices::videoInputs()) {
			if (device.id() == id) {
				return device;
			}
		}
	}
	return QMediaDevices::defaultVideoInput();
}

} // namespace Calls
