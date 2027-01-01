//! Animated vertical reveal for collapsible section bodies.
use super::*;
use gpui_base::MotionStatus;

/// Animate a collapsible section's body in and out while unmounting it once collapsed.
pub fn collapsible(id: impl Into<ElementId>, expanded: bool, body: Div) -> Collapsible {
    Collapsible {
        id: id.into(),
        expanded,
        body,
    }
}

#[derive(IntoElement)]
pub struct Collapsible {
    id: ElementId,
    expanded: bool,
    body: Div,
}

enum BodyMount {
    Unmounted,
    Clipped(f32),
    Natural,
}

impl BodyMount {
    fn from_motion(expanded: bool, status: MotionStatus, progress: f32) -> Self {
        let progress = progress.clamp(0., 1.);
        let animating = matches!(status, MotionStatus::Delayed | MotionStatus::Running);
        if !expanded && !animating && progress <= 0. {
            Self::Unmounted
        } else if animating || progress < 1. {
            Self::Clipped(progress)
        } else {
            Self::Natural
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum BodyHeight {
    Unmeasured,
    Measured(Pixels),
}

enum LayoutMode {
    Natural,
    Clipped(f32),
}

impl RenderOnce for Collapsible {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scope = ElementId::NamedChild(self.id.into(), "collapsible".into());
        let (reveal, last_height) = window.with_element_namespace(scope.clone(), |window| {
            let reveal = motion::collapsible("reveal", self.expanded, window, cx);
            let last_height = window.use_keyed_state("height", cx, |_, _| BodyHeight::Unmeasured);
            (reveal, last_height)
        });
        let (layout, content) =
            match BodyMount::from_motion(self.expanded, reveal.status, reveal.value) {
                BodyMount::Unmounted => return div().into_any_element(),
                BodyMount::Natural => (LayoutMode::Natural, div().w_full().child(self.body)),
                BodyMount::Clipped(progress) => (
                    LayoutMode::Clipped(progress),
                    div().w_full().opacity(progress).child(self.body),
                ),
            };

        RevealFrame {
            id: ElementId::NamedChild(scope.into(), "frame".into()),
            layout,
            last_height,
            child: content.into_any_element(),
        }
        .into_any_element()
    }
}

struct RevealFrame {
    id: ElementId,
    layout: LayoutMode,
    last_height: Entity<BodyHeight>,
    child: AnyElement,
}

impl Element for RevealFrame {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let LayoutMode::Clipped(progress) = self.layout else {
            return (self.child.request_layout(window, cx), ());
        };
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = match *self.last_height.read(cx) {
            BodyHeight::Measured(height) => (height * progress).into(),
            BodyHeight::Unmeasured => px(0.).into(),
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if matches!(self.layout, LayoutMode::Natural) {
            if *self.last_height.read(cx) != BodyHeight::Measured(bounds.size.height) {
                self.last_height.update(cx, |height, _| {
                    *height = BodyHeight::Measured(bounds.size.height)
                });
            }
            self.child.prepaint(window, cx);
            return;
        }
        let measured = self.child.layout_as_root(
            size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::MinContent,
            ),
            window,
            cx,
        );
        if *self.last_height.read(cx) != BodyHeight::Measured(measured.height) {
            self.last_height.update(cx, |height, _| {
                *height = BodyHeight::Measured(measured.height)
            });
            window.request_animation_frame();
        }
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.child.prepaint_at(bounds.origin, window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if matches!(self.layout, LayoutMode::Clipped(_)) {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                self.child.paint(window, cx);
            });
        } else {
            self.child.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BodyMount, MotionStatus};

    #[test]
    fn collapsible_body_mount_follows_motion_and_unmounts_after_exit() {
        let mount = BodyMount::from_motion;
        assert!(matches!(
            mount(false, MotionStatus::Idle, 0.),
            BodyMount::Unmounted
        ));
        assert!(matches!(
            mount(true, MotionStatus::Delayed, 0.),
            BodyMount::Clipped(0.)
        ));
        assert!(matches!(
            mount(true, MotionStatus::Finished, 1.),
            BodyMount::Natural
        ));
        assert!(matches!(
            mount(false, MotionStatus::Running, 0.5),
            BodyMount::Clipped(0.5)
        ));
        assert!(matches!(
            mount(false, MotionStatus::Finished, 0.),
            BodyMount::Unmounted
        ));
    }
}
