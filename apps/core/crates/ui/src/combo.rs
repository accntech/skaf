//! Editable combobox frame with an inline trailing trigger and no internal divider.
use super::{field::CompoundFieldFrame, *};
use gpui_component::Sizable as _;

/// Call `build` for the standard field gutter. The trailing trigger owns its popup or menu.
#[derive(IntoElement)]
pub struct ComboControl {
    id: ElementId,
    field: Entity<InputState>,
    input: Input,
    label: SharedString,
    invalid: bool,
    enabled: bool,
    open: bool,
    height: Pixels,
    trailing: AnyElement,
}

impl ComboControl {
    pub fn new(
        id: impl Into<ElementId>,
        field: &Entity<InputState>,
        label: impl Into<SharedString>,
        trailing: impl IntoElement,
    ) -> Self {
        let label = label.into();
        Self {
            id: id.into(),
            field: field.clone(),
            input: Input::new(field)
                .small()
                .aria_label(label.clone())
                .pl(choice::TRIGGER_PADDING)
                .pr(px(6.))
                .py_0()
                .text_size(px(13.)),
            label,
            invalid: false,
            enabled: true,
            open: false,
            height: px(32.),
            trailing: trailing.into_any_element(),
        }
    }

    /// Standard inline chevron trigger styled for the right segment of a `ComboControl`.
    pub fn trigger(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        enabled: bool,
        c: Colors,
    ) -> Button {
        let label = label.into();
        Button::new(id, label.clone())
            .tip(label)
            .enabled(enabled)
            .flex_none()
            .w(px(22.))
            .h(px(30.))
            .px_0()
            .segment(surface::SegmentEdge::Right, surface::CONTROL - px(1.))
            .text_color(c.fg.alpha(0.75))
            .child(icon("chevron-down", 13.))
    }

    pub fn configure(mut self, configure: impl FnOnce(Input) -> Input) -> Self {
        self.input = configure(self.input);
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn height(mut self, height: Pixels) -> Self {
        self.height = height;
        self
    }

    pub fn build(self) -> Div {
        div().flex_none().min_w_0().p(px(FIELD_GUTTER)).child(self)
    }
}

impl RenderOnce for ComboControl {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = self.field.read(cx).has_selection_focus(w, cx) || self.open;
        let input = input_height(
            self.input.disabled(!self.enabled).appearance(false),
            self.height - px(2.),
        );
        let debug_id = self.id.clone();
        let frame = row()
            .id(self.id)
            .group("combo")
            .debug_selector(move || debug_id.to_string())
            .role(Role::Group)
            .aria_label(self.label);
        CompoundFieldFrame {
            corner: surface::CONTROL,
            height: self.height,
            focused,
            invalid: self.invalid,
            hover_group: self.enabled.then_some("combo"),
        }
        .render(frame, cx, |frame| {
            frame.child(div().flex_1().min_w_0().child(input)).child(
                row()
                    .flex_none()
                    .h_full()
                    .items_center()
                    .child(self.trailing),
            )
        })
    }
}
