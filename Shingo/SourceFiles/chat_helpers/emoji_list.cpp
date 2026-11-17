// This file is part of Shingo, a native Signal client.
#include "chat_helpers/emoji_list.h"

#include "core/settings.h"
#include "base/timer.h"
#include "base/unique_qptr.h"
#include "emoji_suggestions_helper.h"
#include "ui/effects/animations.h"
#include "ui/emoji_config.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/scroll_area.h"
#include "ui/widgets/shadow.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include <QtGui/QPainterPath>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_chat_helpers.h"
#include "styles/style_widgets.h"

namespace ChatHelpers {
namespace {

using Ui::Emoji::Section;

constexpr auto kSectionCount = int(Section::Symbols) + 1;
// Three rows of them, like Telegram shows.
constexpr auto kRecentLimit = 27;
// Holding an emoji that has skin tones shows them, like in Telegram.
constexpr auto kColorPickerDelay = crl::time(500);

[[nodiscard]] QString SectionTitle(Section section) {
	switch (section) {
	case Section::Recent: return QString();
	case Section::People: return u"Emoji & People"_q;
	case Section::Nature: return u"Nature"_q;
	case Section::Food: return u"Food & Drink"_q;
	case Section::Activity: return u"Activity"_q;
	case Section::Travel: return u"Travel & Places"_q;
	case Section::Objects: return u"Objects"_q;
	case Section::Symbols: return u"Symbols & Flags"_q;
	}
	return QString();
}

[[nodiscard]] const style::icon &SectionIcon(Section section, bool active) {
	switch (section) {
	case Section::Recent: return active
		? st::emojiCategoryRecentActive
		: st::emojiCategoryRecent;
	case Section::People: return active
		? st::emojiCategoryPeopleActive
		: st::emojiCategoryPeople;
	case Section::Nature: return active
		? st::emojiCategoryNatureActive
		: st::emojiCategoryNature;
	case Section::Food: return active
		? st::emojiCategoryFoodActive
		: st::emojiCategoryFood;
	case Section::Activity: return active
		? st::emojiCategoryActivityActive
		: st::emojiCategoryActivity;
	case Section::Travel: return active
		? st::emojiCategoryTravelActive
		: st::emojiCategoryTravel;
	case Section::Objects: return active
		? st::emojiCategoryObjectsActive
		: st::emojiCategoryObjects;
	case Section::Symbols: return active
		? st::emojiCategorySymbolsActive
		: st::emojiCategorySymbols;
	}
	Unexpected("Emoji section.");
}

[[nodiscard]] base::flat_map<EmojiPtr, EmojiPtr> &Variants() {
	static auto result = [] {
		auto map = base::flat_map<EmojiPtr, EmojiPtr>();
		for (const auto &text : Core::EmojiVariantsSetting()) {
			if (const auto emoji = Ui::Emoji::Find(text)) {
				map.emplace(emoji->original(), emoji);
			}
		}
		return map;
	}();
	return result;
}

void RememberVariant(EmojiPtr variant) {
	auto &map = Variants();
	if (variant->colored()) {
		map[variant->original()] = variant;
	} else {
		map.remove(variant);
	}
	auto list = QStringList();
	for (const auto &[original, chosen] : map) {
		list.push_back(chosen->id());
	}
	Core::SetEmojiVariantsSetting(list);
}

[[nodiscard]] std::vector<EmojiPtr> SearchEmoji(const QString &query) {
	auto result = std::vector<EmojiPtr>();
	const auto lower = query.trimmed().toLower();
	if (lower.isEmpty()) {
		return result;
	}
	const auto suggestions = Ui::Emoji::GetSuggestions(
		Ui::Emoji::QStringToUTF16(lower));
	for (const auto &suggestion : suggestions) {
		const auto text = Ui::Emoji::QStringFromUTF16(suggestion.emoji());
		if (const auto emoji = Ui::Emoji::Find(text)) {
			const auto shown = LookupEmojiVariant(emoji);
			if (!ranges::contains(result, shown)) {
				result.push_back(shown);
			}
		}
	}
	return result;
}

// The skin tones of one emoji, the plain one first.
class ColorPicker final : public Ui::RpWidget {
public:
	ColorPicker(QWidget *parent, EmojiPtr emoji, QSize single);

