// This file is part of Shingo, a native Signal client.
#include "editor/photo_editor.h"

#include "base/event_filter.h"
#include "base/variant.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/rp_widget.h"
#include "ui/widgets/buttons.h"

#include <QtCore/QTextBoundaryFinder>
#include <QtGui/QClipboard>
#include <QtGui/QGuiApplication>
#include <QtGui/QInputMethodEvent>
#include <QtGui/QPainterPath>
#include <QtWidgets/QApplication>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_editor.h"
#include "styles/style_widgets.h"

#include <cmath>

namespace Editor {
namespace {

// Big photos show from a smaller copy.
constexpr auto kPreviewMaxSide = 2560;
// Signal-Desktop's MediaEditor: a new text is a tenth of the picture's
// smaller side, and the highlighter's ink half opaque and twice as wide.
constexpr auto kFontSizeRelativeToCanvas = 10.;
constexpr auto kHighlighterOpacity = 0.5;
constexpr auto kHighlighterWidth = 2.;
// Its colour slider (color.std.ts): black, the hues up to 338°, white.
constexpr auto kSliderMaxBlack = 7.;
constexpr auto kSliderMinWhite = 95.;
constexpr auto kSliderMaxHue = 338.;
// Fabric's line height, and the highlight around a line, the outline and
// the caret, in font sizes.
constexpr auto kLineHeight = 1.16;
constexpr auto kHighlightPadding = 0.2;
constexpr auto kOutlineWidth = 0.12;
constexpr auto kCaretWidth = 0.06;
constexpr auto kDisabledOpacity = 0.4;

enum class Mode {
	None,
	Draw,
	Text,
	Crop,
};

enum class Tool {
	Pen,
	Highlighter,
};

enum class TextStyle {
	Regular,
	Highlight,
	Outline,
};

enum class CropPreset {
	Freeform,
	Square,
	Vertical,
};

// What a press in the crop grabs: its sides, or all of it.
constexpr auto kCropLeft = 0x01;
constexpr auto kCropTop = 0x02;
constexpr auto kCropRight = 0x04;
constexpr auto kCropBottom = 0x08;
constexpr auto kCropMove = 0x10;

struct Stroke {
	QPainterPath path;
	QColor color;
	double width = 0.;
	Tool tool = Tool::Pen;
};

struct Label {
	QString text;
	QPointF center;
	double angle = 0.;
	double size = 0.;
	double hue = 0.;
	TextStyle style = TextStyle::Regular;
};

using Object = std::variant<Stroke, Label>;

// Like Signal-Desktop's, the picture as it's turned is the canvas, the
// lines and texts are on it, and the crop is a part of it. `image` puts
// the photo's pixels on the canvas.
struct State {
	QTransform image;
	QSizeF size;
	QRectF crop;
	std::vector<Object> objects;
};

struct LabelLayout {
	QFont font;
	QStringList lines;
	std::vector<double> widths;
	double lineHeight = 0.;
	double baseline = 0.;
	QRectF rect;
};

[[nodiscard]] double Clamp(double value, double min, double max) {
	return std::min(std::max(value, min), max);
}

[[nodiscard]] double Normalized(double angle) {
	angle = std::fmod(angle, 360.);
	if (angle > 180.) {
		angle -= 360.;
	} else if (angle <= -180.) {
		angle += 360.;
	}
	return angle;
}

[[nodiscard]] double Degrees(QPointF vector) {
	return std::atan2(vector.y(), vector.x()) * 180. / M_PI;
}

[[nodiscard]] double Length(QPointF vector) {
	return std::hypot(vector.x(), vector.y());
}

[[nodiscard]] QColor SliderColor(double value, double alpha = 1.) {
	auto result = QColor();
	if (value <= kSliderMaxBlack) {
		result = QColor::fromHslF(0., 0.5, 0.5 * value / kSliderMaxBlack);
	} else if (value >= kSliderMinWhite) {
		const auto ratio = (value - kSliderMinWhite) / (100. - kSliderMinWhite);
		result = QColor::fromHslF(0., 0., std::min(1., 0.5 + ratio));
	} else {
		const auto ratio = (value - kSliderMaxBlack)
			/ (kSliderMinWhite - kSliderMaxBlack);
		result = QColor::fromHslF(kSliderMaxHue * ratio / 360., 1., 0.5);
	}
	result.setAlphaF(alpha);
	return result;
}

// Signal-Desktop's getTextStyleAttributes: the letters on a highlight or
// inside an outline are white, black when the colour is white.
[[nodiscard]] QColor ContrastColor(double hue) {
	return (hue >= kSliderMinWhite) ? QColor(Qt::black) : QColor(Qt::white);
}

[[nodiscard]] LabelLayout Layout(const Label &label) {
	auto result = LabelLayout();
	result.font = st::semiboldFont->f;
	result.font.setPixelSize(std::max(int(std::round(label.size)), 1));
	result.font.setWeight(QFont::Bold);
	const auto metrics = QFontMetricsF(result.font);
	result.lines = label.text.split(QChar('\n'));
	result.lineHeight = label.size * kLineHeight;
	result.baseline = (result.lineHeight - metrics.height()) / 2.
		+ metrics.ascent();
	auto width = label.size / 2.;
	for (const auto &line : result.lines) {
		result.widths.push_back(metrics.horizontalAdvance(line));
		width = std::max(width, result.widths.back());
	}
	const auto height = result.lineHeight * result.lines.size();
	const auto padding = label.size * kHighlightPadding;
	result.rect = QRectF(
		-width / 2. - padding,
		-height / 2.,
		width + 2. * padding,
		height);
	return result;
}

[[nodiscard]] QTransform LabelTransform(const Label &label) {
	auto result = QTransform();
	result.translate(label.center.x(), label.center.y());
	result.rotate(label.angle);
	return result;
}

void PaintLabel(QPainter &p, const Label &label, bool caret) {
	const auto layout = Layout(label);
	const auto color = SliderColor(label.hue);
	const auto contrast = ContrastColor(label.hue);
	const auto padding = label.size * kHighlightPadding;
	const auto top = layout.rect.top();
	p.save();
	p.setTransform(LabelTransform(label), true);
	auto path = QPainterPath();
	for (auto i = 0; i != int(layout.lines.size()); ++i) {
		const auto y = top + i * layout.lineHeight;
		const auto x = -layout.widths[i] / 2.;
		if (label.style == TextStyle::Highlight
			&& !layout.lines[i].isEmpty()) {
			p.setPen(Qt::NoPen);
			p.setBrush(color);
			p.drawRoundedRect(
				QRectF(
					x - padding,
					y,
					layout.widths[i] + 2. * padding,
					layout.lineHeight),
				padding,
				padding);
		}
		path.addText(x, y + layout.baseline, layout.font, layout.lines[i]);
	}
	switch (label.style) {
	case TextStyle::Regular:
		p.fillPath(path, color);
		break;
	case TextStyle::Highlight:
		p.fillPath(path, contrast);
		break;
	case TextStyle::Outline:
		p.strokePath(path, QPen(
			color,
			label.size * kOutlineWidth,
			Qt::SolidLine,
			Qt::RoundCap,
			Qt::RoundJoin));
		p.fillPath(path, contrast);
		break;
	}
	if (caret) {
		const auto last = int(layout.lines.size()) - 1;
		const auto width = label.size * kCaretWidth;
		p.fillRect(
			QRectF(
				layout.widths[last] / 2. + width,
				top + last * layout.lineHeight,
				width,
				layout.lineHeight),
			(label.style == TextStyle::Highlight) ? contrast : color);
	}
	p.restore();
}

void PaintStroke(QPainter &p, const Stroke &stroke) {
	const auto highlighter = (stroke.tool == Tool::Highlighter);
	p.setPen(QPen(
		stroke.color,
		stroke.width,
		Qt::SolidLine,
		highlighter ? Qt::SquareCap : Qt::RoundCap,
		highlighter ? Qt::MiterJoin : Qt::RoundJoin));
	p.setBrush(Qt::NoBrush);
	p.drawPath(stroke.path);
}

void PaintObjects(
		QPainter &p,
		const std::vector<Object> &objects,
		int caret) {
	for (auto i = 0; i != int(objects.size()); ++i) {
		v::match(objects[i], [&](const Stroke &stroke) {
			PaintStroke(p, stroke);
		}, [&](const Label &label) {
			PaintLabel(p, label, i == caret);
		});
	}
}

// An object as the canvas is turned or flipped: texts move along and
// turn with it, but are never mirrored.
[[nodiscard]] Object Mapped(const Object &object, const QTransform &map) {
	return v::match(object, [&](const Stroke &stroke) -> Object {
		auto result = stroke;
		result.path = map.map(stroke.path);
		return result;
	}, [&](const Label &label) -> Object {
		auto result = label;
		result.center = map.map(label.center);
		const auto radians = label.angle * M_PI / 180.;
		const auto linear = QTransform(
			map.m11(),
			map.m12(),
			map.m21(),
			map.m22(),
			0.,
			0.);
		const auto direction = linear.map(
			QPointF(std::cos(radians), std::sin(radians)));
		const auto mirrored = (map.determinant() < 0.);
		result.angle = Normalized(Degrees(direction) + (mirrored ? 180. : 0.));
		return result;
	});
}

// The crop resized by `part` with its sides in `ratio`, the opposite side
// or corner staying where it was.
[[nodiscard]] QRectF KeepRatio(
		QRectF rect,
		QRectF was,
		int part,
		double ratio,
		QRectF bounds) {
	const auto horizontal = (part & (kCropLeft | kCropRight)) != 0;
	const auto vertical = (part & (kCropTop | kCropBottom)) != 0;
	auto width = rect.width();
	auto height = rect.height();
	if (horizontal && vertical) {
		if (width / height > ratio) {
			height = width / ratio;
		} else {
			width = height * ratio;
		}
	} else if (horizontal) {
		height = width / ratio;
	} else {
		width = height * ratio;
	}
	const auto anchorX = (part & kCropLeft)
		? was.right()
		: (part & kCropRight)
		? was.left()
		: was.center().x();
	const auto anchorY = (part & kCropTop)
		? was.bottom()
		: (part & kCropBottom)
		? was.top()
		: was.center().y();
	const auto maxWidth = (part & kCropLeft)
		? anchorX
		: (part & kCropRight)
		? (bounds.width() - anchorX)
		: 2. * std::min(anchorX, bounds.width() - anchorX);
	const auto maxHeight = (part & kCropTop)
		? anchorY
		: (part & kCropBottom)
		? (bounds.height() - anchorY)
		: 2. * std::min(anchorY, bounds.height() - anchorY);
	if (width > maxWidth) {
		width = maxWidth;
		height = width / ratio;
	}
	if (height > maxHeight) {
		height = maxHeight;
		width = height * ratio;
	}
	const auto left = (part & kCropLeft)
		? (anchorX - width)
		: (part & kCropRight)
		? anchorX
		: (anchorX - width / 2.);
	const auto top = (part & kCropTop)
		? (anchorY - height)
		: (part & kCropBottom)
		? anchorY
		: (anchorY - height / 2.);
	return QRectF(left, top, width, height);
}

[[nodiscard]] QImage MakePreview(const QImage &image) {
	auto result = (image.width() > kPreviewMaxSide
		|| image.height() > kPreviewMaxSide)
		? image.scaled(
			kPreviewMaxSide,
			kPreviewMaxSide,
			Qt::KeepAspectRatio,
			Qt::SmoothTransformation)
		: image;
	return result.convertToFormat(QImage::Format_ARGB32_Premultiplied);
}

void RemoveLastCharacter(QString &text) {
	auto finder = QTextBoundaryFinder(QTextBoundaryFinder::Grapheme, text);
	finder.toEnd();
	text.truncate(std::max(int(finder.toPreviousBoundary()), 0));
}

// A tool in a bar, with a circle behind it while it's the chosen one.
class ToolButton final : public Ui::IconButton {
public:
	using IconButton::IconButton;

