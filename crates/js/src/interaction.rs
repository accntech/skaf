//! Bounded synchronous script prompts. The worker waits; the UI never evaluates script text.
use crate::host::{arg, error, s, text_with_budget};
use crate::{Context, JsArray, JsResult, JsValue, Outcome, js_string};
use std::cell::RefCell;
use std::sync::mpsc::{self, Sender};
#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    pub name: String,
    pub value: String,
    pub enabled: bool,
    pub marked: bool,
    pub children: Vec<MenuItem>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Prompt {
    Menu(Vec<MenuItem>),
    Text { title: String, question: String, default: String, password: bool, label: String },
    Alert(crate::Message),
}
pub enum InteractiveEvent {
    Prompt(Prompt, Sender<Option<String>>),
    Complete(Outcome),
}
/// Most prompts one script invocation (an AcroForm script, an XFA event) shows the user.
pub const MAX_PROMPTS: usize = 32;
type PromptRoute = std::rc::Rc<dyn Fn(Prompt, Sender<Option<String>>) -> bool>;
struct PromptHost {
    deliver: PromptRoute,
    remaining: usize,
}
thread_local! { static HOST:RefCell<Option<PromptHost>>=const {RefCell::new(None)}; }

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn route_prompts(deliver: impl Fn(Prompt, Sender<Option<String>>) -> bool + 'static) {
    HOST.with(|slot| slot.replace(Some(PromptHost { deliver: std::rc::Rc::new(deliver), remaining: MAX_PROMPTS })));
}
/// Tell alert/menu helpers whether this worker has an interactive or deterministic reply channel.
pub(crate) fn has_host() -> bool {
    HOST.with(|h| h.borrow().is_some())
}
#[cfg(not(target_arch = "wasm32"))]
/// Install or clear the worker-local prompt channel and reset the per-invocation prompt budget.
pub(crate) fn set_host(host: Option<Sender<InteractiveEvent>>) {
    if let Some(tx) = host {
        route_prompts(move |prompt, give| tx.send(InteractiveEvent::Prompt(prompt, give)).is_ok());
    } else {
        HOST.with(|slot| slot.take());
    }
}
/// Whether the invocation may still ask: it has a prompt channel and has asked fewer than
/// [`MAX_PROMPTS`] questions.
pub(crate) fn can_ask() -> bool {
    HOST.with(|h| h.borrow().as_ref().is_some_and(|host| host.remaining > 0))
}
/// Charge one prompt to the invocation's budget: the channel to send it on, if the worker has one.
fn reserve() -> JsResult<Option<PromptRoute>> {
    HOST.with(|h| {
        let mut h = h.borrow_mut();
        let Some(host) = h.as_mut() else {
            return Ok(None);
        };
        host.remaining = host.remaining.checked_sub(1).ok_or_else(|| error("too many interactive prompts"))?;
        Ok(Some(host.deliver.clone()))
    })
}
/// Send a bounded prompt and await its reply, treating disconnect/timeout as cancellation.
pub(crate) fn ask(prompt: Prompt) -> JsResult<Option<String>> {
    let Some(sender) = reserve()? else { return Ok(None) };
    let (tx, rx) = mpsc::channel();
    if !sender(prompt, tx) {
        return Err(error("interactive host closed"));
    }
    let answer = rx.recv_timeout(std::time::Duration::from_secs(300)).ok().flatten();
    if answer.as_ref().is_some_and(|s| s.len() > 4096) {
        return Err(error("interactive response exceeds its limit"));
    }
    Ok(answer)
}
/// Reject prompt text before copying beyond the public per-property byte limit.
fn menu_text(value: &JsValue, ctx: &mut Context) -> JsResult<String> {
    text_with_budget(value, ctx, 4096, "popup menu text exceeds its limit")
}
fn response_text(value: &JsValue, ctx: &mut Context) -> JsResult<String> {
    text_with_budget(value, ctx, 4096, "response dialog text exceeds its limit")
}
/// Parse one menu subtree with shared entry/depth/string budgets before exposing it to a host.
fn read_menu(value: &JsValue, ctx: &mut Context, depth: usize, remaining: &mut usize) -> JsResult<MenuItem> {
    *remaining = remaining.checked_sub(1).filter(|_| depth <= 16).ok_or_else(|| error("popup menu exceeds its size or depth limit"))?;
    let object = value.as_object().ok_or_else(|| error("popup menu item must be an object"))?;
    let name = menu_text(&object.get(js_string!("cName"), ctx)?, ctx)?;
    let result = object.get(js_string!("cReturn"), ctx)?;
    let value = if result.is_undefined() { name.clone() } else { menu_text(&result, ctx)? };
    let flag = object.get(js_string!("bEnabled"), ctx)?;
    let enabled = flag.is_undefined() || flag.to_boolean();
    let marked = object.get(js_string!("bMarked"), ctx)?.to_boolean();
    let submenu = object.get(js_string!("oSubMenu"), ctx)?;
    let children = match submenu.as_object() {
        Some(items) if items.is_array() => {
            let items = JsArray::from_object(items.clone())?;
            let length = items.length(ctx)?;
            if length > *remaining as u64 {
                return Err(error("popup menu has too many entries"));
            }
            (0..length)
                .map(|i| {
                    let element = items.get(i, ctx)?;
                    read_menu(&element, ctx, depth + 1, remaining)
                })
                .collect::<JsResult<_>>()?
        }
        Some(_) => vec![read_menu(&submenu, ctx, depth + 1, remaining)?],
        None if submenu.is_null() || submenu.is_undefined() => Vec::new(),
        None => return Err(error("invalid popup submenu")),
    };
    Ok(MenuItem { name, value, enabled, marked, children })
}

