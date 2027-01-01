//! Words and lists with a rule at their left, which sets them apart from what Mako says around them.

use gpui_kit::{Div, ParentElement, SharedString, Styled, div, px};

use super::{
  corner, gap,
  row::hint,
  signs::{Signs, signs},
};
use crate::palette::Palette;

/// Words that came from outside Mako, with a double rule.
pub fn outside(label: impl Into<SharedString>, text: impl Into<SharedString>, palette: &Palette) -> Div {
  let rule = || div().border_color(palette.line).border_l_1();
  rule()
    .pl(px(2.0))
    .child(said(rule(), signs(label), text.into(), palette))
}

/// The rule at the left of a quote in a text that somebody wrote.
pub fn rule(palette: &Palette) -> Div {
  div().bg(palette.line).flex_none().rounded(corner::FULL).w(px(4.0))
}

/// What belongs to the line above it, such as the rest of a list, with a thin rule.
pub fn under(palette: &Palette) -> Div {
  div().border_color(palette.grid).border_l_1().pl(gap::ROW)
}

/// Words of the user, with a thick rule and a pen. Nothing else looks like them.
pub fn yours(label: &str, text: impl Into<SharedString>, palette: &Palette) -> Div {
  let rule = div().border_color(palette.accent).border_l_4().py(gap::TIGHT);
  said(rule, signs(format!("✎ {label}")), text.into(), palette)
}

fn said(rule: Div, label: Signs, text: SharedString, palette: &Palette) -> Div {
  rule
    .flex()
    .flex_col()
    .gap(px(2.0))
    .min_w(px(0.0))
    .px(gap::ROW)
    .child(hint(label, palette))
    .child(div().max_w_full().child(text))
}
