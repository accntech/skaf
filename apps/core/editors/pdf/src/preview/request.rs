use super::*;

pub(super) fn same_page_revision(a: RenderRequest, b: RenderRequest) -> bool {
    a.page == b.page && a.tag == b.tag
}

pub(super) fn screen_request(
    page: usize,
    density: f32,
    width: f32,
    height: f32,
    tag: u64,
) -> RenderRequest {
    let scale = density
        .min(4050. / width.max(height))
        .min((12_000_000. / (width * height)).sqrt())
        .max(0.001);
    RenderRequest {
        page,
        kind: RequestKind::Bgra,
        scale,
        tag,
        ..Default::default()
    }
}