	// The rectangle with the emoji, inside the shadow.
	[[nodiscard]] QRect inner() const;
	// The mouse moved or was released while held since the emoji was
	// pressed: the list still gets those events.
	void handleMove(QPoint globalPosition);
	void handleRelease(QPoint globalPosition);

	[[nodiscard]] rpl::producer<EmojiPtr> chosen() const;

protected:
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	[[nodiscard]] QRect cell(int index) const;
	[[nodiscard]] int cellAt(QPoint position) const;
	void updateOver(QPoint position);

	const QSize _single;
	const Ui::BoxShadow _shadow;
	std::vector<EmojiPtr> _variants;
	int _over = -1;
	rpl::event_stream<EmojiPtr> _chosen;

};

ColorPicker::ColorPicker(QWidget *parent, EmojiPtr emoji, QSize single)
: RpWidget(parent)
, _single(single)
, _shadow(st::emojiColorsShadow) {
	const auto original = emoji->original();
	for (auto i = 0; i <= original->variantsCount(); ++i) {
		_variants.push_back(original->variant(i));
	}
	const auto padding = st::emojiColorsPadding;
	const auto count = int(_variants.size());
	const auto inner = QSize(
		3 * padding + count * _single.width() + st::emojiColorsSep,
		2 * padding + _single.height());
	resize(QRect(QPoint(), inner).marginsAdded(_shadow.extend()).size());
	setMouseTracking(true);
}

QRect ColorPicker::inner() const {
	return rect().marginsRemoved(_shadow.extend());
}

QRect ColorPicker::cell(int index) const {
	const auto padding = st::emojiColorsPadding;
	const auto skip = index ? (padding + st::emojiColorsSep) : 0;
	return QRect(
		inner().topLeft() + QPoint(
			padding + skip + index * _single.width(),
			padding),
		_single);
}

int ColorPicker::cellAt(QPoint position) const {
	for (auto i = 0, count = int(_variants.size()); i != count; ++i) {
		if (cell(i).contains(position)) {
			return i;
		}
	}
	return -1;
}

void ColorPicker::updateOver(QPoint position) {
	const auto over = cellAt(position);
	if (_over != over) {
		_over = over;
		setCursor((_over >= 0) ? style::cur_pointer : style::cur_default);
		update();
	}
}

void ColorPicker::handleMove(QPoint globalPosition) {
	updateOver(mapFromGlobal(globalPosition));
}

void ColorPicker::handleRelease(QPoint globalPosition) {
	updateOver(mapFromGlobal(globalPosition));
	if (_over >= 0) {
		_chosen.fire_copy(_variants[_over]);
	}
}

rpl::producer<EmojiPtr> ColorPicker::chosen() const {
	return _chosen.events();
}

void ColorPicker::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	const auto inner = this->inner();
	const auto radius = st::emojiColorsRadius;
	_shadow.paint(p, inner, radius);
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(st::emojiPanBg);
		p.drawRoundedRect(inner, radius, radius);
		if (_over >= 0) {
			const auto area = st::emojiPanArea;
			const auto rect = cell(_over);
			p.setBrush(st::emojiPanHover);
			p.drawRoundedRect(
				QRect(
					rect.x() + (rect.width() - area.width()) / 2,
					rect.y() + (rect.height() - area.height()) / 2,
					area.width(),
					area.height()),
				st::roundRadiusSmall,
				st::roundRadiusSmall);
		}
	}
	const auto padding = st::emojiColorsPadding;
	p.fillRect(
		cell(0).x() + _single.width() + padding / 2,
		inner.y() + padding,
		st::emojiColorsSep,
		inner.height() - 2 * padding,
		st::emojiColorsSepColor);
	const auto size = Ui::Emoji::GetSizeLarge();
	const auto esize = size / style::DevicePixelRatio();
	for (auto i = 0, count = int(_variants.size()); i != count; ++i) {
		const auto rect = cell(i);
		Ui::Emoji::Draw(
			p,
			_variants[i],
			size,
			rect.x() + (rect.width() - esize) / 2,
			rect.y() + (rect.height() - esize) / 2);
	}
}

