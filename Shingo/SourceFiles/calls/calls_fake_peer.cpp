// This file is part of Shingo, a native Signal client.
#include "calls/calls_fake_peer.h"

#include "base/call_delayed.h"
#include "calls/calls_api.h"
#include "styles/palette.h"

#include <QtCore/QCborArray>
#include <QtCore/QCborMap>
#include <QtCore/QCborValue>

namespace Calls {
namespace {

constexpr auto kAnswerDelay = crl::time(2000);
constexpr auto kFrameInterval = crl::time(66);
constexpr auto kFrameWidth = 640;
constexpr auto kFrameHeight = 480;
constexpr auto kBarWidth = 48;
constexpr auto kDevice = 1;

// RingRTC only needs the two sides to agree on the identity keys.
[[nodiscard]] QByteArray OurKey() {
	return QByteArray(32, 1);
}

[[nodiscard]] QByteArray PeerKey() {
	return QByteArray(32, 2);
}

} // namespace

FakePeer::FakePeer(QString selfId, Fn<void(QCborMap)> deliver)
: _selfId(std::move(selfId))
, _deliver(std::move(deliver))
, _calls(shingo_calls_new(&FakePeer::Wake, this))
, _frameTimer([=] { sendFrame(); }) {
}

FakePeer::~FakePeer() {
	shingo_calls_free(base::take(_calls));
}

bool FakePeer::valid() const {
	return _calls != nullptr;
}

void FakePeer::Wake(void *context) {
	const auto peer = static_cast<FakePeer*>(context);
	crl::on_main(peer, [=] {
		peer->processEvents();
	});
}

void FakePeer::processEvents() {
	const auto buffer = shingo_calls_take_events(_calls);
	const auto events = QCborValue::fromCbor(QByteArray::fromRawData(
		reinterpret_cast<const char*>(buffer.data),
		qsizetype(buffer.len))).toArray();
	shingo_calls_buffer_free(buffer);
	for (const auto &event : events) {
		handleEvent(event.toMap());
	}
}

void FakePeer::send(const QCborMap &command) {
	const auto bytes = command.toCborValue().toCbor();
	shingo_calls_send(
		_calls,
		reinterpret_cast<const uint8_t*>(bytes.constData()),
		bytes.size());
}

void FakePeer::receive(const QCborMap &signal) {
	send(QCborMap{
		{ u"type"_q, u"received_signal"_q },
		{ u"peer"_q, _selfId },
		{ u"call_id"_q, signal[u"call_id"_q] },
		{ u"sender_device"_q, kDevice },
		{ u"receiver_device"_q, kDevice },
		{ u"age_secs"_q, 0 },
		{ u"signal"_q, signal[u"signal"_q] },
		{ u"sender_identity_key"_q, OurKey() },
		{ u"receiver_identity_key"_q, PeerKey() },
	});
}

void FakePeer::startCall(bool video) {
	_calling = true;
	base::call_delayed(kAnswerDelay, this, [=] {
		send(QCborMap{
			{ u"type"_q, u"start_call"_q },
			{ u"peer"_q, _selfId },
			{ u"video"_q, video },
			{ u"local_device"_q, kDevice },
		});
	});
}

void FakePeer::setAnswering(bool answering) {
	_answering = answering;
}

void FakePeer::handleEvent(const QCborMap &event) {
	const auto type = event[u"type"_q].toString();
	if (type == u"send_signal"_q) {
		_deliver(QCborMap{
			{ u"call_id"_q, event[u"call_id"_q] },
			{ u"sender_device"_q, kDevice },
			{ u"receiver_device"_q, kDevice },
			{ u"age_secs"_q, 0 },
			{ u"signal"_q, event[u"signal"_q] },
			{ u"sender_identity_key"_q, PeerKey() },
			{ u"receiver_identity_key"_q, OurKey() },
		});
		send(QCborMap{
			{ u"type"_q, u"message_sent"_q },
			{ u"call_id"_q, event[u"call_id"_q] },
		});
	} else if (type == u"outgoing_call"_q || type == u"incoming_call"_q) {
		_callId = event[u"call_id"_q].toInteger();
		send(QCborMap{
			{ u"type"_q, u"proceed"_q },
			{ u"call_id"_q, _callId },
			{ u"ice_servers"_q, QCborArray() },
			{ u"hide_ip"_q, false },
		});
	} else if (type == u"call_state"_q) {
		const auto state = event[u"state"_q].toString();
		if (state == u"ringing"_q && !_calling && _answering) {
			const auto callId = _callId;
			base::call_delayed(kAnswerDelay, this, [=] {
				send(QCborMap{
					{ u"type"_q, u"accept"_q },
					{ u"call_id"_q, callId },
				});
			});
		} else if (state == u"connected"_q) {
			send(QCborMap{
				{ u"type"_q, u"set_video_enabled"_q },
				{ u"enabled"_q, true },
			});
			_frameTimer.callEach(kFrameInterval);
		}
	} else if (type == u"call_ended"_q) {
		_frameTimer.cancel();
		_calling = false;
	}
}

void FakePeer::sendFrame() {
	auto frame = QImage(
		kFrameWidth,
		kFrameHeight,
		QImage::Format_RGBA8888);
	frame.fill(st::activeButtonBg->c);
	{
		auto p = QPainter(&frame);
		const auto left = (_frame++ * 8) % (kFrameWidth + kBarWidth);
		p.fillRect(
			left - kBarWidth,
			0,
			kBarWidth,
			kFrameHeight,
			st::callAnswerBg);
	}
	shingo_calls_send_video_frame(
		_calls,
		frame.width(),
		frame.height(),
		frame.constBits());
}

} // namespace Calls
