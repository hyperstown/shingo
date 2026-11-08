// This file is part of Shingo, a native Signal client.
//
// C API of libshingocore, see core/crates/shingo-ffi/src/lib.rs.
#pragma once

#include <cstddef>
#include <cstdint>

extern "C" {

struct ShingoCore;

struct ShingoBuffer {
	uint8_t *data;
	size_t len;
};

ShingoCore *shingo_core_new(
	const uint8_t *data_dir,
	size_t data_dir_len,
	void (*wake)(void *context),
	void *wake_context);
// Why shingo_core_new returned null, as UTF-8.
ShingoBuffer shingo_core_start_error();
void shingo_core_free(ShingoCore *core);
void shingo_core_send(ShingoCore *core, const uint8_t *data, size_t len);
ShingoBuffer shingo_core_take_events(ShingoCore *core);
void shingo_buffer_free(ShingoBuffer buffer);
// A file of ours whose path the core gave, decrypted; any thread.
ShingoBuffer shingo_read_file(const uint8_t *path, size_t len);

} // extern "C"
