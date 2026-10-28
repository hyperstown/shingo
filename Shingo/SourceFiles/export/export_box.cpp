// This file is part of Shingo, a native Signal client.
#include "export/export_box.h"

#include "core/core_service.h"
#include "core/settings.h"
#include "data/data_session.h"
#include "ui/effects/animations.h"
#include "ui/layers/generic_box.h"
#include "ui/text/text_utilities.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/checkbox.h"
#include "ui/widgets/labels.h"
#include "ui/format.h"
#include "ui/painter.h"
#include <QtCore/QDir>
#include <QtCore/QStandardPaths>
#include <QtCore/QUrl>
#include <QtGui/QDesktopServices>
#include <QtWidgets/QFileDialog>
#include "styles/style_export.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"

namespace Export {
namespace {

constexpr auto kMegabyte = int64(1024 * 1024);
// Telegram's size limits, 1 MB to 4000 MB.
constexpr auto kSizeValueCount = 100;
constexpr auto kProgressDuration = crl::time(200);

enum class Format {
	Html,
	Json,
	Both,
};

// Mirrors SizeLimitByIndex in tdesktop's export_view_settings.cpp.
[[nodiscard]] int64 SizeLimitByIndex(int index) {
	index += 1;
	const auto megabytes = (index <= 10)
		? index
		: (index <= 30)
		? (10 + (index - 10) * 2)
		: (index <= 40)
		? (50 + (index - 30) * 5)
		: (index <= 60)
		? (100 + (index - 40) * 10)
		: (index <= 70)
		? (300 + (index - 60) * 20)
		: (index <= 80)
		? (500 + (index - 70) * 50)
		: (index <= 90)
		? (1000 + (index - 80) * 100)
		: (2000 + (index - 90) * 200);
	return megabytes * kMegabyte;
}

[[nodiscard]] int SizeLimitIndex(int64 limit) {
	for (auto index = 0; index != kSizeValueCount; ++index) {
		if (SizeLimitByIndex(index) >= limit) {
			return index;
		}
	}
	return kSizeValueCount - 1;
}

[[nodiscard]] QString SizeLimitText(int64 limit) {
	return u"Size limit: %1 MB"_q.arg(limit / kMegabyte);
}

[[nodiscard]] QString DefaultPath() {
	return QStandardPaths::writableLocation(
		QStandardPaths::DownloadLocation) + u"/Shingo"_q;
}

[[nodiscard]] QString StepText(const Data::ExportProgress &progress) {
	const auto counted = [&](const QString &what) {
		return u"%1: %2 of %3"_q.arg(what).arg(progress.done).arg(progress.total);
	};
	switch (progress.step) {
	case Data::ExportStep::Downloading: return counted(u"Downloading files"_q);
	case Data::ExportStep::Copying: return counted(u"Copying files"_q);
	case Data::ExportStep::Writing: return counted(u"Writing messages"_q);
	}
	Unexpected("Step in StepText.");
}

// A line with a round knob that stops at each value, like Telegram's
// export size slider.
class StepSlider final : public Ui::RpWidget {
public:
	StepSlider(
		QWidget *parent,
		int count,
		int index,
		Fn<void(int)> changed);

protected:
	void paintEvent(QPaintEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;

private:
	void seekTo(int x);

	const style::MediaSlider &_st;
	const int _count = 0;
	int _index = 0;
	bool _pressed = false;
	const Fn<void(int)> _changed;

};

StepSlider::StepSlider(
	QWidget *parent,
	int count,
	int index,
	Fn<void(int)> changed)
: RpWidget(parent)
, _st(st::exportFileSizeSlider)
, _count(count)
, _index(index)
, _changed(std::move(changed)) {
	resize(width(), _st.seekSize.height());
	setCursor(style::cur_pointer);
}

void StepSlider::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	auto hq = PainterHighQualityEnabler(p);
	const auto seek = QSizeF(_st.seekSize);
	const auto available = width() - seek.width();
	const auto progress = (_count > 1) ? (_index / float64(_count - 1)) : 0.;
	const auto center = seek.width() / 2. + available * progress;
	const auto line = QRectF(
		seek.width() / 2.,
		(height() - _st.width) / 2.,
		available,
		_st.width);
	const auto radius = _st.width / 2.;
	p.setPen(Qt::NoPen);
	p.setBrush(_st.inactiveFg);
	p.drawRoundedRect(line, radius, radius);
	p.setBrush(_st.activeFg);
	p.drawRoundedRect(
		QRectF(line.x(), line.y(), center - line.x(), line.height()),
		radius,
		radius);
	p.drawEllipse(QRectF(
		QPointF(center - seek.width() / 2., (height() - seek.height()) / 2.),
		seek));
}

void StepSlider::mousePressEvent(QMouseEvent *e) {
	_pressed = true;
	seekTo(e->pos().x());
}

void StepSlider::mouseMoveEvent(QMouseEvent *e) {
	if (_pressed) {
		seekTo(e->pos().x());
	}
}

void StepSlider::mouseReleaseEvent(QMouseEvent *e) {
	_pressed = false;
}

void StepSlider::seekTo(int x) {
	const auto seek = _st.seekSize.width();
	const auto available = std::max(width() - seek, 1);
	const auto progress = std::clamp((x - seek / 2.) / available, 0., 1.);
	const auto index = int(base::SafeRound(progress * (_count - 1)));
	if (_index != index) {
		_index = index;
		update();
		_changed(index);
	}
}

} // namespace

void SettingsBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		const QString &conversationId,
		Fn<void()> started) {
	box->setTitle(rpl::single(u"Chat export settings"_q));
	box->setWidth(st::boxWideWidth);

	struct State {
		Data::ExportOptions options;
		QString path; // Empty for the default.
	};
	const auto state = box->lifetime().make_state<State>(State{
		.options = Core::ExportOptionsSetting(),
		.path = Core::ExportPathSetting(),
	});
	const auto option = [&](
			const QString &text,
			bool Data::ExportOptions::*field) {
		const auto checkbox = box->addRow(
			object_ptr<Ui::Checkbox>(
				box,
				text,
				state->options.*field,
				st::defaultBoxCheckbox),
			st::exportSettingPadding);
		checkbox->checkedChanges(
		) | rpl::on_next([=](bool checked) {
			state->options.*field = checked;
		}, checkbox->lifetime());
	};
	option(u"Photos"_q, &Data::ExportOptions::photos);
	option(u"Videos"_q, &Data::ExportOptions::videos);
	option(u"Voice messages"_q, &Data::ExportOptions::voiceMessages);
	option(u"Stickers"_q, &Data::ExportOptions::stickers);
	option(u"GIFs"_q, &Data::ExportOptions::gifs);
	option(u"Files"_q, &Data::ExportOptions::files);

	const auto sizeLabel = box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			SizeLimitText(state->options.sizeLimit),
			st::boxLabel),
		st::exportFileSizeLabelPadding);
	box->addRow(
		object_ptr<StepSlider>(
			box,
			kSizeValueCount,
			SizeLimitIndex(state->options.sizeLimit),
			[=](int index) {
				state->options.sizeLimit = SizeLimitByIndex(index);
				sizeLabel->setText(SizeLimitText(state->options.sizeLimit));
			}),
		st::exportFileSizePadding);

	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			u"Location and format"_q,
			st::exportHeaderLabel),
		st::exportHeaderPadding);
	const auto location = box->addRow(
		object_ptr<Ui::FlatLabel>(box, st::exportLocationLabel),
		st::exportLocationPadding);
	const auto refreshLocation = [=] {
		const auto shown = state->path.isEmpty()
			? u"Downloads/Shingo"_q
			: QDir::toNativeSeparators(state->path);
		location->setMarkedText(TextWithEntities{
			u"Download path: "_q,
		}.append(Ui::Text::Link(shown)));
	};
	refreshLocation();
	location->overrideLinkClickHandler([=] {
		const auto chosen = QFileDialog::getExistingDirectory(
			box->window(),
			u"Choose a Folder"_q,
			state->path.isEmpty() ? DefaultPath() : state->path);
		if (!chosen.isEmpty()) {
			state->path = (QDir(chosen) == QDir(DefaultPath()))
				? QString()
				: chosen;
			refreshLocation();
		}
	});
	const auto format = std::make_shared<Ui::RadioenumGroup<Format>>(
		!state->options.json
			? Format::Html
			: !state->options.html
			? Format::Json
			: Format::Both);
	const auto addFormat = [&](const QString &text, Format value) {
		box->addRow(
			object_ptr<Ui::Radioenum<Format>>(
				box,
				format,
				value,
				text,
				st::defaultBoxCheckbox),
			st::exportSettingPadding);
	};
	addFormat(u"Human-readable HTML"_q, Format::Html);
	addFormat(u"Machine-readable JSON"_q, Format::Json);
	addFormat(u"Both"_q, Format::Both);

	box->addButton(rpl::single(u"Export"_q), [=] {
		auto options = state->options;
		options.html = (format->current() != Format::Json);
		options.json = (format->current() != Format::Html);
		Core::SetExportOptionsSetting(options);
		Core::SetExportPathSetting(state->path);
		session->service()->exportChat(
			conversationId,
			state->path.isEmpty() ? DefaultPath() : state->path,
			options);
		started();
		box->closeBox();
	});
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
}

void ProgressBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		const QString &conversationId) {
	box->setTitle(rpl::single(u"Exporting chat history"_q));
	box->setWidth(st::boxWideWidth);
	box->setCloseByOutsideClick(false);

	struct State {
		bool done = false;
		float64 progress = 0.;
		Ui::Animations::Simple animation;
	};
	const auto state = box->lifetime().make_state<State>();
	const auto service = session->service();
	const auto label = box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			u"Preparing…"_q,
			st::exportProgressLabel));
	const auto bar = box->addRow(
		object_ptr<Ui::RpWidget>(box),
		st::exportProgressPadding);
	bar->resize(bar->width(), st::exportProgressHeight);
	bar->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(bar);
		auto hq = PainterHighQualityEnabler(p);
		const auto radius = st::exportProgressHeight / 2.;
		const auto filled = bar->width()
			* state->animation.value(state->progress);
		p.setPen(Qt::NoPen);
		p.setBrush(st::exportProgressBg);
		p.drawRoundedRect(bar->rect(), radius, radius);
		p.setBrush(st::exportProgressFg);
		p.drawRoundedRect(
			QRectF(0, 0, filled, bar->height()),
			radius,
			radius);
	}, bar->lifetime());
	const auto info = box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			u"Closing this window stops the export."_q,
			st::exportProgressInfoLabel));

	service->exportProgress(
	) | rpl::filter([=](const Data::ExportProgress &progress) {
		return (progress.conversationId == conversationId);
	}) | rpl::on_next([=](const Data::ExportProgress &progress) {
		label->setText(StepText(progress));
		const auto was = state->animation.value(state->progress);
		state->progress = progress.total
			? (progress.done / float64(progress.total))
			: 0.;
		state->animation.start(
			[=] { bar->update(); },
			was,
			state->progress,
			kProgressDuration);
	}, box->lifetime());

	service->exportResults(
	) | rpl::filter([=](const Data::ExportResult &result) {
		return (result.conversationId == conversationId);
	}) | rpl::take(1) | rpl::on_next([=](const Data::ExportResult &result) {
		state->done = true;
		box->clearButtons();
		if (!result.error.isEmpty()) {
			bar->hide();
			box->setTitle(rpl::single(u"Export failed"_q));
			label->setText(u"Couldn't export the chat."_q);
			info->setText(result.error);
			box->addButton(rpl::single(u"Close"_q), [=] {
				box->closeBox();
			});
			return;
		}
		const auto was = state->animation.value(state->progress);
		state->progress = 1.;
		state->animation.start(
			[=] { bar->update(); },
			was,
			state->progress,
			kProgressDuration);
		box->setTitle(rpl::single(u"Chat history exported"_q));
		label->setText(u"Data export completed."_q);
		info->setText(u"Total files: %1\nTotal size: %2"_q
			.arg(result.files)
			.arg(Ui::FormatSize(result.size)));
		const auto folder = result.folder;
		box->addButton(rpl::single(u"Show my data"_q), [=] {
			QDesktopServices::openUrl(QUrl::fromLocalFile(folder));
			box->closeBox();
		});
		box->addButton(rpl::single(u"Close"_q), [=] {
			box->closeBox();
		});
	}, box->lifetime());

	box->addButton(rpl::single(u"Stop"_q), [=] {
		box->closeBox();
	}, st::attentionBoxButton);
	box->boxClosing(
	) | rpl::on_next([=] {
		if (!state->done) {
			service->cancelExport();
		}
	}, box->lifetime());
}

} // namespace Export