void ColorPicker::mouseMoveEvent(QMouseEvent *e) {
	updateOver(e->pos());
}

void ColorPicker::mouseReleaseEvent(QMouseEvent *e) {
	if (e->button() == Qt::LeftButton) {
		handleRelease(e->globalPosition().toPoint());
	}
}

void ColorPicker::leaveEventHook(QEvent *e) {
	updateOver(QPoint(-1, -1));
}

} // namespace

std::vector<EmojiPtr> RecentEmoji() {
	auto result = std::vector<EmojiPtr>();
	const auto stored = Core::RecentEmojiSetting();
	if (stored.isEmpty()) {
		for (const auto emoji : Ui::Emoji::GetDefaultRecent()) {
			if (int(result.size()) < kRecentLimit) {
				result.push_back(LookupEmojiVariant(emoji));
			}
		}
		return result;
	}
	for (const auto &text : stored) {
		if (const auto emoji = Ui::Emoji::Find(text)) {
			result.push_back(emoji);
		}
	}
	return result;
}

void AddRecentEmoji(EmojiPtr emoji) {
	auto list = QStringList{ emoji->id() };
	for (const auto recent : RecentEmoji()) {
		if (recent->original() != emoji->original()
			&& list.size() < kRecentLimit) {
			list.push_back(recent->id());
		}
	}
	Core::SetRecentEmojiSetting(list);
}

EmojiPtr LookupEmojiVariant(EmojiPtr emoji) {
	if (!emoji->hasVariants()) {
		return emoji;
	}
	const auto &map = Variants();
	const auto i = map.find(emoji->original());
	return (i != end(map)) ? i->second : emoji;
}

// Every emoji by category under the search field, or what it found.
class EmojiList final : public Ui::RpWidget {
public:
	explicit EmojiList(QWidget *parent);

