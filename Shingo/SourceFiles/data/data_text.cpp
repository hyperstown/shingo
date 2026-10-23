// This file is part of Shingo, a native Signal client.
#include "data/data_text.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "ui/widgets/fields/input_field.h"

namespace Data {
namespace {

const auto kMentionScheme = u"shingo-mention:"_q;

// The character a mention stands on in the body.
constexpr auto kMentionPlaceholder = QChar(0xFFFC);

// What a hidden spoiler shows outside the chat, like Signal does.
const auto kSpoilerBlocks = u"■■■■"_q;

[[nodiscard]] EntityType EntityOf(TextStyle style) {
	switch (style) {
	case TextStyle::Bold: return EntityType::Bold;
	case TextStyle::Italic: return EntityType::Italic;
	case TextStyle::Spoiler: return EntityType::Spoiler;
	case TextStyle::Strikethrough: return EntityType::StrikeOut;
	case TextStyle::Monospace: return EntityType::Code;
	}
	Unexpected("Style in EntityOf.");
}

[[nodiscard]] QString TagOf(TextStyle style) {
	using Field = Ui::InputField;
	switch (style) {
	case TextStyle::Bold: return Field::kTagBold;
	case TextStyle::Italic: return Field::kTagItalic;
	case TextStyle::Spoiler: return Field::kTagSpoiler;
	case TextStyle::Strikethrough: return Field::kTagStrikeOut;
	case TextStyle::Monospace: return Field::kTagCode;
	}
	Unexpected("Style in TagOf.");
}

[[nodiscard]] std::optional<TextStyle> StyleOfTag(QStringView tag) {
	using Field = Ui::InputField;
	if (tag == Field::kTagBold) {
		return TextStyle::Bold;
	} else if (tag == Field::kTagItalic) {
		return TextStyle::Italic;
	} else if (tag == Field::kTagSpoiler) {
		return TextStyle::Spoiler;
	} else if (tag == Field::kTagStrikeOut) {
		return TextStyle::Strikethrough;
	} else if (tag == Field::kTagCode || tag.startsWith(Field::kTagPre)) {
		return TextStyle::Monospace;
	}
	return std::nullopt;
}

// The body with mentions spelled out, and where each range landed in it.
struct Spelled {
	QString text;
	struct Range {
		int from = 0;
		int till = 0;
		BodyRange source;
	};
	std::vector<Range> ranges;
};

[[nodiscard]] Spelled SpellMentions(
		not_null<const Session*> session,
		const FormattedText &text) {
	auto mentions = std::vector<BodyRange>();
	for (const auto &range : text.ranges) {
		if (!range.mention.isEmpty()) {
			mentions.push_back(range);
		}
	}
	ranges::sort(mentions, ranges::less(), &BodyRange::start);

	// Each mention's replacement: where it was, and how much it grew.
	auto result = Spelled();
	auto shifts = std::vector<std::pair<int, int>>();
	auto position = 0;
	for (const auto &mention : mentions) {
		if (mention.start < position
			|| mention.start + mention.length > text.body.size()) {
			continue;
		}
		result.text += text.body.mid(position, mention.start - position);
		const auto name = u"@"_q + (session->isSelf(mention.mention)
			? session->service()->selfProfile().name
			: session->name(mention.mention));
		result.text += name;
		position = mention.start + mention.length;
		shifts.emplace_back(position, int(name.size()) - mention.length);
	}
	result.text += text.body.mid(position);

	// Positions at or after a replaced mention's end move with it.
	const auto map = [&](int offset) {
		auto result = offset;
		for (const auto &[end, delta] : shifts) {
			if (offset >= end) {
				result += delta;
			}
		}
		return result;
	};
	for (const auto &range : text.ranges) {
		const auto till = range.start + range.length;
		if (range.length <= 0 || till > text.body.size()) {
			continue;
		}
		result.ranges.push_back({
			.from = map(range.start),
			.till = map(till),
			.source = range,
		});
	}
	ranges::sort(result.ranges, ranges::less(), &Spelled::Range::from);
	return result;
}

} // namespace

QString MentionUrl(const QString &id) {
	return kMentionScheme + id;
}

QString MentionFromUrl(const QString &url) {
	return url.startsWith(kMentionScheme)
		? url.mid(kMentionScheme.size())
		: QString();
}

TextWithEntities RichText(
		not_null<const Session*> session,
		const FormattedText &text) {
	const auto spelled = SpellMentions(session, text);
	auto result = TextWithEntities{ spelled.text };
	if (result.text.isEmpty()) {
		return result;
	}
	for (const auto &range : spelled.ranges) {
		const auto length = range.till - range.from;
		if (!range.source.mention.isEmpty()) {
			result.entities.push_back(EntityInText(
				EntityType::CustomUrl,
				range.from,
				length,
				MentionUrl(range.source.mention)));
		} else if (range.source.style) {
			result.entities.push_back(EntityInText(
				EntityOf(*range.source.style),
				range.from,
				length));
		}
	}
	// Links are found here, the text engine only draws them. Parsing
	// drops what it finds when the text has entities, so it gets the
	// bare text.
	auto links = TextWithEntities{ result.text };
	TextUtilities::ParseEntities(links, TextParseLinks);
	for (const auto &link : links.entities) {
		const auto taken = ranges::any_of(result.entities, [&](
				const EntityInText &entity) {
			return (entity.type() == EntityType::CustomUrl
					|| entity.type() == EntityType::Code)
				&& (entity.offset() < link.offset() + link.length())
				&& (link.offset() < entity.offset() + entity.length());
		});
		if (!taken) {
			result.entities.push_back(link);
		}
	}
	ranges::stable_sort(result.entities, ranges::less(), &EntityInText::offset);
	return result;
}

QString PlainText(
		not_null<const Session*> session,
		const FormattedText &text,
		bool hideSpoilers) {
	auto rich = RichText(session, text);
	if (!hideSpoilers) {
		return rich.text;
	}
	// From the end, so that earlier offsets stay right.
	auto till = int(rich.text.size());
	for (auto i = rich.entities.rbegin(); i != rich.entities.rend(); ++i) {
		const auto end = i->offset() + i->length();
		if (i->type() != EntityType::Spoiler || end > till) {
			continue;
		}
		rich.text.replace(i->offset(), i->length(), kSpoilerBlocks);
		till = i->offset();
	}
	return rich.text;
}

TextWithTags ComposeText(
		not_null<const Session*> session,
		const FormattedText &text) {
	const auto spelled = SpellMentions(session, text);

	// The tags a character has, joined like the field joins them.
	const auto size = int(spelled.text.size());
	auto marks = std::vector<QStringList>(size);
	for (const auto &range : spelled.ranges) {
		const auto tag = !range.source.mention.isEmpty()
			? MentionUrl(range.source.mention)
			: range.source.style
			? TagOf(*range.source.style)
			: QString();
		if (tag.isEmpty()) {
			continue;
		}
		for (auto i = range.from; i != std::min(range.till, size); ++i) {
			marks[i].push_back(tag);
		}
	}
	auto result = TextWithTags{ spelled.text };
	for (auto i = 0; i != size;) {
		auto j = i + 1;
		while (j != size && marks[j] == marks[i]) {
			++j;
		}
		if (!marks[i].isEmpty()) {
			result.tags.push_back({ i, j - i, marks[i].join('|') });
		}
		i = j;
	}
	return result;
}

FormattedText ParseComposed(const TextWithTags &text) {
	auto result = FormattedText();
	auto tags = text.tags;
	ranges::sort(tags, ranges::less(), &TextWithTags::Tag::offset);

	// Mentions go back to their placeholder, so the rest shift.
	auto shifts = std::vector<std::pair<int, int>>();
	auto position = 0;
	for (const auto &tag : tags) {
		for (const auto &part : TextUtilities::SplitTags(tag.id)) {
			const auto id = MentionFromUrl(part.toString());
			if (id.isEmpty() || tag.offset < position) {
				continue;
			}
			result.body += text.text.mid(position, tag.offset - position);
			const auto start = int(result.body.size());
			result.body += kMentionPlaceholder;
			result.ranges.push_back({
				.start = start,
				.length = 1,
				.mention = id,
			});
			position = tag.offset + tag.length;
			shifts.emplace_back(position, 1 - tag.length);
		}
	}
	result.body += text.text.mid(position);
	const auto map = [&](int offset) {
		auto result = offset;
		for (const auto &[end, delta] : shifts) {
			if (offset >= end) {
				result += delta;
			}
		}
		return result;
	};

	for (const auto &tag : tags) {
		for (const auto &part : TextUtilities::SplitTags(tag.id)) {
			if (const auto style = StyleOfTag(part)) {
				const auto start = map(tag.offset);
				result.ranges.push_back({
					.start = start,
					.length = map(tag.offset + tag.length) - start,
					.style = style,
				});
			}
		}
	}

	auto leading = 0;
	while (leading < result.body.size() && result.body[leading].isSpace()) {
		++leading;
	}
	auto size = int(result.body.size());
	while (size > leading && result.body[size - 1].isSpace()) {
		--size;
	}
	result.body = result.body.mid(leading, size - leading);
	auto trimmed = std::vector<BodyRange>();
	for (auto range : result.ranges) {
		const auto start = std::clamp(range.start - leading, 0, size - leading);
		const auto till = std::clamp(
			range.start + range.length - leading,
			0,
			size - leading);
		if (till > start) {
			range.start = start;
			range.length = till - start;
			trimmed.push_back(std::move(range));
		}
	}
	result.ranges = std::move(trimmed);
	return result;
}

} // namespace Data
