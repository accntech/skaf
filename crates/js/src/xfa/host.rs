use super::model::{
    MAX_ALERTS, MAX_CONSOLE, MAX_DEPTH, MAX_EFFECTS, MAX_NODES, MAX_PAYLOAD, MAX_VALUE, XfaDoc, XfaEffect, XfaKind, XfaNode, clip, clip_value,
    effect_key, payload,
};
use std::sync::Arc;

use super::{Context, HashMap, JsResult, Message, RefCell, error};

/// One node of the flattened form, shared by the JavaScript and FormCalc engines. Its text is
/// shared (`Arc<str>`), so the copy each script starts from costs little: the scripts of one
/// event start from the same flattened form until it changes (see [`XHost::new`]).
#[derive(Clone)]
pub(crate) struct HNode {
    pub(crate) name: Arc<str>,
    pub(crate) som: Arc<str>,
    pub(crate) kind: XfaKind,
    pub(crate) value: String,
    pub(crate) numeric: bool,
    pub(crate) presence: Arc<str>,
    pub(crate) access: Arc<str>,
    pub(crate) repeatable: bool,
    pub(crate) occur_min: usize,
    pub(crate) occur_max: Option<usize>,
    pub(crate) index: usize,
    pub(crate) parent: Option<usize>,
    pub(crate) children: Arc<[usize]>,
    /// Removed by `removeInstance`: skipped everywhere.
    pub(crate) gone: bool,
    /// See [`XfaNode::formatted`]; dropped when a script sets the value, which it no longer shows.
    pub(crate) formatted: Option<Arc<str>>,
    /// See [`XfaNode::props`]; instances a script adds share their first instance's.
    pub(crate) props: std::sync::Arc<super::XfaProps>,
    /// A choice list's entries as a script's list methods leave them, one list per `<items>`;
    /// `None` while they are as the template lists them. The hook for Baya PDF's choice-list
    /// methods (`addItem`, `clearItems`; the Series 1 work, not on main yet), which will set it so
    /// that the `items` property reads (see [`super::props::list_entries`]) agree with them.
    /// Nothing sets it yet, so reads follow the template.
    pub(crate) items: Option<Vec<super::props::ItemList>>,
}

/// Read-only scripts share the flattened snapshot. A script that changes a node
/// obtains its private copy on its first write.
#[derive(Clone)]
pub(crate) struct NodeStore(Arc<Vec<HNode>>);

impl std::ops::Deref for NodeStore {
    type Target = Vec<HNode>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for NodeStore {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}

thread_local! {
    /// The form the last script on this thread started from, flattened: the next script of the
    /// event starts from a copy of it while the engine sends the same form.
    static BASE: std::cell::RefCell<Option<(Arc<XfaNode>, NodeStore)>> = const { std::cell::RefCell::new(None) };
}

/// Let go of the form the scripts on this thread started from.
#[cfg(target_arch = "wasm32")]
pub(crate) fn forget_base() {
    BASE.with(|b| b.borrow_mut().take());
}

/// `root` flattened under a synthetic `form` node (index 0).
fn flattened(root: &XfaNode) -> NodeStore {
    let mut nodes = vec![HNode {
        name: "form".into(),
        som: "".into(),
        kind: XfaKind::Form,
        value: String::new(),
        numeric: false,
        presence: "visible".into(),
        access: "open".into(),
        repeatable: false,
        occur_min: 0,
        occur_max: None,
        index: 0,
        parent: None,
        children: Arc::from([]),
        gone: false,
        formatted: None,
        props: Arc::default(),
        items: None,
    }];
    struct Frame<'a> {
        parent: usize,
        remaining: std::slice::Iter<'a, XfaNode>,
        children: Vec<usize>,
    }
    let mut path = vec![Frame { parent: 0, remaining: std::slice::from_ref(root).iter(), children: Vec::new() }];
    while let Some(frame) = path.last_mut() {
        if nodes.len() < MAX_NODES
            && let Some(node) = frame.remaining.next()
        {
            let idx = nodes.len();
            nodes.push(host_node(node, frame.parent));
            frame.children.push(idx);
            if path.len() < MAX_DEPTH && !node.children.is_empty() {
                path.push(Frame { parent: idx, remaining: node.children.iter(), children: Vec::new() });
            }
        } else if let Some(completed) = path.pop() {
            nodes[completed.parent].children = completed.children.into();
        }
    }
    NodeStore(Arc::new(nodes))
}