	void setActive(bool active) {
		if (_active != active) {
			_active = active;
			update();
		}
	}

protected:
	void paintEvent(QPaintEvent *e) override {
		if (_active) {
			auto p = QPainter(this);
			auto hq = PainterHighQualityEnabler(p);
			const auto &st = st::photoEditorButton;
			p.setPen(Qt::NoPen);
			p.setBrush(st::mediaviewMenuBgOver);
			p.drawEllipse(QRect(
				st.rippleAreaPosition,
				QSize(st.rippleAreaSize, st.rippleAreaSize)));
		}
		IconButton::paintEvent(e);
	}

private:
	bool _active = false;

};

// A rounded bar of tools in a row, with lines between their groups.
class Bar final : public Ui::RpWidget {
public:
	using RpWidget::RpWidget;

	template <typename Widget, typename ...Args>
	not_null<Widget*> add(Args &&...args) {
		const auto result = Ui::CreateChild<Widget>(
			this,
			std::forward<Args>(args)...);
		_items.push_back(result);
		return result;
	}

	void addDivider() {
		_items.push_back(nullptr);
	}

	void layout() {
		const auto &padding = st::photoEditorBarPadding;
		const auto height = st::photoEditorBarHeight;
		const auto skip = st::photoEditorBarSkip;
		auto x = padding.left();
		_dividers.clear();
		for (const auto item : _items) {
			if (!item) {
				const auto start = x - skip;
				_dividers.push_back(start + st::photoEditorBarDivider / 2);
				x = start + st::photoEditorBarDivider;
				continue;
			}
			item->move(x, (height - item->height()) / 2);
			x += item->width() + skip;
		}
		resize(x - skip + padding.right(), height);
	}

protected:
	void paintEvent(QPaintEvent *e) override {
		auto p = QPainter(this);
		auto hq = PainterHighQualityEnabler(p);
		const auto radius = height() / 2.;
		p.setPen(Qt::NoPen);
		p.setBrush(st::mediaviewMenuBg);
		p.drawRoundedRect(rect(), radius, radius);
		const auto line = st::photoEditorBarDividerHeight;
		for (const auto x : _dividers) {
			p.fillRect(
				x,
				(height() - line) / 2,
				st::lineWidth,
				line,
				st::mediaviewMenuBgOver);
		}
	}

private:
	std::vector<QWidget*> _items;
	std::vector<int> _dividers;

};

// Signal-Desktop's colour slider: black, the hues, then white.
class ColorSlider final : public Ui::RpWidget {
public:
	explicit ColorSlider(QWidget *parent) : RpWidget(parent) {
		resize(st::photoEditorSlider);
		setCursor(style::cur_pointer);
	}

