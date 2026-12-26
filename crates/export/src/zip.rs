//! Package writer. Keep the first failure sticky so a broken archive cannot
//! reach the save dialog with a silently missing component.
use skaf_docs_archive::{Compression, Writer};

pub struct Zip(Option<Writer>);
impl Default for Zip {
    fn default() -> Self {
        Self(Some(Writer::new()))
    }
}
impl Zip {
    pub fn add(&mut self, name: &str, data: &[u8], compress: bool) {
        if let Some(output) = self.0.as_mut() {
            let mode = match compress {
                true => Compression::Deflated,
                false => Compression::Stored,
            };
            if output.add(name, data, mode).is_err() {
                self.0 = None;
            }
        }
    }
    pub fn finish(self) -> Vec<u8> {
        self.0.and_then(|output| output.finish().ok()).unwrap_or_default()
    }
}