/// The form as a script sees and changes it, with the effects it records.
pub(crate) struct XHost {
    pub(crate) nodes: NodeStore,
    pub(crate) effects: Vec<XfaEffect>,
    pub(crate) console: Vec<String>,
    pub(crate) doc: XfaDoc,
    pub(super) added: usize,
    /// Index of `this`.
    pub(crate) current: usize,
    /// Where the effect setting a property of an object is in `effects`, by (property, SOM):
    /// setting it again replaces that effect (the last value wins) unless something that
    /// depends on order (rows added or removed, a reset) came after it.
    set_at: [HashMap<String, usize>; 3],
    alerts: usize,
    dropped_effects: usize,
    clipped_values: usize,
    dropped_alerts: usize,
    dropped_console: usize,
    /// Bytes of text kept in effects, console lines and values written, against [`MAX_PAYLOAD`].
    kept: usize,
    dropped_bytes: usize,
    /// What the script wrote to property objects, by (node, property path): read back later in
    /// the run, applied nowhere yet. Charged against [`MAX_PAYLOAD`].
    pub(crate) prop_writes: super::props::PropWrites,
    /// Attributes written to a property past [`super::props::MAX_WRITTEN_ATTRS`], left out.
    pub(super) dropped_prop_writes: usize,
    /// Bytes of edges and corners copied when a script reached sides a border doesn't list,
    /// against [`super::props::MAX_COPIED`].
    pub(super) copied: usize,
    /// The answers to the script's message boxes ([`super::XfaEvent::answers`]).
    pub(crate) answers: Vec<Option<String>>,
    /// Message boxes shown so far ([`super::XfaOutcome::messages`]).
    pub(crate) messages: usize,
}

impl XHost {
    /// The host for a script on `root` (the template's root subform), with `this` at the node
    /// named by `target`. `xfa.form` is a synthetic root whose child is the root subform.
    /// With `reuse`, the flattened form is kept on this thread for the next script given the
    /// same `root` (the scripts of one event, [`crate::xfa_session`]).
    pub(crate) fn new(root: Arc<XfaNode>, reuse: bool, target: &str, doc: &XfaDoc) -> XHost {
        let nodes = if reuse {
            BASE.with(|cache| {
                let mut cache = cache.borrow_mut();
                if let Some((_, nodes)) = cache.as_ref().filter(|(cached, _)| Arc::ptr_eq(cached, &root)) {
                    return nodes.clone();
                }
                let flat = flattened(&root);
                *cache = Some((root, flat.clone()));
                flat
            })
        } else {
            flattened(&root)
        };
        let current = nodes.iter().position(|n| n.kind != XfaKind::Form && n.som.as_ref() == target).unwrap_or(usize::from(nodes.len() > 1));
        XHost {
            nodes,
            effects: Vec::new(),
            console: Vec::new(),
            doc: doc.clone(),
            added: 0,
            current,
            set_at: Default::default(),
            alerts: 0,
            dropped_effects: 0,
            clipped_values: 0,
            dropped_alerts: 0,
            dropped_console: 0,
            kept: 0,
            dropped_bytes: 0,
            prop_writes: super::props::PropWrites::new(),
            dropped_prop_writes: 0,
            copied: 0,
            answers: Vec::new(),
            messages: 0,
        }
    }

    /// Show message box `m` and return the button picked: the next of the event's answers
    /// (headless runs); past them, the user's answer when the viewer can ask (an app's button
    /// click: the script waits on its thread, as an AcroForm script's `app.alert` does), or
    /// else the buttons' safe default. Past [`crate::interaction::MAX_PROMPTS`] questions nobody
    /// is asked and the safe default is given, as it is when the click's questions are spent
    /// across its script sessions: a form follows the same path either way. `Err`: an answer
    /// `m`'s buttons can't give.
    pub(crate) fn message_box(&mut self, m: Message) -> Result<u8, String> {
        // Clipped before the viewer is asked, as the effect is: the dialog shows no more than is kept.
        let m = Message { text: clip(m.text), title: m.title.map(clip), ..m };
        let at = self.messages;
        self.messages = self.messages.saturating_add(1);
        let live_answer;
        let answer = if let Some(stored) = self.answers.get(at) {
            Some(stored)
        } else if crate::interaction::can_ask() {
            live_answer = crate::interaction::ask(crate::interaction::Prompt::Alert(m.clone())).map_err(|e| e.to_string())?;
            Some(&live_answer)
        } else {
            None
        };
        let reply = match answer {
            None => m.buttons.safe_default(),
            Some(choice) => m.buttons.reply(choice.as_deref()).ok_or_else(|| {
                let given: String = choice.as_deref().unwrap_or("null").chars().take(32).collect();
                format!("the answer to the script's message box {} ({given}) is not one of its buttons ({})", self.messages, m.buttons.name())
            })?,
        };
        self.push(XfaEffect::MessageBox(m));
        Ok(reply)
    }

