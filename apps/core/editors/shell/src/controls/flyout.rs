//! A toolbar button with a corner menu, also reachable by holding or right-clicking.
use gpui::{prelude::*, *};
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use std::{rc::Rc, time::Duration};
use ui::{Button, action_button};

pub type Action = Box<dyn Fn(&mut Window, &mut App)>;
type BuildMenu = Box<dyn Fn(PopupMenu, &Entity<Flyout>, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

pub enum Trigger {
    Tool {
        title: &'static str,
        tip: String,
        // With no primary action yet, a short click opens the menu too.
        action: Option<Action>,
        style: Box<dyn FnOnce(Button) -> Button>,
    },
    Dropdown(Box<Button>),
}

#[derive(IntoElement)]
pub struct Picker {
    pub id: &'static str,
    pub trigger: Trigger,
    pub menu: BuildMenu,
}

#[derive(Default)]
pub struct Flyout {
    state: FlyoutState,
    hold: HoldState,
}

#[derive(Default)]
enum FlyoutState {
    #[default]
    Closed,
    Open {
        selection: MenuSelection,
        menu: Option<Entity<PopupMenu>>,
    },
}

enum MenuSelection {
    Click,
    Drag,
}

#[derive(Default)]
enum HoldState {
    #[default]
    Idle,
    Waiting {
        _timer: Task<()>,
    },
}

/// Keep the task until release. Dropping it cancels a short press.
pub fn after_hold<T: 'static>(cx: &mut Context<T>, open: impl FnOnce(&mut T, &mut Context<T>) + 'static) -> Task<()> {
    let timer = cx.background_executor().timer(Duration::from_millis(350));
    cx.spawn(async move |this, cx| {
        timer.await;
        let _ = this.update(cx, open);
    })
}

impl Flyout {
    fn is_open(&self) -> bool {
        matches!(self.state, FlyoutState::Open { .. })
    }

    fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.transition(if open { FlyoutState::Open { selection: MenuSelection::Click, menu: None } } else { FlyoutState::Closed }, cx);
    }

    fn transition(&mut self, state: FlyoutState, cx: &mut Context<Self>) {
        self.cancel_hold();
        self.state = state;
        cx.notify();
    }

    fn start_hold(&mut self, cx: &mut Context<Self>) {
        let timer = after_hold(cx, |menu, cx| {
            menu.transition(FlyoutState::Open { selection: MenuSelection::Drag, menu: None }, cx);
        });
        self.hold = HoldState::Waiting { _timer: timer };
    }

    fn cancel_hold(&mut self) {
        self.hold = HoldState::Idle;
    }

    fn release(&mut self) {
        self.cancel_hold();
        if let FlyoutState::Open { selection, .. } = &mut self.state {
            *selection = MenuSelection::Click;
        }
    }

    fn menu(&self) -> Option<&Entity<PopupMenu>> {
        match &self.state {
            FlyoutState::Closed => None,
            FlyoutState::Open { menu, .. } => menu.as_ref(),
        }
    }
}

pub fn corner_button(button: Button, tip: impl Into<SharedString>) -> Button {
    let triangle = gpui::canvas(
        |_, _, _| (),
        |b, _, w, _| {
            let mut path = PathBuilder::fill();
            path.move_to(b.bottom_left());
            path.line_to(b.bottom_right());
            path.line_to(b.top_right());
            path.close();
            if let Ok(path) = path.build() {
                w.paint_path(path, w.text_style().color);
            }
        },
    )
    .size(px(5.));
    button.tip(tip).size(px(12.)).pr(px(1.)).pb(px(1.)).child(triangle)
}

impl RenderOnce for Picker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let state = window.use_keyed_state(format!("tool-flyout-{id}"), cx, |_, _| Flyout::default());
        let open = state.read(cx).is_open();
        let trigger = match self.trigger {
            Trigger::Dropdown(button) => {
                return button.choice_menu(move |menu, w, cx| (self.menu)(menu, &state, w, cx)).into_any_element();
            }
            Trigger::Tool { title, tip, action, style } => {
                let button = style(action_button(
                    id,
                    title,
                    window.listener_for(&state, move |menu, _: &ClickEvent, w, cx| {
                        cx.stop_propagation();
                        if !menu.is_open() {
                            if let Some(action) = &action {
                                action(w, cx);
                            } else {
                                menu.set_open(true, cx);
                            }
                        }
                    }),
                ))
                .when(!open, |b| b.tip(tip))
                .expanded(open)
                .h(px(32.))
                .on_action(window.listener_for(&state, |menu, _: &gpui_component::menu::ShowContextMenu, _, cx| menu.set_open(true, cx)))
                .on_mouse_down(MouseButton::Left, window.listener_for(&state, |m, _, _, cx| m.start_hold(cx)))
                .on_mouse_up(MouseButton::Left, window.listener_for(&state, |m, _, _, _| m.release()))
                .on_mouse_up_out(MouseButton::Left, window.listener_for(&state, |m, _, _, _| m.cancel_hold()));
                let label = format!("Choose {title}");
                let corner = action_button(
                    SharedString::from(format!("{id}-corner")),
                    label.clone(),
                    window.listener_for(&state, |menu, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        menu.set_open(true, cx);
                    }),
                );
                div()
                    .relative()
                    .flex_none()
                    .child(button)
                    .child(div().absolute().right_0().bottom_0().occlude().child(corner_button(corner, label).expanded(open)))
                    .into_any_element()
            }
        };
        gpui_base::Popover::new(format!("tool-popup-{id}"))
            .open(state.read(cx).is_open())
            .anchor(Anchor::TopLeft)
            .offset(px(4.))
            .mouse_button(MouseButton::Right)
            .overlay_closable(false)
            .trigger_with(move |_, _, _| trigger)
            .on_open_change(window.listener_for(&state, |m, open: &bool, _, cx| m.set_open(*open, cx)))
            .content(move |_, w, cx| {
                if let Some(menu) = state.read(cx).menu().cloned() {
                    return menu;
                }
                let menu = PopupMenu::build(w, cx, |menu, w, cx| (self.menu)(menu, &state, w, cx));
                state.update(cx, |flyout, cx| {
                    if let FlyoutState::Open { menu: built, .. } = &mut flyout.state {
                        *built = Some(menu.clone());
                    }
                    cx.subscribe(&menu, |flyout, _, _: &DismissEvent, cx| {
                        flyout.set_open(false, cx);
                    })
                    .detach();
                });
                // Focus after the controlled popover has moved focus into its content.
                let focus = menu.focus_handle(cx);
                w.defer(cx, move |w, cx| w.focus(&focus, cx));
                menu
            })
            .into_any_element()
    }
}

/// A press begun on the toolbar has no click event inside the row.
pub fn item(
    flyout: &Entity<Flyout>,
    name: &'static str,
    content: impl Fn() -> Div + 'static,
    choose: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    let select = Rc::new(choose);
    let drag = select.clone();
    let flyout = flyout.downgrade();
    PopupMenuItem::element(move |_, _| {
        let flyout = flyout.clone();
        let drag = drag.clone();
        content().id(name).debug_selector(|| name.to_string()).flex_1().h(px(28.)).on_mouse_up(MouseButton::Left, move |_, w, cx| {
            let _ = flyout.update(cx, |flyout, cx| {
                if matches!(flyout.state, FlyoutState::Open { selection: MenuSelection::Drag, .. }) {
                    cx.stop_propagation();
                    flyout.set_open(false, cx);
                    drag(w, cx);
                }
            });
        })
    })
    .accessibility_label(name)
    .on_click(move |_, w, cx| select(w, cx))
}
