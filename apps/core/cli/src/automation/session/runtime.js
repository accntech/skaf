// This realm has no host functions. The only boundary is a pair of JSON strings.
(() => {
    const evaluate = eval, parse = JSON.parse, stringify = JSON.stringify;
    const tasks = new Map();
    let report, answers, now, fields, dirty, serial = 0;
    const schedule = (source, delay, mode) => {
        const interval = Math.max(1, Number(delay) || 1);
        const id = ++serial;
        if (tasks.size >= 256) throw Error("Too many timers");
        tasks.set(id, {source, interval, mode, due: now + interval});
        return {id};
    };
    const clear = handle => { tasks.delete(handle?.id); };
    const nextTimer = end => {
        let next;
        for (const [id, task] of tasks) {
            if (task.due < (next?.task.due ?? Infinity)) next = {id, task};
        }
        return next && next.task.due <= end ? next : undefined;
    };
    const fire = ({id, task}) => {
        now = task.due;
        switch (task.mode) {
            case "interval": task.due += task.interval; break;
            case "one-shot": tasks.delete(id); break;
        }
        report.ran++;
        try { typeof task.source === "function" ? task.source() : evaluate(String(task.source)); }
        catch (e) {report.errors.push(String(e));}
    };
    globalThis.console = {println(...args) { report.console.push(args.join(" ")); }};
    globalThis.app = {
        alert(message, icon = 0, buttons = 0, title = null) {
            if (message && typeof message === "object") {
                ({cMsg: message, nIcon: icon = 0, nType: buttons = 0, cTitle: title = null} = message);
            }
            report.alerts.push({message: String(message), title,
                icon: ["error", "warning", "question", "status"][icon] || "error",
                buttons: ["ok", "ok_cancel", "yes_no", "yes_no_cancel"][buttons] || "ok"});
            return Number(answers.shift() ?? [1, 2, 3, 2][buttons] ?? 1);
        },
        response() { return answers.shift() ?? null; },
        popUpMenu() { return answers.shift() ?? null; },
        launchURL(url) { report.requests.push({url: String(url)}); },
        setTimeOut: (s, d) => schedule(s, d, "one-shot"),
        setInterval: (s, d) => schedule(s, d, "interval"),
        clearTimeOut: clear,
        clearInterval: clear
    };
    globalThis.getField = name => fields.get(name) ?? null;
    const dispatch = raw => {
        const input = parse(raw);
        report = {alerts: [], console: [], errors: [], requests: [], document_errors: [],
                  error: null, result: null, ran: 0, stopped_early: false};
        answers = input.args.answers || [];
        now = input.start;
        dirty = Object.create(null);
        fields = new Map();
        for (const {name, value, read_only} of input.fields) {
            fields.set(name, {name, get value() {return name in dirty ? dirty[name] : value ?? "";},
                set value(v) {if (!read_only) dirty[name] = v;}});
        }
        globalThis.numPages = input.pages;
        globalThis.event = {target: fields.get(input.args.field) || globalThis, name: input.args.event || "Exec"};
        if (input.args.page) globalThis.pageNum = input.args.page - 1;
        for (const source of input.startup) {
            try { evaluate(source); } catch (e) {report.document_errors.push(String(e));}
        }
        for (const source of input.scripts) {
            try {
                const result = evaluate(source);
                report.result = result === undefined ? null : String(result ?? "");
            } catch (e) {
                report.errors.push(String(e));
                report.error = String(e);
            }
        }
        if (input.advance) {
            for (let next = nextTimer(input.end); next; next = nextTimer(input.end)) {
                if (report.ran >= 256) { report.stopped_early = true; break; }
                fire(next);
            }
        }
        report.next_timer_in_ms = tasks.size ? Math.max(0, Math.min(...Array.from(tasks.values(), t => t.due)) - input.end) : null;
        report.values = dirty;
        return stringify(report);
    };
    Object.defineProperty(globalThis, "dispatchPdfEvent", {value: dispatch});
})();
