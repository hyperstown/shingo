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

// A profile or group picture like Signal-Desktop's processImageFile
// makes it: the middle square of the image, at most 512 pixels a side, as
// a JPEG under tmp/ for the core. Empty if it couldn't be saved.
[[nodiscard]] QString PrepareAvatar(const QImage &original);

// The picture a reply sends of what it quotes, like Signal-Desktop's
// makeImageThumbnail: the middle square of a photo, sticker or video's
// first frame, 150 pixels a side, as a PNG under tmp/. Empty for other
// attachments.
[[nodiscard]] QString PrepareQuoteThumbnail(
	const Data::Attachment &attachment);

// Where prepared files wait until the core has copied them.
[[nodiscard]] QString TemporaryDir();
void ClearTemporaryDir();

} // namespace Media
