// This file is part of Shingo, a native Signal client.
#pragma once

namespace Editor {

// A photo to change before it's sent, covering `parent`, with what
// Signal-Desktop's MediaEditor has: cropping (freely, square or 9:16),
// turning and flipping, drawing with a pen or a highlighter, and texts in
// three styles, with undo and redo. `done` gets the result; closing it
// drops the changes.
void Show(
	not_null<QWidget*> parent,
	QImage image,
	Fn<void(QImage)> done);

} // namespace Editor
