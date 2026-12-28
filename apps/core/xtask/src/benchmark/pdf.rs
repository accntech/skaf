use std::fs::File;
use std::io::{BufWriter, Seek, Write};
use std::path::Path;

use anyhow::Result;
use sha3::Shake256;
use sha3::digest::{ExtendableOutput, Update, XofReader};

struct Pdf {
    output: BufWriter<File>,
    offsets: Vec<u64>,
}

impl Pdf {
    fn create(path: &Path) -> Result<Self> {
        let mut output = BufWriter::new(File::create(path)?);
        writeln!(output, "%PDF-1.7")?;
        Ok(Self {
            output,
            offsets: Vec::new(),
        })
    }

    fn object(
        &mut self,
        write_data: impl FnOnce(&mut BufWriter<File>) -> std::io::Result<()>,
    ) -> Result<()> {
        self.offsets.push(self.output.stream_position()?);
        writeln!(self.output, "{} 0 obj", self.offsets.len())?;
        write_data(&mut self.output)?;
        writeln!(self.output, "\nendobj")?;
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        let start = self.output.stream_position()?;
        let size = self.offsets.len() + 1;
        write!(self.output, "xref\n0 {size}\n0000000000 65535 f \n")?;
        for offset in self.offsets {
            writeln!(self.output, "{offset:010} 00000 n ")?;
        }
        write!(
            self.output,
            "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n"
        )?;
        self.output.flush()?;
        Ok(())
    }
}

pub(super) fn image_pdf(path: &Path, pages: &[usize]) -> Result<()> {
    let mut pdf = Pdf::create(path)?;
    let kids = (0..pages.len())
        .map(|i| format!("{} 0 R", 3 + 3 * i))
        .collect::<Vec<_>>();
    pdf.object(|out| write!(out, "<< /Type /Catalog /Pages 2 0 R >>"))?;
    pdf.object(|out| {
        write!(
            out,
            "<< /Type /Pages /Count {} /Kids [{}] >>",
            pages.len(),
            kids.join(" ")
        )
    })?;
    let mut image = vec![0; 768 * 640 * 3];
    for (i, seed) in pages.iter().enumerate() {
        let page = 3 + 3 * i;
        pdf.object(|out| {
            write!(out, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 768 640] /Contents {} 0 R /Resources << /XObject << /Im {} 0 R >> >> >>", page + 1, page + 2)
        })?;
        let body = "q 768 0 0 640 0 0 cm /Im Do Q";
        pdf.object(|out| {
            write!(
                out,
                "<< /Length {} >>\nstream\n{body}\nendstream",
                body.len()
            )
        })?;
        let mut generator = Shake256::default();
        generator.update(seed.to_string().as_bytes());
        generator.finalize_xof().read(&mut image);
        pdf.object(|out| {
            write!(out, "<< /Type /XObject /Subtype /Image /Width 768 /Height 640 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Length {} >>\nstream\n", image.len())?;
            out.write_all(&image)?;
            write!(out, "\nendstream")
        })?;
    }
    pdf.finish()
}

pub(super) fn reply_pdf(path: &Path) -> Result<()> {
    let mut pdf = Pdf::create(path)?;
    pdf.object(|out| write!(out, "<< /Type /Catalog /Pages 2 0 R >>"))?;
    pdf.object(|out| write!(out, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"))?;
    let references = (4..1005).map(|i| format!("{i} 0 R")).collect::<Vec<_>>();
    pdf.object(|out| {
        write!(
            out,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [{}] >>",
            references.join(" ")
        )
    })?;
    for i in 0..1001 {
        pdf.object(|out| {
            write!(out, "<< /Type /Annot /Subtype /Text /Rect [10 10 30 30] /NM (note-{i}) /Contents (Comment {i})")?;
            if (1..1000).contains(&i) {
                write!(out, " /IRT {} 0 R", i + 3)?;
            }
            write!(out, " >>")
        })?;
    }
    pdf.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patches::digest;

    #[test]
    fn preserves_python_fixture_bytes() -> Result<()> {
        let work = tempfile::tempdir()?;
        let path = work.path().join("fixture.pdf");
        image_pdf(&path, &[0])?;
        assert_eq!(
            digest(&path)?,
            "31e54b1432521eab7bad0e8244c06057f178e716b215bd867f7900893e3a73e7"
        );
        reply_pdf(&path)?;
        assert_eq!(
            digest(&path)?,
            "cb220540791f027ceec6aacefd9455b636fb63534c4417aedbeeed9662a5d8d2"
        );
        Ok(())
    }
}
