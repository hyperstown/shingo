// This file is part of Shingo, a native Signal client.
#pragma once

namespace Ui {

// The app icon rendered at `size` logical pixels for the screen.
[[nodiscard]] QImage Logo(int size);

// The app icon at the sizes window managers ask for.
[[nodiscard]] QIcon LogoIcon();

} // namespace Ui