	[[nodiscard]] rpl::producer<EmojiPtr> chosen() const;
	void refreshRecent();
	void setQuery(const QString &query);
	[[nodiscard]] bool searching() const;
	[[nodiscard]] int sectionTop(int section) const;
	// The category shown at the top of the scroll.
	[[nodiscard]] int sectionAt(int y) const;
	[[nodiscard]] bool pickerShown() const;
	void hidePicker();

protected:
	int resizeGetHeight(int newWidth) override;
	void visibleTopBottomUpdated(int visibleTop, int visibleBottom) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void contextMenuEvent(QContextMenuEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	struct Category {
		QString title;
		std::vector<EmojiPtr> emoji;
		int top = 0;
		int rowsTop = 0;
		int rowsBottom = 0;
	};
	struct Position {
		int category = -1;
		int index = -1;

		friend inline bool operator==(Position, Position) = default;
	};

	[[nodiscard]] const std::vector<Category> &shown() const;
	void layout(std::vector<Category> &categories) const;
	[[nodiscard]] QRect cellRect(Position position) const;
	[[nodiscard]] Position positionAt(QPoint point) const;
	[[nodiscard]] EmojiPtr emojiAt(Position position) const;
	void updateOver(QPoint point);
	void choose(EmojiPtr emoji);
	void showPicker(Position position);
	void pickVariant(EmojiPtr variant);

	std::vector<Category> _categories;
	std::vector<Category> _results;
	bool _searching = false;
	int _columns = 1;
	QSize _single;
	int _rowsLeft = 0;
	int _visibleTop = 0;
	int _visibleHeight = 0;
	Position _over;
	Position _pressed;
	base::Timer _pickerTimer;
	base::unique_qptr<ColorPicker> _picker;
	Position _pickerFor;
	bool _pickerDragging = false;
	rpl::event_stream<EmojiPtr> _chosen;

};

EmojiList::EmojiList(QWidget *parent)
: RpWidget(parent)
, _results(1)
, _pickerTimer([=] { showPicker(_pressed); }) {
	for (auto i = 0; i != kSectionCount; ++i) {
		const auto section = static_cast<Section>(i);
		auto category = Category{ .title = SectionTitle(section) };
		if (section != Section::Recent) {
			for (const auto emoji : Ui::Emoji::GetSection(section)) {
				category.emoji.push_back(LookupEmojiVariant(emoji));
			}
		}
		_categories.push_back(std::move(category));
	}
	refreshRecent();
	setMouseTracking(true);
}

rpl::producer<EmojiPtr> EmojiList::chosen() const {
	return _chosen.events();
}

void EmojiList::refreshRecent() {
	_categories.front().emoji = RecentEmoji();
	resizeToWidth(width());
	update();
}

void EmojiList::setQuery(const QString &query) {
	hidePicker();
	_searching = !query.trimmed().isEmpty();
	_results.front().emoji = SearchEmoji(query);
	_over = _pressed = Position();
	resizeToWidth(width());
	update();
}

bool EmojiList::searching() const {
	return _searching;
}

const std::vector<EmojiList::Category> &EmojiList::shown() const {
	return _searching ? _results : _categories;
}

int EmojiList::sectionTop(int section) const {
	return _categories[section].top;
}

int EmojiList::sectionAt(int y) const {
	for (auto i = 0; i != kSectionCount; ++i) {
		if (y < _categories[i].rowsBottom) {
			return i;
		}
	}
	return kSectionCount - 1;
}

void EmojiList::layout(std::vector<Category> &categories) const {
	auto top = 0;
	for (auto &category : categories) {
		category.top = top;
		category.rowsTop = top
			+ (category.title.isEmpty() ? 0 : st::emojiPanHeader);
		const auto rows = (int(category.emoji.size()) + _columns - 1)
			/ _columns;
		category.rowsBottom = category.rowsTop + rows * _single.height();
		top = category.rowsBottom;
	}
}

int EmojiList::resizeGetHeight(int newWidth) {
	const auto &padding = st::emojiPanPadding;
	const auto inner = newWidth - padding.left() - padding.right();
	_columns = std::max(inner / st::emojiPanDesiredSize, 1);
	const auto single = inner / _columns;
	_single = QSize(single, single - 2 * st::emojiPanVerticalSizeSub);
	_rowsLeft = padding.left() + (inner - _columns * single) / 2;
	layout(_categories);
	layout(_results);
	if (_searching) {
		const auto bottom = _results.front().rowsBottom;
		return std::max(
			bottom ? (bottom + padding.bottom()) : st::emojiPanEmptyHeight,
			_visibleHeight);
	}
	// The last category can still scroll to the top.
	const auto &last = _categories.back();
	return std::max(
		last.rowsBottom + padding.bottom(),
		last.top + _visibleHeight);
}

void EmojiList::visibleTopBottomUpdated(int visibleTop, int visibleBottom) {
	const auto height = visibleBottom - visibleTop;
	if (_visibleTop != visibleTop) {
		hidePicker();
	}
	_visibleTop = visibleTop;
	if (_visibleHeight != height) {
		_visibleHeight = height;
		resizeToWidth(width());
	}
}

QRect EmojiList::cellRect(Position position) const {
	const auto &category = shown()[position.category];
	const auto row = position.index / _columns;
	const auto column = position.index % _columns;
	return QRect(
		QPoint(
			_rowsLeft + column * _single.width(),
			category.rowsTop + row * _single.height()),
		_single);
}

auto EmojiList::positionAt(QPoint point) const -> Position {
	const auto &categories = shown();
	for (auto i = 0, count = int(categories.size()); i != count; ++i) {
		const auto &category = categories[i];
		if (point.y() < category.rowsTop || point.y() >= category.rowsBottom) {
			continue;
		}
		const auto x = point.x() - _rowsLeft;
		const auto column = (x >= 0) ? (x / _single.width()) : -1;
		if (column < 0 || column >= _columns) {
			return {};
		}
		const auto row = (point.y() - category.rowsTop) / _single.height();
		const auto index = row * _columns + column;
		return (index < int(category.emoji.size()))
			? Position{ i, index }
			: Position();
	}
	return {};
}

EmojiPtr EmojiList::emojiAt(Position position) const {
	return (position.index >= 0)
		? shown()[position.category].emoji[position.index]
		: nullptr;
}

void EmojiList::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	const auto clip = e->rect();
	if (_searching && _results.front().emoji.empty()) {
		p.setFont(st::emojiPanEmptyFont);
		p.setPen(st::windowSubTextFg);
		p.drawText(
			QRect(0, 0, width(), st::emojiPanEmptyHeight),
			u"No emoji found"_q,
			style::al_center);
		return;
	}
	const auto size = Ui::Emoji::GetSizeLarge();
	const auto esize = size / style::DevicePixelRatio();
	const auto area = st::emojiPanArea;
	const auto &categories = shown();
	for (auto i = 0, count = int(categories.size()); i != count; ++i) {
		const auto &category = categories[i];
		if (category.rowsBottom <= clip.y()
			|| category.top >= clip.y() + clip.height()) {
			continue;
		}
		if (!category.title.isEmpty() && clip.y() < category.rowsTop) {
			p.setFont(st::emojiPanHeaderFont);
			p.setPen(st::emojiPanHeaderFg);
			p.drawTextLeft(
				st::emojiPanHeaderLeft,
				category.top + st::emojiPanHeaderTop,
				width(),
				category.title);
		}
		const auto height = _single.height();
		const auto fromRow = std::max(clip.y() - category.rowsTop, 0)
			/ height;
		const auto tillRow = (clip.y() + clip.height() - category.rowsTop
			+ height - 1) / height;
		const auto till = std::min(
			tillRow * _columns,
			int(category.emoji.size()));
		for (auto index = fromRow * _columns; index < till; ++index) {
			const auto position = Position{ i, index };
			const auto rect = cellRect(position);
			const auto highlighted = (_over == position)
				|| (_picker && _pickerFor == position);
			if (highlighted) {
				auto hq = PainterHighQualityEnabler(p);
				p.setPen(Qt::NoPen);
				p.setBrush(st::emojiPanHover);
				p.drawRoundedRect(
					QRect(
						rect.x() + (rect.width() - area.width()) / 2,
						rect.y() + (rect.height() - area.height()) / 2,
						area.width(),
						area.height()),
					st::roundRadiusSmall,
					st::roundRadiusSmall);
			}
			Ui::Emoji::Draw(
				p,
				category.emoji[index],
				size,
				rect.x() + (rect.width() - esize) / 2,
				rect.y() + (rect.height() - esize) / 2);
		}
	}
}

