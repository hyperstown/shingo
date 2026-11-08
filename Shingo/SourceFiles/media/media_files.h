// This file is part of Shingo, a native Signal client.
#pragma once

namespace Media {

// Our copies of attachments and avatars are encrypted on disk and the
// core decrypts them: the contents of a file whose path it gave, empty
// when it can't be read. Any thread.
[[nodiscard]] QByteArray ReadFile(const QString &path);

// Writes the decrypted file to `target`, for Save As.
bool SaveFile(const QString &path, const QString &target);

// Opens it in the app the system has for it: a decrypted copy named
// `name`, readable only by us, under the temporary directory, which is
// cleared at startup.
void OpenFile(const QString &path, const QString &name);

} // namespace Media
