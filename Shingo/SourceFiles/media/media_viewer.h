// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/weak_ptr.h"
#include "data/data_types.h"
#include "ui/effects/animations.h"
#include "ui/rp_widget.h"

namespace Ui {
class IconButton;
} // namespace Ui

namespace Media {

// A photo shown over the whole window. Closes on Escape or a click, and
// deletes itself when closed.
class Viewer final : public Ui::RpWidget, public base::has_weak_ptr {
public:
	Viewer(QWidget *parent, const Data::Attachment &attachment);

	void close();

protected:
	void paintEvent(QPaintEvent *e) override;
	void keyPressEvent(QKeyEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;

private:
	void load();
	void save();
	void updateGeometry();

	const Data::Attachment _attachment;
	QImage _image;
	Ui::Animations::Simple _shown;
	bool _closing = false;
	not_null<Ui::IconButton*> _save;
	not_null<Ui::IconButton*> _close;

};

} // namespace Media
