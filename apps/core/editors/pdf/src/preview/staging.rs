//! Keep pending page and detail pixels together until the pair can be shown.
use super::*;

type Main = (RenderRequest, Raster);
type Detail = (RenderRequest, Arc<RenderImage>);

#[derive(Default)]
pub(super) enum StagedRasters {
    #[default]
    Empty,
    Main(Main),
    Detail(Detail),
    Both {
        main: Main,
        detail: Detail,
    },
}

impl StagedRasters {
    pub(super) fn has_main(&self) -> bool {
        matches!(self, Self::Main(_) | Self::Both { .. })
    }

    pub(super) fn has_detail(&self) -> bool {
        matches!(self, Self::Detail(_) | Self::Both { .. })
    }

    pub(super) fn stage_main(&mut self, main: Main) {
        *self = match std::mem::take(self) {
            Self::Empty | Self::Main(_) => Self::Main(main),
            Self::Detail(detail) | Self::Both { detail, .. } => Self::Both { main, detail },
        };
    }

    pub(super) fn stage_detail(&mut self, detail: Detail) {
        *self = match std::mem::take(self) {
            Self::Empty | Self::Detail(_) => Self::Detail(detail),
            Self::Main(main) | Self::Both { main, .. } => Self::Both { main, detail },
        };
    }

    pub(super) fn retain_requests(
        &mut self,
        main_request: Option<RenderRequest>,
        detail_request: Option<RenderRequest>,
    ) {
        if matches!(self, Self::Main((request, _)) | Self::Both { main: (request, _), .. }
            if Some(*request) != main_request)
        {
            let _ = self.take_main();
        }
        let _ = self.take_detail_if(|request| Some(request) != detail_request);
    }

    pub(super) fn take_main(&mut self) -> Option<Main> {
        match std::mem::take(self) {
            Self::Main(main) => Some(main),
            Self::Both { main, detail } => {
                *self = Self::Detail(detail);
                Some(main)
            }
            old => {
                *self = old;
                None
            }
        }
    }

    pub(super) fn take_detail_if(
        &mut self,
        take: impl FnOnce(RenderRequest) -> bool,
    ) -> Option<Detail> {
        let request = match self {
            Self::Detail((request, _))
            | Self::Both {
                detail: (request, _),
                ..
            } => *request,
            _ => return None,
        };
        if !take(request) {
            return None;
        }
        match std::mem::take(self) {
            Self::Detail(detail) => Some(detail),
            Self::Both { main, detail } => {
                *self = Self::Main(main);
                Some(detail)
            }
            _ => None,
        }
    }
}