    /// Room for `bytes` more bytes of kept text: charged when there is, a drop counted when not.
    pub(super) fn room(&mut self, bytes: usize) -> bool {
        crate::host::charge_payload(&mut self.kept, &mut self.dropped_bytes, bytes)
    }

    pub(super) fn highlight(&mut self, enabled: bool) {
        if self.doc.highlight == enabled {
            return;
        }
        let change = XfaEffect::Highlight(enabled);
        if self.reserve(&change, 0) {
            self.doc.highlight = enabled;
            self.record(change);
        }
    }

    /// Record an effect: values, presence and access set again on the same object replace the
    /// earlier one; past [`MAX_EFFECTS`] (or [`MAX_ALERTS`] message boxes, or [`MAX_PAYLOAD`]
    /// bytes of text) effects are counted and dropped.
    pub(crate) fn push(&mut self, e: XfaEffect) {
        let e = self.clip_effect(e);
        if self.room(payload(&e)) {
            self.record(e);
        }
    }

    /// Room for `e`, which holds `bytes` of text, charged now: a change to the snapshot is made
    /// only when the effect that applies it will be kept, so a script never sees a change its
    /// effects leave out. An effect that replaces an earlier one needs no new slot. A drop is
    /// counted when there is no room.
    pub(super) fn reserve(&mut self, e: &XfaEffect, bytes: usize) -> bool {
        let replaces = effect_key(e).is_some_and(|(kind, key)| self.set_at[kind].contains_key(key));
        if !replaces && self.effects.len() >= MAX_EFFECTS {
            self.dropped_effects += 1;
            return false;
        }
        self.room(bytes)
    }

    /// Set the presence or access of node `i` to what `e` (a [`XfaEffect::SetPresence`] or
    /// [`XfaEffect::SetAccess`]) says, in the snapshot only when the effect is kept.
    pub(crate) fn set_state(&mut self, i: usize, e: XfaEffect) {
        if self.reserve(&e, payload(&e)) {
            if let Some(node) = self.nodes.get_mut(i) {
                let update = match &e {
                    XfaEffect::SetPresence { presence, .. } => Some((&mut node.presence, presence)),
                    XfaEffect::SetAccess { access, .. } => Some((&mut node.access, access)),
                    _ => None,
                };
                if let Some((slot, value)) = update {
                    *slot = value.as_str().into();
                }
            }
            self.record(e);
        }
    }

    /// `e` with its text cut to the lengths an effect keeps.
    fn clip_effect(&mut self, e: XfaEffect) -> XfaEffect {
        let mut effect = e;
        let trim = |s: &mut String| *s = clip(std::mem::take(s));
        match &mut effect {
            XfaEffect::LaunchUrl(s) | XfaEffect::SetFocus(s) => trim(s),
            XfaEffect::ResetData(names) => names.iter_mut().for_each(trim),
            XfaEffect::MessageBox(message) => {
                trim(&mut message.text);
                if let Some(title) = &mut message.title {
                    trim(title);
                }
            }
            XfaEffect::SetValue { value, .. } => {
                let (out, cut) = clip_value(std::mem::take(value));
                self.clipped_values += usize::from(cut);
                *value = out;
            }
            _ => {}
        }
        effect
    }

