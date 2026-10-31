// This file is part of Shingo, a native Signal client.
//
// C API of libshingocalls, see calls/src/lib.rs.
#pragma once

#include "core/core_api.h"

extern "C" {

struct ShingoCalls;

ShingoCalls *shingo_calls_new(void (*wake)(void *context), void *wake_context);
void shingo_calls_free(ShingoCalls *calls);
void shingo_calls_send(ShingoCalls *calls, const uint8_t *data, size_t len);
ShingoBuffer shingo_calls_take_events(ShingoCalls *calls);
void shingo_calls_buffer_free(ShingoBuffer buffer);
ShingoBuffer shingo_calls_query(const uint8_t *data, size_t len);
void shingo_calls_send_video_frame(
	ShingoCalls *calls,
	uint32_t width,
	uint32_t height,
	const uint8_t *rgba);
bool shingo_calls_receive_video_frame(
	ShingoCalls *calls,
	uint32_t demux_id,
	uint8_t *rgba,
	size_t capacity,
	uint32_t *width,
	uint32_t *height);

} // extern "C"