	void setValue(double value) {
		_value = value;
		update();
	}

	[[nodiscard]] rpl::producer<double> changes() const {
		return _changes.events();
	}

protected:
	void paintEvent(QPaintEvent *e) override {
		auto p = QPainter(this);
		auto hq = PainterHighQualityEnabler(p);
		const auto line = lineRect();
		auto gradient = QLinearGradient(line.left(), 0., line.right(), 0.);
		for (auto i = 0; i <= 100; ++i) {
			gradient.setColorAt(i / 100., SliderColor(i));
		}
		p.setPen(Qt::NoPen);
		p.setBrush(gradient);
		const auto radius = line.height() / 2.;
		p.drawRoundedRect(line, radius, radius);
		const auto knob = st::photoEditorSliderKnob / 2.;
		const auto center = QPointF(
			line.left() + line.width() * _value / 100.,
			height() / 2.);
		p.setPen(QPen(st::mediaviewControlFg, st::photoEditorSliderKnobBorder));
		p.setBrush(SliderColor(_value));
		p.drawEllipse(center, knob, knob);
	}

	void mousePressEvent(QMouseEvent *e) override {
		_pressed = true;
		choose(e->pos().x());
	}

	void mouseMoveEvent(QMouseEvent *e) override {
		if (_pressed) {
			choose(e->pos().x());
		}
	}

	void mouseReleaseEvent(QMouseEvent *e) override {
		_pressed = false;
	}

private:
	[[nodiscard]] QRectF lineRect() const {
		const auto knob = st::photoEditorSliderKnob;
		const auto line = st::photoEditorSliderLine;
		return QRectF(
			knob / 2.,
			(height() - line) / 2.,
			width() - knob,
			line);
	}

	void choose(int x) {
		const auto line = lineRect();
		_value = Clamp((x - line.left()) * 100. / line.width(), 0., 100.);
		update();
		_changes.fire_copy(_value);
	}

