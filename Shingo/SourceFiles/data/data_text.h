// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"
#include "ui/text/text_entity.h"

namespace Data {

class Session;

// A message's text as Signal sends it: a body with styles and mentions
// over UTF-16 ranges, a mention covering a U+FFFC placeholder.
struct FormattedText {
	QString body;
	std::vector<BodyRange> ranges;

	friend bool operator==(
		const FormattedText &,
		const FormattedText &) = default;
};

// Links in message text that open someone's profile.
[[nodiscard]] QString MentionUrl(const QString &id);
// The person a link mentions, empty for other links.
[[nodiscard]] QString MentionFromUrl(const QString &url);

// For drawing: styles as entities, mentions as "@Name" links, and web
// links found in the text. Needs kMarkupTextOptions to keep the styles.
[[nodiscard]] TextWithEntities RichText(
	not_null<const Session*> session,
	const FormattedText &text);

// Mentions spelled out; spoilers hidden as blocks when `hideSpoilers`,
// for notifications and previews.
[[nodiscard]] QString PlainText(
	not_null<const Session*> session,
	const FormattedText &text,
	bool hideSpoilers);

// The composer's view of a message being edited, and back.
// Composed text comes back trimmed.
[[nodiscard]] TextWithTags ComposeText(
	not_null<const Session*> session,
	const FormattedText &text);
[[nodiscard]] FormattedText ParseComposed(const TextWithTags &text);

[[nodiscard]] inline FormattedText MessageText(const Message &message) {
	return { message.body, message.bodyRanges };
}

} // namespace Data
