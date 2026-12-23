// This file is part of Shingo, a native Signal client.
#pragma once

namespace Core {
class Service;
} // namespace Core

namespace Ui {
class GenericBox;
} // namespace Ui

namespace Window {

// Signal's server wants a captcha before it takes more messages from us:
// opens the page to solve one, like Signal-Desktop's CaptchaDialog. Closes
// once the server looked at it.
void CaptchaBox(
	not_null<Ui::GenericBox*> box,
	not_null<Core::Service*> service);

// The captcha in the link that page leads to, or nothing.
[[nodiscard]] QString CaptchaFromLink(const QString &link);

} // namespace Window