    /// Keep `e`, whose bytes are already charged, against the count limits.
    pub(super) fn record(&mut self, e: XfaEffect) {
        let key = effect_key(&e);
        if let Some((kind, name)) = key
            && let Some(index) = self.set_at[kind].get(name)
        {
            self.effects[*index] = e;
            return;
        }
        if matches!(e, XfaEffect::MessageBox(_)) {
            if self.alerts == MAX_ALERTS {
                self.dropped_alerts += 1;
                return;
            }
            self.alerts += 1;
        }
        if self.effects.len() >= MAX_EFFECTS {
            self.dropped_effects += 1;
            return;
        }
        if let Some((kind, name)) = key {
            self.set_at[kind].insert(name.to_owned(), self.effects.len());
        } else if matches!(e, XfaEffect::AddInstance { .. } | XfaEffect::RemoveInstance { .. } | XfaEffect::ResetData(_)) {
            for map in &mut self.set_at {
                if !map.is_empty() {
                    map.clear();
                }
            }
        }
        self.effects.push(e);
    }

    pub(crate) fn print(&mut self, line: String) {
        if self.console.len() < MAX_CONSOLE {
            if self.room(line.len()) {
                self.console.push(line);
            }
        } else {
            self.dropped_console = self.dropped_console.saturating_add(1);
        }
    }

    /// What the limits left out.
    pub(crate) fn notes(&self) -> Vec<String> {
        let reports = [
            (self.dropped_effects, MAX_EFFECTS, "made", "changes"),
            (self.dropped_alerts, MAX_ALERTS, "showed", "messages"),
            (self.dropped_console, MAX_CONSOLE, "printed", "console lines"),
        ];
        let mut notes: Vec<_> = reports
            .into_iter()
            .filter(|(count, ..)| *count > 0)
            .map(|(count, limit, verb, unit)| format!("the script {verb} more than {limit} {unit}; {count} more were left out"))
            .collect();
        let bytes = self.dropped_bytes;
        if bytes != 0 {
            notes.push(format!("the script's changes and output passed {} MiB of text; {bytes} more were left out", MAX_PAYLOAD >> 20));
        }
        let values = self.clipped_values;
        if values != 0 {
            notes.push(format!("the script set {values} value(s) longer than {MAX_VALUE} characters; they were cut"));
        }
        let attrs = self.dropped_prop_writes;
        if attrs != 0 {
            notes.push(format!(
                "the script wrote more than {} attributes to one property; {attrs} more were left out",
                super::props::MAX_WRITTEN_ATTRS
            ));
        }
        notes
    }

    /// Give node `i` the value `text` when it is a field or exclusion group (nothing else
    /// holds a value; writing one into a subform would put text where another viewer expects
    /// a data group). Returns whether it was.
    pub(crate) fn set_value(&mut self, i: usize, text: String) -> bool {
        let Some(node) = self.nodes.get(i).filter(|n| !n.gone && matches!(n.kind, XfaKind::Field | XfaKind::ExclGroup)) else { return false };
        let (value, truncated) = clip_value(text);
        self.clipped_values += usize::from(truncated);
        let bytes = node.som.len().saturating_add(value.len().saturating_mul(2));
        let change = XfaEffect::SetValue { som: node.som.to_string(), value };
        if self.reserve(&change, bytes) {
            if let XfaEffect::SetValue { value, .. } = &change {
                let node = &mut self.nodes[i];
                node.value.clone_from(value);
                node.formatted = None;
            }
            self.record(change);
        }
        true
    }
}

pub(super) type Shared = RefCell<XHost>;

/// The form host of the script running in `ctx`.
pub(super) fn host(ctx: &Context) -> JsResult<&Shared> {
    ctx.get_data::<Shared>().ok_or_else(|| error("the XFA script host is not set up"))
}

fn host_node(n: &XfaNode, parent: usize) -> HNode {
    HNode {
        name: n.name.as_str().into(),
        som: n.som.as_str().into(),
        kind: n.kind.unwrap_or(XfaKind::Subform),
        value: n.value.clone(),
        numeric: n.numeric,
        presence: if n.presence.is_empty() { "visible".into() } else { n.presence.as_str().into() },
        access: if n.access.is_empty() { "open".into() } else { n.access.as_str().into() },
        repeatable: n.repeatable,
        occur_min: n.occur_min,
        occur_max: n.occur_max,
        index: n.index,
        parent: Some(parent),
        children: Arc::from([]),
        gone: false,
        formatted: n.formatted.as_deref().map(Arc::from),
        props: Arc::clone(&n.props),
        items: None,
    }
}