	double _value = 0.;
	bool _pressed = false;
	rpl::event_stream<double> _changes;

};

class PhotoEditor final : public Ui::RpWidget {
public:
	PhotoEditor(QWidget *parent, QImage image, Fn<void(QImage)> done);

protected:
	void paintEvent(QPaintEvent *e) override;
	void keyPressEvent(QKeyEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void mouseDoubleClickEvent(QMouseEvent *e) override;
	void inputMethodEvent(QInputMethodEvent *e) override;

private:
	enum class Drag {
		None,
		Stroke,
		Move,
		Scale,
		Crop,
	};

	void setupMainBar();
	void setupDrawBar();
	void setupTextBar();
	void setupCropBar();
	void relayout();
	void refreshBars();
	void refreshHistoryButtons();

	void setMode(Mode mode);
	void finishMode();
	void finish();
	void close();
	[[nodiscard]] QImage render() const;

	void commit();
	void undo();
	void redo();
	void restore(int index);

	[[nodiscard]] QRect canvasArea() const;
	[[nodiscard]] QTransform view() const;
	[[nodiscard]] double viewScale() const;

	void startStroke(QPointF point);
	void extendStroke(QPointF point);

	[[nodiscard]] Label *label(int index);
	[[nodiscard]] const Label *label(int index) const;
	[[nodiscard]] int labelAt(QPointF position) const;
	[[nodiscard]] QPolygonF labelFrame(int index) const;
	void pressLabels(QPointF position, QPointF point);
	void addLabel(QPointF center);
	void startEditing(int index);
	int finishEditing();
	void removeLabel(int index);
	void editText(Fn<void(QString&)> change);
	void setTextStyle(TextStyle style);
	void setHue(double hue);

	[[nodiscard]] int cropPartAt(QPointF position) const;
	void dragCrop(QPointF point);
	void applyPreset(CropPreset preset);
	void toggleLock();
	void rotate();
	void flip();
	void reset();
	void transform(const QTransform &map, QSizeF size);

	void paintImage(QPainter &p, const QTransform &view);
	void paintCrop(QPainter &p, const QTransform &view) const;
	void paintSelection(QPainter &p) const;
	void updateCursor(QPointF position);

	const QImage _original;
	const QImage _preview;
	const double _previewScale = 1.;
	const Fn<void(QImage)> _done;
	const QPointer<QWidget> _previousFocus;

	const not_null<Ui::IconButton*> _undo;
	const not_null<Ui::IconButton*> _redo;
	const not_null<Ui::IconButton*> _close;
	const not_null<Ui::RoundButton*> _doneButton;
	const not_null<Bar*> _mainBar;
	const not_null<Bar*> _drawBar;
	const not_null<Bar*> _textBar;
	const not_null<Bar*> _cropBar;
	std::vector<std::pair<not_null<ToolButton*>, Tool>> _toolButtons;
	std::vector<not_null<ToolButton*>> _widthButtons;
	std::vector<std::pair<not_null<ToolButton*>, TextStyle>> _styleButtons;
	std::vector<std::pair<not_null<Ui::RoundButton*>, CropPreset>> _presets;
	std::vector<not_null<ColorSlider*>> _sliders;
	ToolButton *_lock = nullptr;

	State _state;
	std::vector<State> _history;
	int _historyIndex = 0;
	bool _dirty = false;

	Mode _mode = Mode::None;
	Tool _tool = Tool::Pen;
	int _width = 1;
	TextStyle _textStyle = TextStyle::Regular;
	double _hue = 0.;

	int _selected = -1;
	int _editing = -1;
	bool _editingNew = false;
	int _editingFrom = 0;
	bool _dirtyBeforeEditing = false;

	Drag _drag = Drag::None;
	QPointF _dragStart;
	QPointF _strokeLast;
	Label _dragLabel;
	QRectF _dragCrop;
	int _cropPart = 0;
	bool _dragChanged = false;

	QRectF _pendingCrop;
	double _cropRatio = 0.;
	CropPreset _preset = CropPreset::Freeform;

	QImage _cache;
	QTransform _cacheKey;

};

PhotoEditor::PhotoEditor(
	QWidget *parent,
	QImage image,
	Fn<void(QImage)> done)
: RpWidget(parent)
, _original(std::move(image))
, _preview(MakePreview(_original))
, _previewScale(double(_preview.width()) / _original.width())
, _done(std::move(done))
, _previousFocus(QApplication::focusWidget())
, _undo(Ui::CreateChild<Ui::IconButton>(this, st::photoEditorUndo))
, _redo(Ui::CreateChild<Ui::IconButton>(this, st::photoEditorRedo))
, _close(Ui::CreateChild<Ui::IconButton>(this, st::photoEditorClose))
, _doneButton(Ui::CreateChild<Ui::RoundButton>(
	this,
	rpl::single(u"Done"_q),
	st::photoEditorDone))
, _mainBar(Ui::CreateChild<Bar>(this))
, _drawBar(Ui::CreateChild<Bar>(this))
, _textBar(Ui::CreateChild<Bar>(this))
, _cropBar(Ui::CreateChild<Bar>(this)) {
	_state.size = _original.size();
	_state.crop = QRectF(QPointF(), _state.size);
	_history.push_back(_state);

	setupMainBar();
	setupDrawBar();
	setupTextBar();
	setupCropBar();
	_undo->setClickedCallback([=] { undo(); });
	_redo->setClickedCallback([=] { redo(); });
	_close->setClickedCallback([=] { close(); });
	_doneButton->setClickedCallback([=] {
		if (_mode == Mode::None) {
			finish();
		} else {
			finishMode();
		}
	});

	base::install_event_filter(this, parent, [=](not_null<QEvent*> e) {
		if (e->type() == QEvent::Resize) {
			setGeometry(parentWidget()->rect());
		}
		return base::EventFilterResult::Continue;
	});
	sizeValue(
	) | rpl::on_next([=] {
		relayout();
	}, lifetime());
	setGeometry(parent->rect());

	setMouseTracking(true);
	setFocusPolicy(Qt::StrongFocus);
	setMode(Mode::None);
	refreshHistoryButtons();
	show();
	raise();
	setFocus();
}

void PhotoEditor::setupMainBar() {
	const auto add = [&](const style::IconButton &st, Mode mode) {
		_mainBar->add<Ui::IconButton>(st)->setClickedCallback([=] {
			setMode(mode);
		});
	};
	add(st::photoEditorDraw, Mode::Draw);
	add(st::photoEditorText, Mode::Text);
	add(st::photoEditorCrop, Mode::Crop);
	_mainBar->layout();
}

void PhotoEditor::setupDrawBar() {
	const auto tool = [&](const style::IconButton &st, Tool value) {
		const auto button = _drawBar->add<ToolButton>(st);
		button->setClickedCallback([=] {
			_tool = value;
			refreshBars();
		});
		_toolButtons.emplace_back(button, value);
	};
	tool(st::photoEditorPen, Tool::Pen);
	tool(st::photoEditorHighlighter, Tool::Highlighter);
	_drawBar->addDivider();
	for (const auto st : {
		&st::photoEditorWidthThin,
		&st::photoEditorWidthRegular,
		&st::photoEditorWidthMedium,
		&st::photoEditorWidthHeavy,
	}) {
		const auto index = int(_widthButtons.size());
		const auto button = _drawBar->add<ToolButton>(*st);
		button->setClickedCallback([=] {
			_width = index;
			refreshBars();
		});
		_widthButtons.push_back(button);
	}
	_drawBar->addDivider();
	const auto slider = _drawBar->add<ColorSlider>();
	slider->changes(
	) | rpl::on_next([=](double value) {
		setHue(value);
	}, slider->lifetime());
	_sliders.push_back(slider);
	_drawBar->layout();
}

void PhotoEditor::setupTextBar() {
	const auto style = [&](const style::IconButton &st, TextStyle value) {
		const auto button = _textBar->add<ToolButton>(st);
		button->setClickedCallback([=] {
			setTextStyle(value);
		});
		_styleButtons.emplace_back(button, value);
	};
	style(st::photoEditorTextRegular, TextStyle::Regular);
	style(st::photoEditorTextHighlight, TextStyle::Highlight);
	style(st::photoEditorTextOutline, TextStyle::Outline);
	_textBar->addDivider();
	const auto slider = _textBar->add<ColorSlider>();
	slider->changes(
	) | rpl::on_next([=](double value) {
		setHue(value);
	}, slider->lifetime());
	_sliders.push_back(slider);
	_textBar->layout();
}

void PhotoEditor::setupCropBar() {
	const auto preset = [&](const QString &text, CropPreset value) {
		const auto button = _cropBar->add<Ui::RoundButton>(
			rpl::single(text),
			st::photoEditorTextButton);
		button->setClickedCallback([=] {
			applyPreset(value);
		});
		_presets.emplace_back(button, value);
	};
	preset(u"Freeform"_q, CropPreset::Freeform);
	preset(u"Square"_q, CropPreset::Square);
	preset(u"9:16"_q, CropPreset::Vertical);
	_cropBar->addDivider();
	_cropBar->add<ToolButton>(st::photoEditorRotate)->setClickedCallback([=] {
		rotate();
	});
	_cropBar->add<ToolButton>(st::photoEditorFlip)->setClickedCallback([=] {
		flip();
	});
	_lock = _cropBar->add<ToolButton>(st::photoEditorLock);
	_lock->setClickedCallback([=] {
		toggleLock();
	});
	_cropBar->addDivider();
	_cropBar->add<Ui::RoundButton>(
		rpl::single(u"Reset"_q),
		st::photoEditorTextButton
	)->setClickedCallback([=] {
		reset();
	});
	_cropBar->layout();
}

void PhotoEditor::relayout() {
	const auto skip = st::photoEditorTopSkip;
	_undo->moveToLeft(skip, skip);
	_redo->moveToLeft(skip + _undo->width(), skip);
	_close->moveToRight(skip, skip);
	const auto top = height()
		- st::photoEditorBarBottom
		- st::photoEditorBarHeight;
	for (const auto &bar : { _mainBar, _drawBar, _textBar, _cropBar }) {
		bar->move((width() - bar->width()) / 2, top);
	}
	_doneButton->moveToRight(
		st::photoEditorPadding.right(),
		top + (st::photoEditorBarHeight - _doneButton->height()) / 2);
}

void PhotoEditor::refreshBars() {
	for (const auto &[button, tool] : _toolButtons) {
		button->setActive(tool == _tool);
	}
	for (auto i = 0; i != int(_widthButtons.size()); ++i) {
		_widthButtons[i]->setActive(i == _width);
	}
	for (const auto &[button, style] : _styleButtons) {
		button->setActive(style == _textStyle);
	}
	for (const auto &[button, preset] : _presets) {
		button->setBrushOverride((preset == _preset)
			? std::make_optional(QBrush(st::mediaviewMenuBgOver->c))
			: std::nullopt);
	}
	if (_lock) {
		const auto locked = (_cropRatio > 0.);
		_lock->setIconOverride(
			locked ? &st::photoEditorLocked : nullptr,
			locked ? &st::photoEditorLocked : nullptr);
	}
	for (const auto &slider : _sliders) {
		slider->setValue(_hue);
	}
}

void PhotoEditor::refreshHistoryButtons() {
	const auto dimmed = [](bool enabled) -> std::optional<QColor> {
		if (enabled) {
			return std::nullopt;
		}
		auto result = st::mediaviewControlFg->c;
		result.setAlphaF(kDisabledOpacity);
		return result;
	};
	_undo->setIconColorOverride(dimmed(_historyIndex > 0 || _dirty));
	_redo->setIconColorOverride(
		dimmed(_historyIndex + 1 < int(_history.size())));
}

void PhotoEditor::setMode(Mode mode) {
	finishEditing();
	_mode = mode;
	_drag = Drag::None;
	switch (mode) {
	case Mode::None:
		break;
	case Mode::Draw:
		_selected = -1;
		break;
	case Mode::Text:
		if (_selected >= 0) {
			startEditing(_selected);
		} else {
			addLabel(_state.crop.center());
		}
		break;
	case Mode::Crop:
		_selected = -1;
		_pendingCrop = _state.crop;
		_cropRatio = 0.;
		_preset = CropPreset::Freeform;
		break;
	}
	_mainBar->setVisible(mode == Mode::None);
	_drawBar->setVisible(mode == Mode::Draw);
	_textBar->setVisible(mode == Mode::Text);
	_cropBar->setVisible(mode == Mode::Crop);
	refreshBars();
	updateCursor(mapFromGlobal(QCursor::pos()));
	update();
}

void PhotoEditor::finishMode() {
	if (_mode == Mode::Crop) {
		const auto bounds = QRect(QPoint(), _state.size.toSize());
		const auto crop = QRectF(_pendingCrop.toRect().intersected(bounds));
		if (!crop.isEmpty() && crop != _state.crop) {
			_state.crop = crop;
			_dirty = true;
			commit();
		}
	}
	setMode(Mode::None);
}

void PhotoEditor::finish() {
	finishEditing();
	commit();
	if (_historyIndex > 0) {
		_done(render());
	}
	close();
}

void PhotoEditor::close() {
	if (_previousFocus) {
		_previousFocus->setFocus();
	}
	hide();
	deleteLater();
}

QImage PhotoEditor::render() const {
	const auto bounds = QRect(QPoint(), _state.size.toSize());
	const auto crop = _state.crop.toAlignedRect().intersected(bounds);
	auto result = QImage(crop.size(), QImage::Format_ARGB32_Premultiplied);
	result.fill(Qt::transparent);
	auto p = QPainter(&result);
	auto hq = PainterHighQualityEnabler(p);
	p.translate(-crop.topLeft());
	p.save();
	p.setTransform(_state.image, true);
	p.drawImage(0, 0, _original);
	p.restore();
	PaintObjects(p, _state.objects, -1);
	return result;
}

void PhotoEditor::commit() {
	if (!_dirty) {
		return;
	}
	_dirty = false;
	_history.resize(_historyIndex + 1);
	_history.push_back(_state);
	++_historyIndex;
	refreshHistoryButtons();
}

void PhotoEditor::undo() {
	finishEditing();
	commit();
	if (_historyIndex > 0) {
		restore(_historyIndex - 1);
	}
}

void PhotoEditor::redo() {
	finishEditing();
	commit();
	if (_historyIndex + 1 < int(_history.size())) {
		restore(_historyIndex + 1);
	}
}

void PhotoEditor::restore(int index) {
	_historyIndex = index;
	_state = _history[index];
	_dirty = false;
	_selected = _editing = -1;
	_drag = Drag::None;
	_pendingCrop = _state.crop;
	refreshHistoryButtons();
	update();
}

QRect PhotoEditor::canvasArea() const {
	const auto &padding = st::photoEditorPadding;
	return rect().marginsRemoved({
		padding.left(),
		padding.top(),
		padding.right(),
		(padding.bottom()
			+ st::photoEditorBarHeight
			+ st::photoEditorBarBottom),
	});
}

QTransform PhotoEditor::view() const {
	const auto shown = (_mode == Mode::Crop)
		? QRectF(QPointF(), _state.size)
		: _state.crop;
	const auto area = QRectF(canvasArea());
	if (shown.isEmpty() || area.isEmpty()) {
		return QTransform();
	}
	const auto scale = std::min(
		area.width() / shown.width(),
		area.height() / shown.height());
	const auto origin = area.center()
		- QPointF(shown.width(), shown.height()) * scale / 2.;
	return QTransform()
		.translate(origin.x(), origin.y())
		.scale(scale, scale)
		.translate(-shown.x(), -shown.y());
}

double PhotoEditor::viewScale() const {
	return view().m11();
}

void PhotoEditor::startStroke(QPointF point) {
	const auto pen = std::array{
		st::photoEditorWidthThinSize,
		st::photoEditorWidthRegularSize,
		st::photoEditorWidthMediumSize,
		st::photoEditorWidthHeavySize,
	}[_width] / viewScale();
	const auto highlighter = (_tool == Tool::Highlighter);
	auto stroke = Stroke{
		.color = SliderColor(_hue, highlighter ? kHighlighterOpacity : 1.),
		.width = highlighter ? (pen * kHighlighterWidth) : pen,
		.tool = _tool,
	};
	stroke.path.moveTo(point);
	stroke.path.lineTo(point);
	_state.objects.push_back(std::move(stroke));
	_strokeLast = point;
	_drag = Drag::Stroke;
	_dirty = true;
}

void PhotoEditor::extendStroke(QPointF point) {
	auto &stroke = std::get<Stroke>(_state.objects.back());
	stroke.path.quadTo(_strokeLast, (_strokeLast + point) / 2.);
	_strokeLast = point;
}

Label *PhotoEditor::label(int index) {
	return (index >= 0 && index < int(_state.objects.size()))
		? std::get_if<Label>(&_state.objects[index])
		: nullptr;
}

const Label *PhotoEditor::label(int index) const {
	return (index >= 0 && index < int(_state.objects.size()))
		? std::get_if<Label>(&_state.objects[index])
		: nullptr;
}

int PhotoEditor::labelAt(QPointF position) const {
	for (auto i = int(_state.objects.size()) - 1; i >= 0; --i) {
		if (label(i)
			&& labelFrame(i).containsPoint(position, Qt::OddEvenFill)) {
			return i;
		}
	}
	return -1;
}

QPolygonF PhotoEditor::labelFrame(int index) const {
	const auto target = label(index);
	if (!target) {
		return QPolygonF();
	}
	const auto margin = st::photoEditorItemMargin / viewScale();
	const auto rect = Layout(*target).rect.marginsAdded(
		{ margin, margin, margin, margin });
	return (LabelTransform(*target) * view()).map(QPolygonF(rect));
}

void PhotoEditor::pressLabels(QPointF position, QPointF point) {
	const auto near = [](QPointF a, QPointF b) {
		return Length(a - b) <= st::photoEditorItemHandle * 1.5;
	};
	if (_selected >= 0) {
		const auto frame = labelFrame(_selected);
		if (near(position, frame[0])) {
			removeLabel(_selected);
			return;
		} else if (near(position, frame[2])) {
			_drag = Drag::Scale;
			_dragLabel = *label(_selected);
			return;
		}
	}
	auto index = labelAt(position);
	if (index != _editing) {
		const auto removed = finishEditing();
		if (removed >= 0 && index > removed) {
			--index;
		}
	}
	if (index >= 0) {
		_selected = index;
		if (_mode == Mode::Text && _editing != index) {
			startEditing(index);
		}
		_drag = Drag::Move;
		_dragLabel = *label(index);
	} else if (_mode == Mode::Text) {
		addLabel(point);
	} else {
		_selected = -1;
	}
}

void PhotoEditor::addLabel(QPointF center) {
	const auto size = std::min(_state.crop.width(), _state.crop.height())
		/ kFontSizeRelativeToCanvas;
	_dirtyBeforeEditing = _dirty;
	_state.objects.push_back(Label{
		.center = center,
		.size = size,
		.hue = _hue,
		.style = _textStyle,
	});
	startEditing(int(_state.objects.size()) - 1);
	_editingNew = true;
	_dirty = true;
}

void PhotoEditor::startEditing(int index) {
	_selected = _editing = index;
	_editingNew = false;
	_editingFrom = _historyIndex;
	if (const auto target = label(index)) {
		_hue = target->hue;
		_textStyle = target->style;
		refreshBars();
	}
	setAttribute(Qt::WA_InputMethodEnabled, true);
	update();
}

int PhotoEditor::finishEditing() {
	if (_editing < 0) {
		return -1;
	}
	const auto index = std::exchange(_editing, -1);
	setAttribute(Qt::WA_InputMethodEnabled, false);
	const auto target = label(index);
	auto removed = -1;
	if (target && target->text.trimmed().isEmpty()) {
		_state.objects.erase(_state.objects.begin() + index);
		_selected = -1;
		_dirty = (_editingNew && _historyIndex == _editingFrom)
			? _dirtyBeforeEditing
			: true;
		removed = index;
	}
	commit();
	update();
	return removed;
}

void PhotoEditor::removeLabel(int index) {
	if (index == _editing) {
		_editing = -1;
		setAttribute(Qt::WA_InputMethodEnabled, false);
	}
	_state.objects.erase(_state.objects.begin() + index);
	_selected = -1;
	_drag = Drag::None;
	_dirty = true;
	commit();
	update();
}

void PhotoEditor::editText(Fn<void(QString&)> change) {
	if (const auto target = label(_editing)) {
		change(target->text);
		_dirty = true;
		refreshHistoryButtons();
		update();
	}
}

void PhotoEditor::setTextStyle(TextStyle style) {
	_textStyle = style;
	if (const auto target = label(_editing)) {
		target->style = style;
		_dirty = true;
	}
	refreshBars();
	update();
}

void PhotoEditor::setHue(double hue) {
	_hue = hue;
	if (const auto target = label(_editing)) {
		target->hue = hue;
		_dirty = true;
	}
	refreshBars();
	update();
}

int PhotoEditor::cropPartAt(QPointF position) const {
	const auto crop = view().mapRect(_pendingCrop);
	const auto grab = double(st::photoEditorCropGrab);
	if (!crop.marginsAdded({ grab, grab, grab, grab }).contains(position)) {
		return 0;
	}
	auto result = 0;
	if (std::abs(position.x() - crop.left()) <= grab) {
		result |= kCropLeft;
	} else if (std::abs(position.x() - crop.right()) <= grab) {
		result |= kCropRight;
	}
	if (std::abs(position.y() - crop.top()) <= grab) {
		result |= kCropTop;
	} else if (std::abs(position.y() - crop.bottom()) <= grab) {
		result |= kCropBottom;
	}
	return result ? result : kCropMove;
}

void PhotoEditor::dragCrop(QPointF point) {
	const auto bounds = QRectF(QPointF(), _state.size);
	const auto delta = point - _dragStart;
	auto rect = _dragCrop;
	if (_cropPart == kCropMove) {
		rect.translate(delta);
		rect.moveLeft(Clamp(rect.left(), 0., bounds.width() - rect.width()));
		rect.moveTop(Clamp(rect.top(), 0., bounds.height() - rect.height()));
		_pendingCrop = rect;
		return;
	}
	const auto minimum = std::min({
		st::photoEditorCropMin / viewScale(),
		bounds.width(),
		bounds.height(),
	});
	if (_cropPart & kCropLeft) {
		rect.setLeft(Clamp(rect.left() + delta.x(), 0., rect.right() - minimum));
	} else if (_cropPart & kCropRight) {
		rect.setRight(Clamp(
			rect.right() + delta.x(),
			rect.left() + minimum,
			bounds.width()));
	}
	if (_cropPart & kCropTop) {
		rect.setTop(Clamp(rect.top() + delta.y(), 0., rect.bottom() - minimum));
	} else if (_cropPart & kCropBottom) {
		rect.setBottom(Clamp(
			rect.bottom() + delta.y(),
			rect.top() + minimum,
			bounds.height()));
	}
	if (_cropRatio > 0.) {
		rect = KeepRatio(rect, _dragCrop, _cropPart, _cropRatio, bounds);
	}
	_pendingCrop = rect;
}

void PhotoEditor::applyPreset(CropPreset preset) {
	_preset = preset;
	_cropRatio = (preset == CropPreset::Square)
		? 1.
		: (preset == CropPreset::Vertical)
		? (9. / 16.)
		: 0.;
	if (_cropRatio > 0.) {
		const auto bounds = QRectF(QPointF(), _state.size);
		auto size = QSizeF(bounds.height() * _cropRatio, bounds.height());
		if (size.width() > bounds.width()) {
			size = QSizeF(bounds.width(), bounds.width() / _cropRatio);
		}
		_pendingCrop = QRectF(
			bounds.center() - QPointF(size.width(), size.height()) / 2.,
			size);
	}
	refreshBars();
	update();
}

void PhotoEditor::toggleLock() {
	_preset = CropPreset::Freeform;
	_cropRatio = (_cropRatio > 0. || _pendingCrop.isEmpty())
		? 0.
		: (_pendingCrop.width() / _pendingCrop.height());
	refreshBars();
}

// Signal-Desktop turns the picture counterclockwise.
void PhotoEditor::rotate() {
	transform(
		QTransform(0., -1., 1., 0., 0., _state.size.width()),
		_state.size.transposed());
	if (_cropRatio > 0.) {
		_cropRatio = 1. / _cropRatio;
	}
}

void PhotoEditor::flip() {
	transform(
		QTransform(-1., 0., 0., 1., _state.size.width(), 0.),
		_state.size);
}

void PhotoEditor::transform(const QTransform &map, QSizeF size) {
	_state.image *= map;
	_state.size = size;
	_state.crop = map.mapRect(_state.crop);
	for (auto &object : _state.objects) {
		object = Mapped(object, map);
	}
	_pendingCrop = map.mapRect(_pendingCrop);
	_dirty = true;
	commit();
	update();
}

void PhotoEditor::reset() {
	const auto back = _state.image.inverted();
	_state.image = QTransform();
	_state.size = _original.size();
	_state.crop = QRectF(QPointF(), _state.size);
	for (auto &object : _state.objects) {
		object = Mapped(object, back);
	}
	_pendingCrop = _state.crop;
	_preset = CropPreset::Freeform;
	_cropRatio = 0.;
	_dirty = true;
	commit();
	refreshBars();
	update();
}

void PhotoEditor::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	p.fillRect(e->rect(), st::mediaviewBg);
	const auto view = this->view();
	p.save();
	if (_mode != Mode::Crop) {
		p.setClipRect(view.mapRect(_state.crop));
	}
	paintImage(p, view);
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setTransform(view, true);
		PaintObjects(p, _state.objects, _editing);
	}
	p.restore();

