use std::path::Path;

use serde_json::Value;
use skaf_pdf_engine::{Activation3d, Edit, MAX_3D_MODEL_BYTES, MarkFile, Model3dFormat};

use crate::comments::rect_to_user;
use crate::{Args, Automation, Result, ToolError, failed};

/// The largest side of a 3D model's box, in points: the largest page PDF allows (ISO 32000-2 Annex C).
const MAX_MODEL_SIDE: f64 = 14_400.0;

use std::sync::Arc;
impl Automation {
    pub(crate) fn model_add(&mut self, a: &Args) -> Result<Value> {
        let page = self.page(a)?;
        let area = a.nums::<4>("rect")?.ok_or_else(|| Args::missing("rect"))?;
        if (0..2).any(|i| !(1.0..=MAX_MODEL_SIDE).contains(&(area[i + 2] - area[i]).abs())) {
            return Err(ToolError::InvalidArgs(format!(
                "rect must be [x0, y0, x1, y1] with each side at least 1 pt and at most {MAX_MODEL_SIDE} pt"
            )));
        }
        let rect = rect_to_user(&self.doc(a)?.info.pages[page], area);
        let activation = if let Some(op) = a.opt_str("activation")? {
            Activation3d::ALL
                .into_iter()
                .find_map(|(key, word)| (word == op).then_some(key))
                .ok_or_else(|| Args::wrong("activation", &format!("one of: {}", Activation3d::ALL.map(|v| v.1).join(", "))))?
        } else {
            Activation3d::default()
        };
        let source = self.resolve(a.str("path")?, false)?;
        let model = Arc::new(read_model(&source, MAX_3D_MODEL_BYTES)?);
        let name = a.opt_str("name")?.map(String::from).unwrap_or_else(|| source.file_stem().unwrap_or_default().to_string_lossy().into_owned());
        let poster = a
            .opt_str("poster")?
            .map(|input| -> Result<_> {
                let p = self.resolve(input, false)?;
                let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let page =
                    usize::try_from(a.opt_int("poster_page")?.unwrap_or(1).max(1) - 1).map_err(|_| Args::wrong("poster_page", "a valid page"))?;
                Ok(MarkFile { page, bytes: Arc::new(crate::read_input(&p)?), name })
            })
            .transpose()?;
        self.apply(a, Edit::AddModel3d { name, rect, page, model, poster, activation })
    }
}
fn read_model(path: &Path, max: usize) -> Result<Vec<u8>> {
    use std::io::Read;
    let io = |err: std::io::Error| failed(format!("{}: {err}", path.display()));
    let file = std::fs::File::open(path).map_err(io)?;
    if let Ok(meta) = file.metadata()
        && meta.is_file()
        && meta.len() > max as u64
    {
        return Err(failed(format!("the 3D model is {} bytes; the largest accepted is {max}", meta.len())));
    }
    let mut stream = file.take((max as u64).saturating_add(1));
    let mut data = Vec::with_capacity(4096);
    stream.by_ref().take(4).read_to_end(&mut data).map_err(io)?;
    Model3dFormat::detect(&data).map_err(failed)?;
    stream.read_to_end(&mut data).map_err(io)?;
    if data.len() <= max { Ok(data) } else { Err(failed(format!("the 3D model is more than {max} bytes, the largest accepted"))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_model_is_read_whole_when_it_fits() {
        let dir = tempfile::tempdir().unwrap();
        let mut prc = b"PRC".to_vec();
        prc.extend_from_slice(&[7; 40]);
        assert_eq!(read_model(&file(dir.path(), "m.prc", &prc), 64).unwrap(), prc);
        assert_eq!(read_model(&file(dir.path(), "m.u3d", b"U3D\0x"), 6).unwrap(), b"U3D\0x");
    }

    #[test]
    fn a_model_past_the_cap_is_refused_by_its_size_before_it_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = file(dir.path(), "big.prc", &[b'P', b'R', b'C', 0, 0, 0, 0, 0, 0, 0]);
        let err = read_model(&path, 4).unwrap_err().to_string();
        assert!(err.contains("is 10 bytes") && err.contains("largest accepted is 4"), "the file's own size, from the file system: {err}");
    }

    #[test]
    fn a_file_that_is_not_a_model_is_refused_by_its_header() {
        let dir = tempfile::tempdir().unwrap();
        for junk in [&b"%PDF-1.7 a page"[..], b"PR", b"", b"U3DX and more"] {
            let err = read_model(&file(dir.path(), "junk.bin", junk), 64).unwrap_err().to_string();
            assert!(err.contains("not a 3D model"), "{junk:?}: {err}");
        }
    }
}