void EmojiList::updateOver(QPoint point) {
	const auto over = positionAt(point);
	if (_over != over) {
		if (_over.index >= 0) {
			update(cellRect(_over));
		}
		_over = over;
		if (_over.index >= 0) {
			update(cellRect(_over));
		}
		setCursor((_over.index >= 0)
			? style::cur_pointer
			: style::cur_default);
	}
}

void EmojiList::mouseMoveEvent(QMouseEvent *e) {
	if (_picker && _pickerDragging) {
		_picker->handleMove(e->globalPosition().toPoint());
		return;
	}
	updateOver(e->pos());
}

void EmojiList::mousePressEvent(QMouseEvent *e) {
	if (e->button() != Qt::LeftButton) {
		return;
	}
	hidePicker();
	updateOver(e->pos());
	_pressed = _over;
	if (const auto emoji = emojiAt(_pressed); emoji && emoji->hasVariants()) {
		_pickerTimer.callOnce(kColorPickerDelay);
	}
}

void EmojiList::mouseReleaseEvent(QMouseEvent *e) {
	if (e->button() != Qt::LeftButton) {
		return;
	}
	_pickerTimer.cancel();
	const auto pressed = std::exchange(_pressed, Position());
	if (_picker && std::exchange(_pickerDragging, false)) {
		_picker->handleRelease(e->globalPosition().toPoint());
		return;
	}
	updateOver(e->pos());
	if (pressed.index >= 0 && pressed == _over) {
		choose(emojiAt(pressed));
	}
}

