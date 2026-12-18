//! Native controls shared with the installer and the explorer.
use crate::{assets::Icon, theme};
use gpui::{AnyElement, App, ClickEvent, SharedString, Window, div, prelude::*};
pub(crate) fn l(key: &str) -> String {
    let id = format!("native.{key}");
    rust_i18n::t!(id.as_str()).into_owned()
}
pub(crate) fn button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    action: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    use crate::components::{Button, ButtonVariant};
    Button::new(id, label)
        .variant(if on {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Quiet
        })
        .on_click(action)
        .into_any_element()
}
pub(crate) fn icon(
    id: &'static str,
    i: Icon,
    hover: String,
    action: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    use crate::components::IconButton;
    IconButton::new(id, i, hover.clone())
        .on_click(action)
        .tooltip(move |_, cx| cx.new(|_| Hint(hover.clone())).into())
        .into_any_element()
}
struct Hint(String);
impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        theme::type_dense(
            div()
                .bg(theme::surface())
                .text_color(theme::text())
                .rounded(theme::r_row())
                .p(theme::s_8())
                .child(self.0.clone()),
        )
    }
}
