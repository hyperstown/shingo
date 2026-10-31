// This file is part of Shingo, a native Signal client.
#pragma once

#include <QtMultimedia/QAudioDevice>
#include <QtMultimedia/QCameraDevice>
#include <QtMultimedia/QMediaDevices>

class QCborMap;

namespace Calls {

// The microphone, speakers and camera calls use, chosen in Settings or in
// a call, like Signal-Desktop's media device settings
// (calling.preload.ts). The first of each list is the system's default.
class Devices final {
public:
	// Commands for the calls library, which plays and records calls;
	// without it there are no microphones or speakers to choose.
	explicit Devices(Fn<void(QCborMap)> send);

	// The calls library's audio_devices event.
	void applyAudioDevices(const QCborMap &event);
	// Lists the audio devices again, as when one came or went.
	void refresh();
	// Sets the chosen ones in the calls library again.
	void apply();

	// Their names, empty when there are none.
	[[nodiscard]] std::vector<QString> microphones() const;
	[[nodiscard]] std::vector<QString> speakers() const;
	[[nodiscard]] std::vector<QString> cameras() const;
	// Indices into the lists above.
	[[nodiscard]] int microphone() const;
	[[nodiscard]] int speaker() const;
	[[nodiscard]] int camera() const;
	void chooseMicrophone(int index);
	void chooseSpeaker(int index);
	void chooseCamera(int index);
	[[nodiscard]] rpl::producer<> changes() const;

	// Where calling sounds play: the speakers the calls use.
	[[nodiscard]] QAudioDevice soundOutput() const;

private:
	struct AudioDevice {
		QString name;
		QString id;
	};

	[[nodiscard]] static std::vector<QString> Names(
		const std::vector<AudioDevice> &list);

	const Fn<void(QCborMap)> _send;
	std::vector<AudioDevice> _inputs;
	std::vector<AudioDevice> _outputs;
	QMediaDevices _media;
	rpl::event_stream<> _changes;

};

// The camera to open, as chosen in Settings: the system's default if that
// one is gone.
[[nodiscard]] QCameraDevice ChosenCamera();

} // namespace Calls