void EmojiList::contextMenuEvent(QContextMenuEvent *e) {
	const auto position = positionAt(e->pos());
	if (const auto emoji = emojiAt(position); emoji && emoji->hasVariants()) {
		_pickerTimer.cancel();
		_pressed = Position();
		showPicker(position);
		_pickerDragging = false;
	}
}

void EmojiList::leaveEventHook(QEvent *e) {
	if (!_pickerDragging) {
		updateOver(QPoint(-1, -1));
	}
}

void EmojiList::choose(EmojiPtr emoji) {
	AddRecentEmoji(emoji);
	_chosen.fire_copy(emoji);
}

void EmojiList::showPicker(Position position) {
	const auto emoji = emojiAt(position);
	if (!emoji) {
		return;
	}
	_picker = base::make_unique_q<ColorPicker>(this, emoji, _single);
	_pickerFor = position;
	_pickerDragging = true;
	const auto raw = _picker.get();
	raw->chosen(
	) | rpl::on_next([=](EmojiPtr variant) {
		pickVariant(variant);
	}, raw->lifetime());

	const auto cell = cellRect(position);
	const auto inner = raw->inner();
	const auto left = std::clamp(
		cell.x() + (cell.width() - inner.width()) / 2 - inner.x(),
		-inner.x(),
		width() - inner.x() - inner.width());
	const auto above = cell.y() - inner.height() - inner.y();
	const auto top = (above + inner.y() >= _visibleTop)
		? above
		: (cell.y() + cell.height() - inner.y());
	raw->move(left, top);
	raw->show();
	update(cell);
}

void EmojiList::pickVariant(EmojiPtr variant) {
	RememberVariant(variant);
	for (auto &category : _categories) {
		if (category.title.isEmpty()) {
			continue;
		}
		for (auto &emoji : category.emoji) {
			if (emoji->original() == variant->original()) {
				emoji = variant;
			}
		}
	}
	for (auto &emoji : _results.front().emoji) {
		if (emoji->original() == variant->original()) {
			emoji = variant;
		}
	}
	hidePicker();
	choose(variant);
}

bool EmojiList::pickerShown() const {
	return _picker != nullptr;
}

void EmojiList::hidePicker() {
	if (!_picker) {
		return;
	}
	update(cellRect(_pickerFor));
	_pickerDragging = false;
	_pickerFor = Position();
	// It may be choosing right now.
	const auto raw = _picker.release();
	raw->hide();
	raw->deleteLater();
}

// The categories under the list, the one at the top of the scroll lit.
class EmojiFooter final : public Ui::RpWidget {
public:
	explicit EmojiFooter(QWidget *parent);

	// -1 while searching.
	void setActive(int section);
	[[nodiscard]] rpl::producer<int> sectionRequests() const;

protected:
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	[[nodiscard]] int singleWidth() const;
	[[nodiscard]] QRect area(int section) const;
	[[nodiscard]] int sectionAt(QPoint position) const;

	int _active = 0;
	Ui::Animations::Simple _selection;
	int _over = -1;
	int _pressed = -1;
	rpl::event_stream<int> _sectionRequests;

};

EmojiFooter::EmojiFooter(QWidget *parent)
: RpWidget(parent) {
	setMouseTracking(true);
}

