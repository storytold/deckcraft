//! Camera Format ▸ Arrange: the picture/shape ordering, align, group and rotate controls.

use craft::menu::ribbon::RibbonRow;

use super::super::SlideApp;
use super::super::arrange::arrange_group;

pub(super) fn arrange_section(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    arrange_group(app, row);
}
