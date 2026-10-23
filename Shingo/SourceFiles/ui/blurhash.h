// This file is part of Shingo, a native Signal client.
#pragma once

namespace Ui {

// Decodes a BlurHash (https://blurha.sh), the blurred preview senders put
// on images, into a small image. Null if the hash is malformed.
[[nodiscard]] QImage DecodeBlurHash(const QString &hash, QSize size);

} // namespace Ui