void EmojiFooter::setActive(int section) {
	if (_active == section) {
		return;
	}
	const auto from = (_active >= 0) ? area(_active).x() : -1;
	_active = section;
	if (from >= 0 && section >= 0) {
		_selection.start(
			[=] { update(); },
			from,
			area(section).x(),
			st::emojiPanDuration);
	} else {
		_selection.stop();
	}
	update();
}

rpl::producer<int> EmojiFooter::sectionRequests() const {
	return _sectionRequests.events();
}

int EmojiFooter::singleWidth() const {
	return (width() - 2 * st::emojiFooterIconSkip) / kSectionCount;
}

QRect EmojiFooter::area(int section) const {
	const auto size = st::emojiFooterIconArea;
	const auto single = singleWidth();
	return QRect(
		st::emojiFooterIconSkip + section * single + (single - size) / 2,
		(height() - size) / 2,
		size,
		size);
}

int EmojiFooter::sectionAt(QPoint position) const {
	const auto single = singleWidth();
	const auto x = position.x() - st::emojiFooterIconSkip;
	const auto section = (x >= 0 && single > 0) ? (x / single) : -1;
	return (rect().contains(position) && section < kSectionCount)
		? section
		: -1;
}

void EmojiFooter::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	if (_active >= 0) {
		auto selection = area(_active);
		if (_selection.animating()) {
			selection.moveLeft(int(base::SafeRound(
				_selection.value(selection.x()))));
		}
		auto hq = PainterHighQualityEnabler(p);
		const auto radius = selection.height() / 2.;
		p.setPen(Qt::NoPen);
		p.setBrush(st::windowBgRipple);
		p.drawRoundedRect(selection, radius, radius);
	}
	for (auto i = 0; i != kSectionCount; ++i) {
		const auto &icon = SectionIcon(static_cast<Section>(i), i == _active);
		const auto rect = area(i);
		icon.paint(
			p,
			rect.x() + (rect.width() - icon.width()) / 2,
			rect.y() + (rect.height() - icon.height()) / 2,
			width());
	}
}

void EmojiFooter::mouseMoveEvent(QMouseEvent *e) {
	const auto over = sectionAt(e->pos());
	if (_over != over) {
		_over = over;
		setCursor((_over >= 0) ? style::cur_pointer : style::cur_default);
	}
}

void EmojiFooter::mousePressEvent(QMouseEvent *e) {
	if (e->button() == Qt::LeftButton) {
		_pressed = sectionAt(e->pos());
	}
}

void EmojiFooter::mouseReleaseEvent(QMouseEvent *e) {
	const auto pressed = std::exchange(_pressed, -1);
	if (pressed >= 0 && pressed == sectionAt(e->pos())) {
		_sectionRequests.fire_copy(pressed);
	}
}

void EmojiFooter::leaveEventHook(QEvent *e) {
	_over = -1;
	setCursor(style::cur_default);
}

EmojiSelector::EmojiSelector(QWidget *parent)
: RpWidget(parent)
, _search(Ui::CreateChild<Ui::RpWidget>(this))
, _field(Ui::CreateChild<Ui::InputField>(
	_search.get(),
	st::emojiSearchField,
	rpl::single(u"Search"_q)))
, _cancel(Ui::CreateChild<Ui::CrossButton>(
	_search.get(),
	st::emojiSearchCancel))
, _scroll(Ui::CreateChild<Ui::ScrollArea>(this, st::emojiScroll))
, _list(_scroll->setOwnedWidget(object_ptr<EmojiList>(_scroll.get())).data())
, _footer(Ui::CreateChild<EmojiFooter>(this)) {
	setupSearch();
	_scroll->scrollTopChanges(
	) | rpl::on_next([=](int top) {
		_list->setVisibleTopBottom(top, top + _scroll->height());
		updateActiveSection();
	}, lifetime());
	_footer->sectionRequests(
	) | rpl::on_next([=](int section) {
		scrollToSection(section);
	}, lifetime());
}