	auto hq = PainterHighQualityEnabler(p);
	if (_mode == Mode::Crop) {
		paintCrop(p, view);
	} else if (_mode != Mode::Draw) {
		paintSelection(p);
	}
}

// The photo scaled for the screen once, as long as it isn't moved.
void PhotoEditor::paintImage(QPainter &p, const QTransform &view) {
	const auto ratio = style::DevicePixelRatio();
	const auto key = _state.image * view;
	if (_cache.size() != size() * ratio || _cacheKey != key) {
		_cacheKey = key;
		_cache = QImage(size() * ratio, QImage::Format_ARGB32_Premultiplied);
		_cache.setDevicePixelRatio(ratio);
		_cache.fill(Qt::transparent);

		// Scaling down a lot is smoother before turning it.
		auto source = _preview;
		const auto scale = viewScale() * ratio;
		if (scale < _previewScale) {
			source = _original.scaled(
				std::max(int(std::round(_original.width() * scale)), 1),
				std::max(int(std::round(_original.height() * scale)), 1),
				Qt::IgnoreAspectRatio,
				Qt::SmoothTransformation);
		}
		const auto pixels = double(source.width()) / _original.width();
		auto q = QPainter(&_cache);
		q.setRenderHint(QPainter::SmoothPixmapTransform);
		q.setTransform(QTransform::fromScale(1. / pixels, 1. / pixels) * key);
		q.drawImage(0, 0, source);
	}
	p.drawImage(0, 0, _cache);
}

void PhotoEditor::paintCrop(QPainter &p, const QTransform &view) const {
	const auto all = view.mapRect(QRectF(QPointF(), _state.size));
	const auto crop = view.mapRect(_pendingCrop);
	auto outside = QPainterPath();
	outside.addRect(all);
	outside.addRect(crop);
	p.fillPath(outside, st::layerBg);

	p.setPen(QPen(st::mediaviewControlFg, st::lineWidth));
	p.setBrush(Qt::NoBrush);
	p.drawRect(crop);

	// Corners like Signal-Desktop's crop rectangle, outside the crop.
	const auto length = double(st::photoEditorCropHandle);
	const auto thick = double(st::photoEditorCropHandleWidth);
	p.setPen(Qt::NoPen);
	p.setBrush(st::mediaviewControlFg);
	for (const auto &[corner, dx, dy] : {
		std::tuple{ crop.topLeft(), 1., 1. },
		std::tuple{ crop.topRight(), -1., 1. },
		std::tuple{ crop.bottomRight(), -1., -1. },
		std::tuple{ crop.bottomLeft(), 1., -1. },
	}) {
		const auto outer = corner - QPointF(dx, dy) * thick;
		p.drawRect(QRectF(
			QPointF(outer.x(), outer.y()),
			QPointF(outer.x() + dx * (length + thick), outer.y() + dy * thick)
		).normalized());
		p.drawRect(QRectF(
			QPointF(outer.x(), outer.y()),
			QPointF(outer.x() + dx * thick, outer.y() + dy * (length + thick))
		).normalized());
	}
}

void PhotoEditor::paintSelection(QPainter &p) const {
	const auto frame = labelFrame(_selected);
	if (frame.size() < 4) {
		return;
	}
	p.setPen(QPen(st::mediaviewControlFg, st::lineWidth, Qt::DashLine));
	p.setBrush(Qt::NoBrush);
	p.drawPolygon(frame);

	const auto radius = double(st::photoEditorItemHandle);
	p.setPen(QPen(st::mediaviewControlFg, st::lineWidth));
	p.setBrush(st::photoEditorItemBaseHandleFg);
	p.drawEllipse(frame[2], radius, radius);

	p.setBrush(st::mediaviewMenuBg);
	p.drawEllipse(frame[0], radius, radius);
	const auto cross = radius * 0.4;
	p.drawLine(
		frame[0] + QPointF(-cross, -cross),
		frame[0] + QPointF(cross, cross));
	p.drawLine(
		frame[0] + QPointF(cross, -cross),
		frame[0] + QPointF(-cross, cross));
}

void PhotoEditor::updateCursor(QPointF position) {
	auto shape = Qt::ArrowCursor;
	switch (_mode) {
	case Mode::Draw:
		shape = Qt::CrossCursor;
		break;
	case Mode::Crop: {
		const auto part = cropPartAt(position);
		const auto diagonal = (kCropLeft | kCropTop);
		const auto antidiagonal = (kCropRight | kCropTop);
		shape = (part == kCropMove)
			? Qt::SizeAllCursor
			: (part == diagonal || part == (kCropRight | kCropBottom))
			? Qt::SizeFDiagCursor
			: (part == antidiagonal || part == (kCropLeft | kCropBottom))
			? Qt::SizeBDiagCursor
			: (part & (kCropLeft | kCropRight))
			? Qt::SizeHorCursor
			: (part & (kCropTop | kCropBottom))
			? Qt::SizeVerCursor
			: Qt::ArrowCursor;
	} break;
	case Mode::None:
	case Mode::Text: {
		const auto frame = labelFrame(_selected);
		const auto near = [&](int corner) {
			return (frame.size() > corner)
				&& (Length(position - frame[corner])
					<= st::photoEditorItemHandle * 1.5);
		};
		shape = near(0)
			? Qt::PointingHandCursor
			: near(2)
			? Qt::SizeFDiagCursor
			: (labelAt(position) >= 0)
			? Qt::SizeAllCursor
			: (_mode == Mode::Text)
			? Qt::IBeamCursor
			: Qt::ArrowCursor;
	} break;
	}
	setCursor(shape);
}

void PhotoEditor::mousePressEvent(QMouseEvent *e) {
	if (e->button() != Qt::LeftButton) {
		return;
	}
	const auto position = QPointF(e->pos());
	const auto point = view().inverted().map(position);
	_dragStart = point;
	_dragChanged = false;
	switch (_mode) {
	case Mode::Draw:
		startStroke(point);
		break;
	case Mode::Crop:
		_cropPart = cropPartAt(position);
		if (_cropPart) {
			_drag = Drag::Crop;
			_dragCrop = _pendingCrop;
		}
		break;
	case Mode::None:
	case Mode::Text:
		pressLabels(position, point);
		break;
	}
	update();
}

void PhotoEditor::mouseMoveEvent(QMouseEvent *e) {
	const auto position = QPointF(e->pos());
	const auto point = view().inverted().map(position);
	switch (_drag) {
	case Drag::None:
		updateCursor(position);
		return;
	case Drag::Stroke:
		extendStroke(point);
		break;
	case Drag::Move:
		if (const auto target = label(_selected)) {
			target->center = _dragLabel.center + (point - _dragStart);
			_dirty = true;
		}
		break;
	case Drag::Scale:
		if (const auto target = label(_selected)) {
			const auto from = _dragStart - _dragLabel.center;
			const auto to = point - _dragLabel.center;
			if (Length(from) > 0.) {
				target->size = std::max(
					_dragLabel.size * Length(to) / Length(from),
					st::photoEditorTextMin / viewScale());
				target->angle = Normalized(
					_dragLabel.angle + Degrees(to) - Degrees(from));
				_dirty = true;
			}
		}
		break;
	case Drag::Crop:
		dragCrop(point);
		break;
	}
	_dragChanged = true;
	update();
}

void PhotoEditor::mouseReleaseEvent(QMouseEvent *e) {
	if (e->button() != Qt::LeftButton) {
		return;
	}
	const auto drag = std::exchange(_drag, Drag::None);
	if (drag == Drag::Stroke) {
		auto &stroke = std::get<Stroke>(_state.objects.back());
		stroke.path.lineTo(_strokeLast);
		commit();
	} else if ((drag == Drag::Move || drag == Drag::Scale)
		&& _dragChanged) {
		commit();
	}
	updateCursor(QPointF(e->pos()));
	update();
}

void PhotoEditor::mouseDoubleClickEvent(QMouseEvent *e) {
	if (_mode == Mode::None && e->button() == Qt::LeftButton) {
		const auto index = labelAt(QPointF(e->pos()));
		if (index >= 0) {
			_selected = index;
			setMode(Mode::Text);
		}
	}
}

void PhotoEditor::keyPressEvent(QKeyEvent *e) {
	const auto key = e->key();
	if (e->matches(QKeySequence::Undo)) {
		undo();
	} else if (e->matches(QKeySequence::Redo)) {
		redo();
	} else if (_editing >= 0) {
		const auto text = e->text();
		if (key == Qt::Key_Escape) {
			setMode(Mode::None);
		} else if (key == Qt::Key_Return || key == Qt::Key_Enter) {
			editText([](QString &text) { text += QChar('\n'); });
		} else if (key == Qt::Key_Backspace) {
			editText(RemoveLastCharacter);
		} else if (e->matches(QKeySequence::Paste)) {
			const auto pasted = QGuiApplication::clipboard()->text();
			editText([=](QString &text) { text += pasted; });
		} else if (!text.isEmpty()
			&& (text.front().isPrint() || text.front().isSurrogate())) {
			editText([=](QString &edited) { edited += text; });
		}
	} else if (key == Qt::Key_Escape) {
		if (_mode == Mode::None) {
			close();
		} else {
			setMode(Mode::None);
		}
	} else if (key == Qt::Key_Return || key == Qt::Key_Enter) {
		if (_mode == Mode::None) {
			finish();
		} else {
			finishMode();
		}
	} else if ((key == Qt::Key_Delete || key == Qt::Key_Backspace)
		&& label(_selected)) {
		removeLabel(_selected);
	}
}

void PhotoEditor::inputMethodEvent(QInputMethodEvent *e) {
	const auto text = e->commitString();
	if (!text.isEmpty()) {
		editText([=](QString &edited) { edited += text; });
	}
	e->accept();
}

} // namespace

void Show(not_null<QWidget*> parent, QImage image, Fn<void(QImage)> done) {
	if (!image.isNull()) {
		Ui::CreateChild<PhotoEditor>(
			parent.get(),
			std::move(image),
			std::move(done));
	}
}

} // namespace Editor
