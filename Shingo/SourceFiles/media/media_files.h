// This file is part of Shingo, a native Signal client.
#pragma once

namespace Data {
struct Attachment;
} // namespace Data

namespace Media {

// Our copies of attachments and avatars are encrypted on disk and the
// core decrypts them: the contents of a file whose path it gave, empty
// when it can't be read. Any thread.
[[nodiscard]] QByteArray ReadFile(const QString &path);

// Writes the decrypted file to `target`, for Save As.
bool SaveFile(const QString &path, const QString &target);

// Whether some system would run a file of this name. Like Signal-Desktop
// we neither send such files nor let them out of Shingo, and say why.
[[nodiscard]] bool IsDangerous(const QString &name);
[[nodiscard]] QString DangerousText();

// Opens what someone sent in the app the system has for it: a decrypted
// copy, readable only by us, under the temporary directory, which is
// cleared at startup. What the system would run instead, whatever its
// name, it asks where to save.
void OpenAttachment(
	not_null<QWidget*> parent,
	const Data::Attachment &attachment);
void SaveAttachmentAs(
	not_null<QWidget*> parent,
	const Data::Attachment &attachment);

} // namespace Media
