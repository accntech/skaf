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

impl RenderOnce for Collapsible {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scope = ElementId::NamedChild(self.id.into(), "collapsible".into());
        let (reveal, last_height) = window.with_element_namespace(scope.clone(), |window| {
            let reveal = motion::collapsible("reveal", self.expanded, window, cx);
            let last_height = window.use_keyed_state("height", cx, |_, _| None::<Pixels>);
            (reveal, last_height)
        });
        let progress = reveal.value.clamp(0., 1.);
        let animating = matches!(reveal.status, MotionStatus::Delayed | MotionStatus::Running);

        if !self.expanded && !animating && progress <= 0. {
            return div().into_any_element();
        }

        let clipped = animating || progress < 1.;
        let content = div()
            .w_full()
            .when(clipped, |d| d.opacity(progress))
            .child(self.body)
            .into_any_element();

        RevealFrame {
            id: ElementId::NamedChild(scope.into(), "frame".into()),
            progress,
            clipped,
            last_height,
            child: content,
        }
        .into_any_element()
    }
}

struct RevealFrame {
    id: ElementId,
    progress: f32,
    clipped: bool,
    last_height: Entity<Option<Pixels>>,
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
        if !self.clipped {
            return (self.child.request_layout(window, cx), ());
        }
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = match *self.last_height.read(cx) {
            Some(height) => (height * self.progress).into(),
            None => px(0.).into(),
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
        if !self.clipped {
            if *self.last_height.read(cx) != Some(bounds.size.height) {
                self.last_height
                    .update(cx, |height, _| *height = Some(bounds.size.height));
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
        if *self.last_height.read(cx) != Some(measured.height) {
            self.last_height
                .update(cx, |height, _| *height = Some(measured.height));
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
        if self.clipped {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                self.child.paint(window, cx);
            });
        } else {
            self.child.paint(window, cx);
        }
    }
}
