// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"

class QMimeData;

namespace Media {

// Files the user picked, described for the box that confirms them:
// nothing is re-encoded yet, so the editor gets the original photo.
[[nodiscard]] std::vector<Data::OutgoingFile> DescribeFiles(
	const QStringList &paths);

// Files or a picture from the clipboard or a drop, read off the main
// thread by calling what it returns; null if it has none.
[[nodiscard]] Fn<std::vector<Data::OutgoingFile>()> FilesFromMimeData(
	not_null<const QMimeData*> data);

// A picture from the clipboard or the editor, saved as a PNG under tmp/.
[[nodiscard]] std::optional<Data::OutgoingFile> SaveImage(
	const QImage &image);

// A photo the editor can change and sending re-encodes, as opposed to a
// GIF or a file that only looks like one.
[[nodiscard]] bool IsPhoto(const Data::OutgoingFile &file);

// Signal-Desktop's isImageAttachment or isVideoAttachment: what a message
// can carry several of, as opposed to one file of another kind.
[[nodiscard]] bool IsVisualMedia(const Data::OutgoingFile &file);

// The picture of a photo, turned as its metadata says.
[[nodiscard]] QImage ReadPhoto(const QString &path);

// Files as they're sent. Photos are re-encoded like Signal-Desktop's
// scaleImageToLevel at standard or high quality: scaled down to a size
// Signal accepts and stripped of metadata such as the location.
[[nodiscard]] std::vector<Data::OutgoingFile> PrepareFiles(
	std::vector<Data::OutgoingFile> files,
	bool highQuality);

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
