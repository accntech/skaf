use super::*;
use skaf_docs_model::graphic::{Embedded, EmbeddedRef, GraphicItem, GraphicKind};

impl Context<'_, '_> {
    fn ink_path(&self, el: &El) -> Option<String> {
        let edge = self.rels.by_id(el.attr("r:id")?)?;
        if edge.external || edge.kind() != "customXml" {
            return None;
        }
        let path = self.pkg.canonical(&edge.target)?;
        self.cache.ink_files.contains(&path).then_some(path)
    }
    pub(super) fn preview_id(&mut self, fallback: &El) -> Option<String> {
        let rid = fallback.find("v:imagedata").and_then(|e| e.attr("r:id")).or_else(|| fallback.find("a:blip")?.attr("r:embed"))?;
        let edge = self.rels.by_id(rid)?;
        if edge.external || edge.kind() != "image" {
            return None;
        }
        self.cache.load_image(self.pkg, &edge.target, self.doc)
    }

    pub(in crate::input::parts) fn ink_story(&mut self, el: &El) -> Option<Vec<InlineObject>> {
        if el.name == "w:contentPart" {
            return Some(self.ink_payload(el, Some((144., 72.)), Float::default(), 0, None)?.into_iter().map(|(_, o)| o).collect());
        }
        let choice = el.child("mc:Choice")?;
        let alternate = el.child("mc:Fallback");
        let part = choice.find("w14:contentPart")?;
        if choice.attr("Requires") != Some("wpi") || self.ink_path(part).is_none() {
            return self.cache.objects(alternate?.child("w:pict")?, self.pkg, self.rels, self.doc);
        }
        let mut object = self.frame(choice.child("w:drawing")?)?;
        if let Some(InlineObject::Graphic { graphic, w, h, .. }) = &mut object
            && let Some(key) = alternate.and_then(|alt| self.preview_id(alt))
        {
            Arc::make_mut(graphic).items = vec![GraphicItem::Image { rect: [0., 0., *w, *h], media: key }];
        }
        Some(object.into_iter().collect())
    }

    pub(super) fn ink_group(&mut self, el: &El, depth: usize) -> Option<Option<Positioned>> {
        let chosen = el.child("mc:Choice")?;
        let part = chosen.child("w14:contentPart")?;
        let fallback = el.child("mc:Fallback");
        if chosen.attr("Requires") != Some("wpi") || self.ink_path(part).is_none() {
            return match fallback.and_then(|alt| alt.child("pic:pic")) {
                Some(picture) => self.picture(picture, None, Float::default()),
                None => Some(None),
            };
        }
        let media = fallback.and_then(|alt| self.preview_id(alt));
        self.ink_payload(part, None, Float::default(), depth, media)
    }

    pub(super) fn ink_payload(
        &mut self,
        el: &El,
        outer: Option<Pair>,
        mut float: Float,
        depth: usize,
        media: Option<String>,
    ) -> Option<Option<Positioned>> {
        let Some(path) = self.ink_path(el) else { return Some(None) };
        let key = format!("{}{path}", crate::ink::PREFIX);
        if !crate::ink::key(&key) {
            return None;
        }
        if !self.doc.passthrough.contains_key(&key) {
            let data = self.pkg.read_limited(&path, 8 << 20).ok()??;
            self.doc.passthrough.insert(key.clone(), Arc::new(data));
        }
        let data = self.doc.passthrough.get(&key)?;
        let tr = super::super::formatting::optional(el.child("w14:xfrm"), Transform::read)?.unwrap_or_default();
        let (w, h) = outer.or(tr.size)?;
        tr.apply(&mut float);
        let markup = el.to_xml();
        if markup.len() > 1 << 20 {
            return Some(None);
        }
        self.cache.ink_work = self.cache.ink_work.checked_add(data.len() + markup.len())?;
        if self.cache.ink_work > 32 << 20 {
            return None;
        }
        let image = media.map(|media| GraphicItem::Image { rect: [0., 0., w, h], media });
        let items = image.or_else(|| crate::ink::preview(data, w, h)).into_iter().collect();
        let source =
            Embedded::new(markup, vec![EmbeddedRef::new(el.attr("r:id")?.into(), if depth == 0 { "drawing" } else { "member" }.into(), key, false)]);
        let graphic = Arc::new(Graphic { kind: GraphicKind::Ink, source: Some(Arc::new(source)), w, h, items, ..Default::default() });
        Some(Some((tr.at, InlineObject::Graphic { w, h, float, alt: String::new(), graphic })))
    }
}