/// Move the menu to its recipient and retain just the acceptable return strings.
pub(crate) fn popup_menu(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if args.is_empty() {
        reserve()?;
        return Ok(JsValue::null());
    }
    let mut remaining = 1024;
    let items: Vec<_> = args.iter().map(|arg| read_menu(arg, ctx, 0, &mut remaining)).collect::<JsResult<_>>()?;
    let mut choices = std::collections::HashSet::new();
    let mut pending: Vec<_> = items.iter().collect();
    while let Some(item) = pending.pop() {
        if item.enabled && item.name != "-" {
            if item.children.is_empty() {
                choices.insert(item.value.clone());
            } else {
                pending.extend(&item.children);
            }
        }
    }
    let Some(answer) = ask(Prompt::Menu(items))? else { return Ok(JsValue::null()) };
    choices.contains(&answer).then(|| s(&answer)).ok_or_else(|| error("invalid popup menu selection"))
}

/// Read and coerce one parameter at a time to preserve host getter order.
pub(crate) fn response(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let first = arg(args, 0);
    let read = |index, key: &str, ctx: &mut Context| match first.as_object() {
        Some(obj) => obj.get(boa_engine::JsString::from(key), ctx),
        None => Ok(arg(args, index)),
    };
    let field = |index, key, ctx: &mut Context| response_text(&read(index, key, ctx)?, ctx);
    let prompt = Prompt::Text {
        question: field(0, "cQuestion", ctx)?,
        title: field(1, "cTitle", ctx)?,
        default: field(2, "cDefault", ctx)?,
        password: read(3, "bPassword", ctx)?.to_boolean(),
        label: field(4, "cLabel", ctx)?,
    };
    Ok(ask(prompt)?.as_deref().map_or_else(JsValue::null, s))
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    /// Reject an oversized question before evaluating or copying any later property.
    #[test]
    fn response_refuses_text_before_reading_later_properties() {
        let mut ctx = Context::default();
        let input = ctx.eval(crate::Source::from_bytes("({cQuestion:'x'.repeat(4097),get cTitle(){throw Error('later property read');}})")).unwrap();
        let error = response(&JsValue::undefined(), &[input], &mut ctx).unwrap_err().to_string();
        assert!(error.contains("response dialog text exceeds its limit"), "{error}");
        assert!(!error.contains("later property"));
    }
    /// Menu labels must fail before an oversized return value's getter is invoked.
    #[test]
    fn menu_refuses_name_before_reading_return_value() {
        let mut ctx = Context::default();
        let input = ctx.eval(crate::Source::from_bytes("({cName:'x'.repeat(4097),get cReturn(){throw Error('later property read');}})")).unwrap();
        let mut remaining = 1024;
        let error = read_menu(&input, &mut ctx, 0, &mut remaining).unwrap_err().to_string();
        assert!(error.contains("popup menu text exceeds its limit"), "{error}");
        assert!(!error.contains("later property"));
    }
}

#[cfg(test)]
mod text_boundary_tests {
    use super::*;
    #[test]
    fn prompt_conversions_preserve_exact_unicode_and_user_exceptions() {
        let mut ctx = Context::default();
        for (unit, count) in [("a", 4096), ("é", 2048), ("😀", 1024)] {
            let text = unit.repeat(count);
            let value = s(&text);
            assert_eq!(menu_text(&value, &mut ctx).unwrap(), text);
            assert_eq!(response_text(&value, &mut ctx).unwrap(), text);
            assert!(menu_text(&s(&(text.clone() + "x")), &mut ctx).is_err());
            assert!(response_text(&s(&(text + "x")), &mut ctx).is_err());
        }
        let surrogate = ctx.eval(crate::Source::from_bytes("'\\uD800'.repeat(682)+'xxxx'")).unwrap();
        assert_eq!(response_text(&surrogate, &mut ctx).unwrap().len(), 4096);
        let too_many = ctx.eval(crate::Source::from_bytes("'\\uD800'.repeat(683)")).unwrap();
        assert!(response_text(&too_many, &mut ctx).is_err());
        let throwing = ctx.eval(crate::Source::from_bytes("({toString(){throw Error('original conversion failure');}})")).unwrap();
        assert!(response_text(&throwing, &mut ctx).unwrap_err().to_string().contains("original conversion failure"));
        assert_eq!(response_text(&JsValue::null(), &mut ctx).unwrap(), "");
    }
    #[test]
    fn all_prompt_text_properties_and_positional_arguments_are_bounded() {
        let mut ctx = Context::default();
        for key in ["cQuestion", "cTitle", "cDefault", "cLabel"] {
            let script = format!("({{{key}:'x'.repeat(4097)}})");
            let input = ctx.eval(crate::Source::from_bytes(script.as_bytes())).unwrap();
            assert!(response(&JsValue::undefined(), &[input], &mut ctx).unwrap_err().to_string().contains("response dialog text exceeds its limit"));
        }
        for index in [0, 1, 2, 4] {
            let mut args = vec![JsValue::undefined(); 5];
            args[index] = s(&"x".repeat(4097));
            assert!(response(&JsValue::undefined(), &args, &mut ctx).is_err());
        }
        let input = ctx.eval(crate::Source::from_bytes("({cName:'ok',cReturn:'x'.repeat(4097)})")).unwrap();
        assert!(read_menu(&input, &mut ctx, 0, &mut 1024).is_err());
        // Four independently valid text properties remain supported; no new shared 4096-byte cap.
        let input = ctx
            .eval(crate::Source::from_bytes(
                "({cQuestion:'x'.repeat(4096),cTitle:'x'.repeat(4096),cDefault:'x'.repeat(4096),cLabel:'x'.repeat(4096)})",
            ))
            .unwrap();
        assert!(response(&JsValue::undefined(), &[input], &mut ctx).unwrap().is_null());
    }
}
