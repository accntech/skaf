use super::ast::{Expr, Stmt};
use super::value::{Val, is_numeric_text, num_text};
use super::{
    CALLS_TOO_DEEP, Execution, Flow, Func, Interp, LIST_TOO_LONG, LOOPED_TOO_MUCH, MAX_LIST, Message, MessageButtons, MessageIcon, R, Rc, TOO_DEEP,
    XfaEffect, child_named, clip, instances, reset_names, resolve_som,
};

impl Interp<'_> {
    // ── expressions

    pub(super) fn eval(&mut self, e: &Expr) -> R<Val> {
        self.step()?;
        self.nested(|vm| vm.eval_inner(e))
    }

    fn nested<T>(&mut self, visit: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        if self.depth >= self.max_depth {
            return Err(TOO_DEEP.into());
        }
        self.depth += 1;
        let result = visit(self);
        self.depth -= 1;
        result
    }

    fn eval_inner(&mut self, e: &Expr) -> R<Val> {
        match e {
            Expr::Index(node, subscript) => self.index(node, subscript),
            Expr::Call(function, arguments) => self.call(function, arguments),
            Expr::Bin(..) => self.eval_chain(e),
            Expr::Member(base, property) => {
                let target = self.eval(base)?;
                self.member(target, property)
            }
            Expr::Descend(..) => Ok(super::access::node_selection(self.all_of(e)?.into_iter())),
            Expr::Neg(term) | Expr::Not(term) => {
                let raw = self.eval(term)?;
                Ok(match e {
                    Expr::Not(_) => Val::Num(f64::from(!self.truthy(&raw))),
                    _ if self.is_null(&raw) => Val::Null,
                    _ => Val::Num(-self.to_num(&raw)),
                })
            }
            Expr::Null => Ok(Val::Null),
            Expr::Num(number) => Ok(Val::Num(*number)),
            Expr::Str(text) => {
                self.charge((text.len() / 256) as u64)?;
                Ok(Val::Str(text.clone()))
            }
            Expr::Ident(symbol) => {
                let resolved = self.ident(symbol)?;
                self.charge(self.cost(&resolved))?;
                Ok(resolved)
            }
        }
    }

    fn eval_chain(&mut self, expression: &Expr) -> R<Val> {
        // A long left-associative chain consumes a bounded AST but must also
        // fit the worker's native stack. Only right branches need nested eval.
        let mut pending = Vec::new();
        let mut head = expression;
        while let Expr::Bin(operator, lhs, rhs) = head {
            pending.push((*operator, rhs.as_ref()));
            head = lhs;
        }
        let mut lhs = self.eval(head)?;
        while let Some((operator, rhs)) = pending.pop() {
            self.step()?;
            if matches!(operator, "&" | "|") {
                let left = self.truthy(&lhs);
                let truth = if left == (operator == "|") {
                    left
                } else {
                    let right = self.eval(rhs)?;
                    self.truthy(&right)
                };
                lhs = Val::Num(u8::from(truth).into());
            } else {
                let right = self.eval(rhs)?;
                self.charge(self.cost(&lhs).saturating_add(self.cost(&right)))?;
                lhs = self.binary(operator, lhs, right)?;
            }
        }
        Ok(lhs)
    }

    pub(super) fn binary(&self, op: &str, a: Val, b: Val) -> R<Val> {
        use std::cmp::Ordering::{Equal, Greater, Less};

        let lhs = self.deref(a);
        let rhs = self.deref(b);
        if matches!(op, "+" | "-" | "*" | "/") {
            if self.is_null(&lhs) && self.is_null(&rhs) {
                return Ok(Val::Null);
            }
            let left = self.to_num(&lhs);
            let right = self.to_num(&rhs);
            let value = match op {
                "+" => left + right,
                "-" => left - right,
                "*" => left * right,
                _ if right == 0.0 => return Err("division by zero".into()),
                _ => left / right,
            };
            return Ok(Val::Num(value));
        }

        let order = match (&lhs, &rhs) {
            (Val::Null, Val::Null) => Some(Equal),
            (_, Val::Null) | (Val::Null, _) => None,
            (Val::Str(l), Val::Str(r)) if !is_numeric_text(l) || !is_numeric_text(r) => Some(l.cmp(r)),
            (Val::Str(l), Val::Num(r)) if !is_numeric_text(l) => Some(l.cmp(&num_text(*r))),
            (Val::Num(l), Val::Str(r)) if !is_numeric_text(r) => Some(num_text(*l).cmp(r)),
            _ => self.to_num(&lhs).partial_cmp(&self.to_num(&rhs)),
        };
        let truth = match op {
            "==" => order == Some(Equal),
            "<>" => order != Some(Equal),
            "<" => order == Some(Less),
            "<=" => matches!(order, Some(Less | Equal)),
            ">" => order == Some(Greater),
            ">=" => matches!(order, Some(Greater | Equal)),
            _ => false,
        };
        Ok(Val::Num(u8::from(truth).into()))
    }

    // ── calls

    fn call(&mut self, callee: &Expr, args: &[Expr]) -> R<Val> {
        if let Expr::Member(base, name) = callee {
            let receiver = self.eval(base)?;
            return self.method(receiver, name, args);
        }
        let Expr::Ident(name) = callee else { return Err("not a function".into()) };
        let Some(function) = self.funcs.get(&name.to_ascii_lowercase()).cloned() else { return self.builtin(name, args) };
        let values = args
            .iter()
            .map(|arg| {
                let input = self.eval(arg)?;
                self.take(input)
            })
            .collect::<R<_>>()?;
        self.call_user(&function, values)
    }

    fn call_user(&mut self, f: &Func, vals: Vec<Val>) -> R<Val> {
        if self.scopes.len() > self.max_depth {
            return Err(CALLS_TOO_DEEP.into());
        }
        let arguments = vals.into_iter().chain(std::iter::repeat(Val::Null));
        let scope = f.params.iter().cloned().zip(arguments).collect();
        self.scopes.push(scope);
        let r = self.block(&f.body);
        self.scopes.pop();
        let (signal, last) = r?;
        if matches!(signal, Flow::Exit) && matches!(self.execution, Execution::Running) {
            self.execution = Execution::ExitRequested;
        }
        Ok(if let Flow::Return(result) = signal { result } else { last })
    }

    pub(super) fn arg(&mut self, args: &[Expr], i: usize) -> R<Val> {
        self.statement_value(args.get(i))
    }

    pub(super) fn arg_num(&mut self, args: &[Expr], i: usize) -> R<f64> {
        let v = self.arg(args, i)?;
        Ok(self.to_num(&v))
    }

    pub(super) fn arg_str(&mut self, args: &[Expr], i: usize) -> R<String> {
        let v = self.arg(args, i)?;
        Ok(self.to_str(&v))
    }

    /// Every value the arguments hold, lists flattened, nulls left out.
    pub(super) fn arg_values(&mut self, args: &[Expr]) -> R<Vec<Val>> {
        self.arg_values_keeping(args, false)
    }

    /// [`Self::arg_values`]; `objects` keeps form objects (fields, subforms) as themselves, so
    /// `Count(row[*])` counts rows rather than filled-in values.
    pub(super) fn arg_values_keeping(&mut self, args: &[Expr], objects: bool) -> R<Vec<Val>> {
        let mut values = Vec::new();
        for expression in args {
            let input = self.eval(expression)?;
            let value = if objects { input } else { self.take(input)? };
            let mut append = |item| {
                if !matches!(item, Val::Null) {
                    if values.len() >= MAX_LIST {
                        return Err(LIST_TOO_LONG.to_owned());
                    }
                    values.push(item);
                }
                Ok(())
            };
            if let Val::List(items) = value { items.into_iter().try_for_each(append)? } else { append(value)? }
        }
        Ok(values)
    }

    /// Call `method` on `base` (`$host`, a form object, an instance manager…) with `args`.
    fn method(&mut self, base: Val, method: &str, args: &[Expr]) -> R<Val> {
        let key = method.to_ascii_lowercase();
        let operation = key.as_str();
        if matches!(base, Val::Layout) {
            for (index, _) in args.iter().enumerate() {
                self.arg(args, index)?;
            }
        }
        let effect = match (&base, operation) {
            (Val::Host, "messagebox") => return self.message_dialog(args),
            (Val::Host, "resetdata") => XfaEffect::ResetData(reset_names(&self.arg_str(args, 0)?)),
            (Val::Host, "print") => XfaEffect::Print,
            (Val::Host, "beep") => XfaEffect::Beep,
            (Val::Host, "gotourl") => XfaEffect::LaunchUrl(self.arg_str(args, 0)?),
            (Val::Host, "setfocus") => {
                let mut target = String::new();
                if let Some(expression) = args.first() {
                    let raw = self.eval(expression)?;
                    let id = if let Some(id) = self.nodes_of(&raw).into_iter().next() {
                        Some(id)
                    } else {
                        target = self.to_str(&raw);
                        resolve_som(self.h, self.h.current, &target).into_iter().next()
                    };
                    if let Some(node) = id.and_then(|i| self.node(i)) {
                        target = node.som.to_string();
                    }
                }
                XfaEffect::SetFocus(target)
            }
            (Val::Layout, "page" | "abspage" | "sheet") => return Ok(Val::Num(self.h.doc.page as f64 + f64::from(operation == "page"))),
            (Val::Layout, "pagecount" | "abspagecount" | "sheetcount") => return Ok(Val::Num(self.h.doc.page_count as f64)),
            (Val::Layout, "relayout" | "relayoutpagearea") | (Val::Node(_) | Val::Xfa, "remerge") => XfaEffect::Relayout,
            (Val::Layout, _) => return Ok(Val::Num(0.0)),
            (Val::Xfa | Val::Node(_), "resolvenode" | "resolvenodes") => {
                let query = self.arg_str(args, 0)?;
                let root = if let Val::Node(index) = base { index } else { self.h.current };
                return Ok(self.set_val(resolve_som(self.h, root, &query), operation == "resolvenodes"));
            }
            (Val::Node(_) | Val::Xfa, "recalculate") => XfaEffect::Recalculate,
            (Val::Im(parent, name), "addinstance" | "insertinstance") => return Ok(self.h.add_instance(*parent, name).map_or(Val::Null, Val::Node)),
            (Val::Im(parent, name), "removeinstance" | "setinstances") => {
                let index = self.arg_num(args, 0)?;
                if index.is_finite() && index >= 0.0 {
                    if operation == "removeinstance" {
                        self.h.remove_instance(*parent, name, index as usize);
                    } else {
                        self.h.set_instances(*parent, name, index as usize);
                    }
                }
                return Ok(Val::Null);
            }
            (Val::Null, _) => return Err(format!("no object to call {method} on")),
            (Val::Num(_) | Val::Str(_), _) => return Err(format!("{} has no method {method}", self.to_str(&base))),
            _ => return Ok(Val::Null),
        };
        self.h.push(effect);
        Ok(Val::Null)
    }

    fn message_dialog(&mut self, args: &[Expr]) -> R<Val> {
        let text = self.arg_str(args, 0)?;
        let title = self.arg_str(args, 1)?;
        let title = (!title.is_empty()).then_some(title);
        let icon = MessageIcon::from_code(Some(self.arg_num(args, 2)?));
        let buttons = MessageButtons::from_code(Some(self.arg_num(args, 3)?));
        #[cfg(not(target_arch = "wasm32"))]
        let asked = std::time::Instant::now();
        let answer = self.h.message_box(Message { text, title, icon, buttons })?;
        #[cfg(not(target_arch = "wasm32"))]
        if crate::interaction::has_host() {
            self.deadline = self.deadline.take().and_then(|mut deadline| {
                deadline.at = deadline.at.checked_add(asked.elapsed())?;
                Some(deadline)
            });
        }
        Ok(Val::Num(answer.into()))
    }

    fn set_val(&self, found: Vec<usize>, many: bool) -> Val {
        match (many, found.as_slice()) {
            (false, []) => Val::Null,
            (false, [single]) => Val::Node(*single),
            _ => Val::List(found.into_iter().map(Val::Node).collect()),
        }
    }

    // ── assignment

    fn assign(&mut self, target: &Expr, v: Val) -> R<()> {
        let value = self.deref(v);
        let (receiver, property) = match target {
            Expr::Ident(name) => {
                if let Some(slot) = self.scopes.iter_mut().rev().find_map(|s| s.get_mut(name)) {
                    *slot = value;
                    return Ok(());
                }
                (self.ident(name)?, "rawValue")
            }
            Expr::Member(base, property) => (self.eval(base)?, property.as_str()),
            Expr::Index(..) | Expr::Descend(..) => (self.eval(target)?, "rawValue"),
            _ => return Err("cannot assign to that".into()),
        };
        self.assign_to(receiver, property, &value)
    }

    fn assign_to(&mut self, target: Val, property: &str, value: &Val) -> R<()> {
        match target {
            Val::List(items) => {
                for item in items {
                    self.charge(self.cost(value))?;
                    self.assign_to(item, property, value)?;
                }
            }
            Val::Im(parent, name) if property.eq_ignore_ascii_case("count") => {
                let count = self.to_num(value);
                if count.is_finite() && count >= 0.0 {
                    self.h.set_instances(parent, &name, count as usize);
                }
            }
            Val::Node(id) => {
                let Some(node) = self.node(id) else { return Ok(()) };
                match property {
                    "value" | "formattedValue" | "rawValue" => {
                        let text = self.to_str(value);
                        if !self.h.set_value(id, text) {
                            let name = self.node(id).map_or("", |node| &*node.som);
                            return Err(format!("{} is not a field", if name.is_empty() { "the form" } else { name }));
                        }
                    }
                    "presence" | "access" => {
                        let text = self.to_str(value);
                        let effect = match (property, text.as_str()) {
                            ("presence", "visible" | "invisible" | "hidden" | "inactive") => {
                                XfaEffect::SetPresence { som: node.som.to_string(), presence: text }
                            }
                            ("access", "open" | "readOnly" | "protected" | "nonInteractive") => {
                                XfaEffect::SetAccess { som: node.som.to_string(), access: text }
                            }
                            _ => return Ok(()),
                        };
                        self.h.set_state(id, effect);
                    }
                    name if name.starts_with('_') => {
                        let child = &name[1..];
                        if child_named(self.h, id, child).is_some() {
                            self.assign_to(Val::Im(id, child.into()), "count", value)?;
                        }
                    }
                    name => {
                        let children = instances(self.h, id, name);
                        if children.is_empty() {
                            return Err(format!("{} has no {name} to assign to", node.som));
                        }
                        for child in children {
                            self.charge(self.cost(value))?;
                            self.assign_to(Val::Node(child), "rawValue", value)?;
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    // ── statements

    /// Run a block; returns how it ended and the value of its last expression statement.
    pub(super) fn block(&mut self, body: &[Stmt]) -> R<(Flow, Val)> {
        self.nested(|vm| vm.block_inner(body))
    }

    fn block_inner(&mut self, body: &[Stmt]) -> R<(Flow, Val)> {
        let mut last = Val::Null;
        for statement in body {
            self.step()?;
            let (flow, value) = self.exec(statement)?;
            if !matches!(flow, Flow::Next) {
                return Ok((flow, last));
            }
            if let Some(value) = value {
                last = value;
            }
            if matches!(self.execution, Execution::ExitRequested) {
                return Ok((Flow::Exit, last));
            }
        }
        Ok((Flow::Next, last))
    }

    fn statement_value(&mut self, expression: Option<&Expr>) -> R<Val> {
        expression.map_or(Ok(Val::Null), |e| {
            let raw = self.eval(e)?;
            self.take(raw)
        })
    }

    fn exec(&mut self, s: &Stmt) -> R<(Flow, Option<Val>)> {
        match s {
            Stmt::Var(name, initializer) => {
                let value = self.statement_value(initializer.as_ref())?;
                self.declare(name, value.clone());
                Ok((Flow::Next, Some(value)))
            }
            Stmt::Assign(_, expression) | Stmt::Expr(expression) => {
                let value = self.statement_value(Some(expression))?;
                if let Stmt::Assign(target, _) = s {
                    self.assign(target, value.clone())?;
                }
                Ok((Flow::Next, Some(value)))
            }
            Stmt::If(arms, otherwise) => {
                let mut branch = otherwise.as_ref();
                for (test, body) in arms {
                    let value = self.eval(test)?;
                    if self.truthy(&value) {
                        branch = Some(body);
                        break;
                    }
                }
                match branch {
                    Some(body) => self.block(body).map(|(flow, value)| (flow, Some(value))),
                    None => Ok((Flow::Next, None)),
                }
            }
            Stmt::While(condition, body) => self.run_loop(
                body,
                |vm| {
                    let result = vm.eval(condition)?;
                    Ok(vm.truthy(&result).then_some(Val::Null))
                },
                None,
            ),
            Stmt::For { var, from, to, up, step, body } => {
                let number = |vm: &mut Self, e: &Expr| -> R<f64> {
                    let value = vm.eval(e)?;
                    Ok(vm.to_num(&value))
                };
                let mut value = number(self, from)?;
                let end = number(self, to)?;
                let magnitude = step.as_ref().map(|e| number(self, e)).transpose()?.unwrap_or(1.0).abs();
                if !value.is_finite() || !end.is_finite() || magnitude.is_nan() || magnitude == 0.0 {
                    return Err("bad for loop bounds".into());
                }
                self.declare(var, Val::Num(value));
                let delta = if *up { magnitude } else { -magnitude };
                self.run_loop(
                    body,
                    |_| {
                        if (*up && value > end) || (!up && value < end) {
                            return Ok(None);
                        }
                        let current = value;
                        value += delta;
                        Ok(Some(Val::Num(current)))
                    },
                    Some(var),
                )
            }
            Stmt::Foreach { var, list, body } => {
                let mut items = self.arg_values_keeping(list, true)?.into_iter();
                self.declare(var, Val::Null);
                self.run_loop(body, |_| Ok(items.next()), Some(var))
            }
            Stmt::Func { name, f } => {
                self.funcs.insert(name.to_ascii_lowercase(), Rc::clone(f));
                Ok((Flow::Next, None))
            }
            Stmt::Return(e) => Ok((Flow::Return(self.statement_value(e.as_ref())?), None)),
            Stmt::Break => Ok((Flow::Break, None)),
            Stmt::Continue => Ok((Flow::Continue, None)),
            Stmt::Exit => Ok((Flow::Exit, None)),
            Stmt::Throw(e) => {
                let v = self.eval(e)?;
                self.charge(self.cost(&v))?;
                // The thrown value becomes the error message the caller keeps: cut it as
                // messages are.
                Err(clip(self.to_str(&v)))
            }
        }
    }

    fn run_loop(&mut self, body: &[Stmt], mut next: impl FnMut(&mut Self) -> R<Option<Val>>, variable: Option<&str>) -> R<(Flow, Option<Val>)> {
        while let Some(value) = next(self)? {
            self.iterate()?;
            if let Some(name) = variable {
                self.set_var(name, value);
            }
            match self.block(body)?.0 {
                Flow::Break => break,
                done @ (Flow::Return(_) | Flow::Exit) => return Ok((done, None)),
                _ => {}
            }
        }
        Ok((Flow::Next, None))
    }

    fn iterate(&mut self) -> R<()> {
        if self.loops_left == 0 {
            return Err(LOOPED_TOO_MUCH.into());
        }
        self.loops_left -= 1;
        Ok(())
    }
}
