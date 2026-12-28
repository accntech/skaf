//! JPEG marker and APP14 inspection. No entropy decoding.
//!
//! Marker layout follows ITU-T T.81 B.1 and B.2.2. The lightweight frame
//! probe and strict APP14 probe intentionally retain their callers' different
//! acceptance rules. Use `inspect` for bounded segment metadata.
#![forbid(unsafe_code)]

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameKind {
    pub marker: u8,
    pub precision: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame {
    pub kind: FrameKind,
    pub width: u16,
    pub height: u16,
    pub components: u8,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Inspection {
    pub frame: Option<Frame>,
    pub adobe_marker: bool,
    pub adobe_transform: Option<u8>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Policy {
    FrameProbe,
    AdobeProbe,
    CompleteSegments,
}

#[derive(Clone, Copy)]
struct Segment<'a> {
    marker: u8,
    payload: &'a [u8],
}

fn image_payload(input: &[u8]) -> Option<&[u8]> {
    input.strip_prefix(&[0xff, 0xd8])
}

fn is_frame(marker: u8) -> bool {
    matches!(marker,0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf)
}

fn be16(input: &[u8]) -> Option<u16> {
    Some(u16::from_be_bytes(input.first_chunk().copied()?))
}

struct Segments<'a> {
    next: Option<&'a [u8]>,
    policy: Policy,
}

impl<'a> Segments<'a> {
    fn new(input: &'a [u8], policy: Policy) -> Self {
        Self {
            next: image_payload(input),
            policy,
        }
    }

    fn split_marker(&self, bytes: &'a [u8]) -> Option<(u8, &'a [u8])> {
        let after_ff = bytes.strip_prefix(&[0xff])?;
        let (marker, rest) = if self.policy == Policy::AdobeProbe {
            after_ff.split_first()?
        } else {
            let marker_at = after_ff.iter().position(|&byte| byte != 0xff)?;
            after_ff[marker_at..].split_first()?
        };
        Some((*marker, rest))
    }
}

impl<'a> Iterator for Segments<'a> {
    type Item = Segment<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut bytes = self.next.take()?;
        loop {
            let (marker, length_and_payload) = self.split_marker(bytes)?;
            if marker == 0xda || (marker == 0xd9 && self.policy != Policy::AdobeProbe) {
                return None;
            }
            if self.policy != Policy::AdobeProbe && matches!(marker, 0x01 | 0xd0..=0xd8) {
                bytes = length_and_payload;
                continue;
            }
            let length = usize::from(be16(length_and_payload)?);
            if self.policy == Policy::FrameProbe && is_frame(marker) {
                // Classification needs only the first sample byte. A decoder
                // validates the actual SOF length once it opens the frame.
                return Some(Segment {
                    marker,
                    payload: length_and_payload.get(2..)?,
                });
            }
            if self.policy != Policy::FrameProbe {
                let (segment, next) = length_and_payload.split_at_checked(length)?;
                let payload = segment.get(2..)?;
                self.next = Some(next);
                return Some(Segment { marker, payload });
            }
            // Legacy frame routing skips preceding marker segments according to
            // their declared length, including a length below two.
            bytes = length_and_payload.get(length..)?;
        }
    }
}

pub fn frame(input: &[u8]) -> Option<FrameKind> {
    let segment = Segments::new(input, Policy::FrameProbe).next()?;
    Some(FrameKind {
        marker: segment.marker,
        precision: *segment.payload.first()?,
    })
}

pub fn finer_than_first(input: &[u8]) -> bool {
    let Some(segment) = Segments::new(input, Policy::FrameProbe).next() else {
        return false;
    };
    if !matches!(segment.marker, 0xc2 | 0xc6 | 0xca | 0xce) {
        return false;
    }
    let Some(&components) = segment.payload.get(5) else {
        return false;
    };
    let sampling = segment.payload.get(7..).into_iter().flatten().step_by(3);
    let mut sampling = sampling.take(usize::from(components).max(1));
    let Some(&first) = sampling.next() else {
        return false;
    };
    sampling.any(|&factor| factor >> 4 > first >> 4 || factor & 15 > first & 15)
}

pub fn adobe_transform(input: &[u8]) -> Option<u8> {
    Segments::new(input, Policy::AdobeProbe)
        .find(|segment| segment.marker == 0xee && segment.payload.starts_with(b"Adobe"))?
        .payload
        .get(11)
        .copied()
}

/// Collect metadata before SOS or EOI. Accept marker fill bytes and stop at the
/// first malformed segment. Later Adobe markers can supply the transform if
/// an earlier one carried only the identifier.
pub fn inspect(input: &[u8]) -> Inspection {
    let mut result = Inspection::default();
    for Segment { marker, payload } in Segments::new(input, Policy::CompleteSegments) {
        if is_frame(marker) && result.frame.is_none() {
            if let [precision, h0, h1, w0, w1, components, ..] = payload {
                result.frame = Some(Frame {
                    kind: FrameKind {
                        marker,
                        precision: *precision,
                    },
                    width: u16::from_be_bytes([*w0, *w1]),
                    height: u16::from_be_bytes([*h0, *h1]),
                    components: *components,
                });
            }
        } else if marker == 0xee && payload.starts_with(b"Adobe") {
            result.adobe_marker = true;
            if let Some(&transform) = payload.get(11) {
                result.adobe_transform = Some(transform);
            }
        }
    }
    result
}