void EmojiSelector::setupSearch() {
	_cancel->hide(anim::type::instant);
	_search->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(_search);
		const auto &margin = st::emojiSearchMargin;
		const auto pill = QRect(
			margin.left(),
			margin.top(),
			_search->width() - margin.left() - margin.right(),
			st::emojiSearchHeight);
		auto hq = PainterHighQualityEnabler(p);
		const auto radius = pill.height() / 2.;
		p.setPen(Qt::NoPen);
		p.setBrush(st::emojiPanHover);
		p.drawRoundedRect(pill, radius, radius);
		const auto &icon = st::emojiSearchIcon;
		const auto &position = st::emojiSearchIconPosition;
		icon.paint(
			p,
			pill.x() + position.x(),
			pill.y() + (pill.height() - icon.height()) / 2 + position.y(),
			_search->width());
	}, _search->lifetime());
	_search->widthValue(
	) | rpl::on_next([=](int width) {
		const auto &margin = st::emojiSearchMargin;
		const auto left = margin.left() + st::emojiSearchFieldLeft;
		const auto right = margin.right() + _cancel->width();
		_field->resizeToWidth(std::max(width - left - right, 1));
		_field->moveToLeft(left, margin.top());
		_cancel->moveToRight(margin.right(), margin.top(), width);
	}, _search->lifetime());

	_field->changes(
	) | rpl::on_next([=] {
		const auto query = _field->getLastText();
		_cancel->toggle(!query.isEmpty(), anim::type::normal);
		_list->setQuery(query);
		_scroll->scrollToY(0);
		updateActiveSection();
	}, _field->lifetime());
	_field->cancelled(
	) | rpl::on_next([=] {
		_field->clear();
	}, _field->lifetime());
	_cancel->setClickedCallback([=] {
		_field->clear();
		_field->setFocus();
	});
}

rpl::producer<EmojiPtr> EmojiSelector::chosen() const {
	return _list->chosen();
}

void EmojiSelector::showStarted() {
	if (!_field->getLastText().isEmpty()) {
		_field->clear();
	}
	_list->refreshRecent();
	updateActiveSection();
}

void EmojiSelector::hideFinished() {
	_list->hidePicker();
}

bool EmojiSelector::preventAutoHide() const {
	return _list->pickerShown();
}

void EmojiSelector::updateActiveSection() {
	_footer->setActive(_list->searching()
		? -1
		: _list->sectionAt(_scroll->scrollTop()));
}

void EmojiSelector::scrollToSection(int section) {
	if (_list->searching()) {
		_field->clear();
	}
	_scroll->scrollToY(_list->sectionTop(section));
}

void EmojiSelector::resizeEvent(QResizeEvent *e) {
	const auto &margin = st::emojiSearchMargin;
	const auto search = margin.top() + st::emojiSearchHeight + margin.bottom();
	const auto footer = st::emojiFooterHeight;
	_search->setGeometry(0, 0, width(), search);
	_footer->setGeometry(0, height() - footer, width(), footer);
	_scroll->setGeometry(0, search, width(), height() - search - footer);
	_list->resizeToWidth(width());
	const auto top = _scroll->scrollTop();
	_list->setVisibleTopBottom(top, top + _scroll->height());
	updateActiveSection();
}

void EmojiSelector::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	auto hq = PainterHighQualityEnabler(p);
	// The panel's outline goes around it.
	const auto radius = st::emojiPanRadius - st::lineWidth;
	auto shape = QPainterPath();
	shape.addRoundedRect(QRectF(rect()), radius, radius);
	p.setPen(Qt::NoPen);
	p.setBrush(st::emojiPanBg);
	p.drawPath(shape);

	const auto footer = QRect(
		0,
		height() - st::emojiFooterHeight,
		width(),
		st::emojiFooterHeight);
	auto bottom = QPainterPath();
	bottom.addRect(QRectF(footer));
	p.setBrush(st::emojiPanCategories);
	p.drawPath(shape.intersected(bottom));
	p.fillRect(
		footer.x(),
		footer.y() - st::lineWidth,
		footer.width(),
		st::lineWidth,
		st::shadowFg);
}

} // namespace ChatHelpers
