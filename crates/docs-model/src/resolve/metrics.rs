use super::{ResolvedChar, VertAlign};

impl ResolvedChar {
    pub fn complex(&self) -> Self {
        let mut output = self.clone();
        output.font.clone_from(&self.font_cs);
        output.size = self.size_cs;
        output.bold = self.bold_cs;
        output.italic = self.italic_cs;
        output
    }

    pub fn kerned(&self) -> bool {
        0. < self.kern && self.kern <= self.size
    }

    pub fn uses_complex(&self, character: char) -> bool {
        if self.rtl || self.cs {
            return true;
        }
        !self.cs_off && crate::bidi::is_complex_script(character)
    }

    pub fn draw_size(&self) -> f32 {
        if let VertAlign::Baseline = self.vert_align {
            return self.size;
        }
        (self.size * 0.65 * 2.).round() / 2.
    }

    pub fn baseline_shift(&self) -> f32 {
        self.position
            + match self.vert_align {
                VertAlign::Superscript => self.size * 0.33,
                VertAlign::Subscript => self.size * -0.14,
                VertAlign::Baseline => 0.,
            }
    }
}
