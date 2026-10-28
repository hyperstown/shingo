// This file is part of Shingo, a native Signal client.
#pragma once

class QPainterPath;

namespace Ui {

// Cuts `image` to `shape`, in the image's logical pixels, with smooth
// edges, which a clip path doesn't give.
[[nodiscard]] QImage MaskedImage(QImage image, const QPainterPath &shape);

} // namespace Ui
