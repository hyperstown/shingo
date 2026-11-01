// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"

namespace Media {

// Describes files the user picked for sending. Photos are re-encoded like
// Signal-Desktop's scaleImageToLevel does: scaled down to a size Signal
// accepts and stripped of metadata such as the location.
[[nodiscard]] std::vector<Data::OutgoingFile> PrepareFiles(
	const QStringList &paths);

// An image pasted from the clipboard, saved for sending.
[[nodiscard]] std::optional<Data::OutgoingFile> PrepareImage(
	const QImage &image);

// A link preview's picture from its website, re-encoded like photos.
[[nodiscard]] std::optional<Data::OutgoingFile> PrepareLinkPreviewImage(
	const QString &path,
	const QString &mime);

// Where prepared files wait until the core has copied them.
[[nodiscard]] QString TemporaryDir();
void ClearTemporaryDir();

} // namespace Media
