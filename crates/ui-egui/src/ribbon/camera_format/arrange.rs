//! Camera Format ▸ Arrange: the picture/shape ordering, align, group and rotate controls.

use super::super::SlideApp;
use super::super::arrange::arrange_group;
use craft::menu::ribbon::RibbonRow;

pub(super) fn arrange_section(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    arrange_group(app, row);
}

#[cfg(test)]
mod tests;
