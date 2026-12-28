use super::{Float, InlineObject, Session, Value, objects, p, sel_result};
use crate::{
    CmdError, CmdResult,
    cmd::canvas,
    cmd::objects::{edit_obj, selected_marker},
    qr_code::Code,
};
use document::Pos;
use std::sync::Arc;

const SELECT_QR: &str = "Select a QR code to edit its text.";

fn target(session: &Session) -> Option<(Pos, &str, &str)> {
    if !session.also_selected.is_empty() {
        return None;
    }
    let (position, item) = canvas::selected_member(session)
        .map(|(pos, _, item)| (pos, item))
        .or_else(|| selected_marker(session).map(|(pos, item)| (pos.clone(), item)))?;
    let InlineObject::Image { media, float, ole: None, .. } = item else { return None };
    Some((position, float.qr_text.as_deref()?.as_str(), media))
}

pub fn selected_qr_text(session: &Session) -> Option<&str> {
    target(session).map(|(_, text, _)| text)
}

pub(super) fn edit_disabled(session: &Session) -> Option<&'static str> {
    selected_qr_text(session).is_none().then_some(SELECT_QR)
}

fn png(text: &str) -> Result<Vec<u8>, CmdError> {
    Code::new(text).map_err(|message| CmdError::Params(message.into()))?.png().map_err(|error| CmdError::Failed(error.to_string()))
}

pub(super) fn insert(session: &mut Session, args: &Value) -> CmdResult {
    let text = p::req_str(args, "text")?;
    let data = png(text)?;
    let width = p::f32(args, "width").unwrap_or(108.);
    let float = Float { qr_text: Some(Arc::new(text.to_owned())), ..Default::default() };
    objects::embed(session, data, Some(width), "QR code", float)
}

pub(super) fn edit(session: &mut Session, args: &Value) -> CmdResult {
    let (position, old_text, old_media) = target(session).ok_or_else(|| CmdError::Disabled(SELECT_QR.into()))?;
    let text = p::req_str(args, "text")?;
    if old_text == text {
        return sel_result(session);
    }
    let data = png(text)?;
    let old_media = old_media.to_owned();
    let replacement = session.doc.add_generated_media(data, "png");
    let text = Arc::new(text.to_owned());
    edit_obj(session, &position, |item| {
        if let InlineObject::Image { media, float, .. } = item {
            media.clone_from(&replacement);
            float.qr_text = Some(text.clone());
        }
    })?;
    session.doc.discard_unused_generated_media(&old_media);
    sel_result(session)
}
