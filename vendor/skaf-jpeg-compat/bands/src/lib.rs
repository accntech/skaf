//! Row-bounded reconstruction for sequential JPEG scans.
//!
//! MCU and restart geometry follow ITU-T T.81 Annex B. Inverse DCT
//! reconstruction is separable (Annex A), with reduced blocks sampled at
//! the centres of the output cells. Chroma planes use centred interpolation.
mod index;
mod reconstruct;
mod scan;

pub use index::{RestartIndex, SeekPoint};
pub use reconstruct::{Color, Component, Geometry, InverseDct, Plan, Rows, Tap};
pub use scan::{Band, BandReader, JpegBands};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Format,
    Geometry,
    Memory,
    Seek,
    MissingLine,
}
