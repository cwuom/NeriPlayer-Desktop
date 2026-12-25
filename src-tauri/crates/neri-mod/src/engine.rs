//! 在 QuickJS 上执行一个模组的代码。规则与 Android 的 `script_engine.cpp` 一致：
//! 每一轮有时间预算，内存有上限，超出以后这个引擎不再可信，由调用方关掉

use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rquickjs::function::Rest;
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::promise::PromiseState;
use rquickjs::{
    qjs, Context, Ctx, Error, Exception, Function, JsLifetime, Module, Persistent, Promise,
    Runtime, Value,
};
use serde::{Deserialize, Serialize};

use crate::heap::{Heap, HeapAllocator};
use crate::transforms;

const MAX_ERROR_BYTES: usize = 4096;
const MAX_TRACKED_REJECTIONS: usize = 64;
const BUDGET_EXCEEDED: &str = "script exceeded its time budget";
const OUT_OF_MEMORY: &str = "script ran out of memory";
const WAITING_MODULE: &str = "a file is still waiting for something at its top level. Move that await into a function, all files have to be loaded in one go";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Failure {
    /// 脚本自己抛出的错误，引擎还能接着用
    Script,
    Interrupted,
    OutOfMemory,
    /// 整个隔离进程没了，只会由主进程一侧给出
    Crashed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScriptError {
    pub failure: Failure,
    pub message: String,
}

impl ScriptError {
    fn script(message: impl Into<String>) -> Self {
        Self {
            failure: Failure::Script,
            message: message.into(),
        }
    }
}

/// 脚本里 `__neri_host` 的另一头。出错时的文字会成为脚本里那个 `Error` 的说明
pub(crate) trait ScriptHost {
    fn call(&self, method: &str, payload: Option<&str>) -> Result<Option<String>, String>;
}

type Rejection = (Persistent<Value<'static>>, Persistent<Value<'static>>);

struct State {
    host: Rc<dyn ScriptHost>,
    heap: Rc<Heap>,
    deadline: Cell<Instant>,
    cancelled: Arc<AtomicBool>,
    dispatcher: RefCell<Option<Persistent<Function<'static>>>>,
    rejections: RefCell<Vec<Rejection>>,
}

impl State {
    fn expired(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed) || Instant::now() >= self.deadline.get()
    }

    fn exceeded(&self) -> Option<ScriptError> {
        let (failure, message) = if self.expired() {
            (Failure::Interrupted, BUDGET_EXCEEDED)
        } else if self.heap.exhausted() {
            (Failure::OutOfMemory, OUT_OF_MEMORY)
        } else {
            return None;
        };
        Some(ScriptError {
            failure,
            message: message.into(),
        })
    }
}

struct Shared(Rc<State>);

// SAFETY: 里面没有带 `'js` 生命周期的内容
unsafe impl JsLifetime<'_> for Shared {
    type Changed<'to> = Shared;
}

pub(crate) struct Engine {
    context: Context,
    runtime: Runtime,
    state: Rc<State>,
}

impl Engine {
    /// `cancelled` 可以由别的线程置位，正在执行的那一轮随后停下
    pub(crate) fn new(
        host: Rc<dyn ScriptHost>,
        cancelled: Arc<AtomicBool>,
        memory_limit: usize,
        stack_limit: usize,
    ) -> Result<Self, ScriptError> {
        let created = |_: Error| ScriptError {
            failure: Failure::OutOfMemory,
            message: OUT_OF_MEMORY.into(),
        };
        let heap = Heap::new(memory_limit);
        let state = Rc::new(State {
            host,
            heap: heap.clone(),
            deadline: Cell::new(Instant::now() + Duration::from_secs(60)),
            cancelled,
            dispatcher: RefCell::new(None),
            rejections: RefCell::new(Vec::new()),
        });
        let runtime = Runtime::new_with_alloc(HeapAllocator(heap)).map_err(created)?;
        runtime.set_max_stack_size(stack_limit);
        let interrupt = state.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || interrupt.expired())));
        let tracker = state.clone();
        runtime.set_host_promise_rejection_tracker(Some(Box::new(
            move |ctx, promise, reason, handled| track(&tracker, &ctx, promise, reason, handled),
        )));
        runtime.set_loader(Files(state.clone()), Files(state.clone()));
        let context = Context::full(&runtime).map_err(created)?;
        let engine = Self {
            context,
            runtime,
            state,
        };
        engine.context.with(|ctx| {
            let globals = ctx.globals();
            ctx.store_userdata(Shared(engine.state.clone()))
                .map_err(|_| created(Error::Unknown))?;
            globals
                .set("__neri_host", Function::new(ctx.clone(), host_call))
                .and_then(|()| globals.set("__neri_bytes", Function::new(ctx.clone(), host_bytes)))
                .and_then(|()| {
                    globals.set(
                        "__neri_dispatcher",
                        Function::new(ctx.clone(), set_dispatcher),
                    )
                })
                .map_err(created)
        })?;
        Ok(engine)
    }

    fn begin(&self, ctx: &Ctx, budget: Duration) {
        // SAFETY: 引擎只在自己的线程上使用，取到的是当前栈顶
        unsafe { qjs::JS_UpdateStackTop(qjs::JS_GetRuntime(ctx.as_raw().as_ptr())) };
        self.state.heap.reset();
        self.state.deadline.set(Instant::now() + budget);
    }

    /// 只看语法，不执行
    pub(crate) fn check(
        &self,
        source: &str,
        file: &str,
        budget: Duration,
        module: bool,
    ) -> Result<(), ScriptError> {
        self.context.with(|ctx| {
            self.begin(&ctx, budget);
            let flags = kind(module) | qjs::JS_EVAL_FLAG_COMPILE_ONLY;
            eval(&ctx, source, file, flags)
                .map(drop)
                .map_err(|_| self.exception(&ctx))
        })
    }

    pub(crate) fn evaluate(
        &self,
        source: &str,
        file: &str,
        budget: Duration,
        module: bool,
    ) -> Result<(), ScriptError> {
        self.context.with(|ctx| {
            self.begin(&ctx, budget);
            let value = eval(&ctx, source, file, kind(module)).map_err(|_| self.exception(&ctx))?;
            if module {
                self.finish_module(&ctx, value)
            } else {
                // 顶层表达式的值没有人用，不必转成文字
                self.finish(&ctx)
            }
        })
    }

    /// 模块的结果是一个 Promise。应用接着就要读它登记了什么，所以这一轮结束时必须全部加载完
    fn finish_module<'js>(&self, ctx: &Ctx<'js>, value: Value<'js>) -> Result<(), ScriptError> {
        // SAFETY: 值来自这个上下文。出的错在下面直接交出去，不再当成没人接住的再报一次
        unsafe { qjs::JS_PromiseMarkAsHandled(ctx.as_raw().as_ptr(), value.as_raw()) };
        self.finish(ctx)?;
        let Ok(promise) = Promise::from_value(value) else {
            return Ok(());
        };
        match promise.state() {
            PromiseState::Resolved => Ok(()),
            PromiseState::Pending => Err(ScriptError::script(WAITING_MODULE)),
            PromiseState::Rejected => {
                // 取结果会把原因重新抛出，再当成普通异常读出来
                let _ = promise.result::<Value>();
                Err(self.exception(ctx))
            }
        }
    }

    pub(crate) fn dispatch(
        &self,
        kind: &str,
        payload: Option<&str>,
        budget: Duration,
    ) -> Result<(), ScriptError> {
        self.context.with(|ctx| {
            self.begin(&ctx, budget);
            let dispatcher = self.state.dispatcher.borrow().clone();
            let Some(dispatcher) = dispatcher else {
                return Err(ScriptError::script("dispatcher is not installed"));
            };
            let payload = match payload {
                Some(text) => new_string(&ctx, text),
                None => Ok(Value::new_null(ctx.clone())),
            };
            dispatcher
                .restore(&ctx)
                .and_then(|call| call.call::<_, Value>((kind, payload?)))
                .map_err(|_| self.exception(&ctx))?;
            self.finish(&ctx)
        })
    }

    /// 把这一轮引出的微任务都做完。普通异常只影响抛出它的那一个任务，其余的照常执行
    fn finish(&self, ctx: &Ctx) -> Result<(), ScriptError> {
        while self.runtime_pending(ctx) {
            if self.state.expired() {
                return Err(ScriptError {
                    failure: Failure::Interrupted,
                    message: BUDGET_EXCEEDED.into(),
                });
            }
            if self.execute_job(ctx) {
                continue;
            }
            let thrown = self.exception(ctx);
            if thrown.failure != Failure::Script {
                return Err(thrown);
            }
        }
        if self.report_rejections(ctx) {
            if let Some(exceeded) = self.state.exceeded() {
                return Err(exceeded);
            }
        }
        Ok(())
    }

    fn runtime_pending(&self, ctx: &Ctx) -> bool {
        // SAFETY: 上下文属于这个引擎
        unsafe { qjs::JS_IsJobPending(qjs::JS_GetRuntime(ctx.as_raw().as_ptr())) }
    }

    /// 返回 false 表示那个任务抛出了异常。`Runtime::execute_pending_job` 会再借用一次运行时，
    /// 在 `Context::with` 里不能用
    fn execute_job(&self, ctx: &Ctx) -> bool {
        let mut owner = std::ptr::null_mut();
        // SAFETY: 上下文属于这个引擎，只有一个上下文，异常就留在它上面
        unsafe {
            qjs::JS_ExecutePendingJob(qjs::JS_GetRuntime(ctx.as_raw().as_ptr()), &mut owner) >= 0
        }
    }

    fn report_rejections(&self, ctx: &Ctx) -> bool {
        let pending = std::mem::take(&mut *self.state.rejections.borrow_mut());
        for (_, reason) in &pending {
            if let Ok(reason) = reason.clone().restore(ctx) {
                let text = describe(ctx, &reason);
                let _ = self.state.host.call("rejection", Some(&text));
            }
        }
        !pending.is_empty()
    }

    /// 取描述时会执行脚本自己写的 `toString`，预算可能就是在那里用完的，所以最后才判断
    fn exception(&self, ctx: &Ctx) -> ScriptError {
        let thrown = ctx.catch();
        let message = if self.state.expired() {
            String::new()
        } else {
            describe(ctx, &thrown)
        };
        self.state
            .exceeded()
            .unwrap_or_else(|| ScriptError::script(message))
    }

    /// 解析源码会留下很多一次性的对象，启动以后回收一次
    pub(crate) fn collect_garbage(&self) {
        self.runtime.run_gc();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // 还留着的值要先还回去，运行时才能释放
        self.state.dispatcher.borrow_mut().take();
        self.state.rejections.borrow_mut().clear();
    }
}

fn kind(module: bool) -> u32 {
    if module {
        qjs::JS_EVAL_TYPE_MODULE
    } else {
        qjs::JS_EVAL_TYPE_GLOBAL
    }
}

fn eval<'js>(ctx: &Ctx<'js>, source: &str, file: &str, flags: u32) -> Result<Value<'js>, Error> {
    let name = CString::new(file)?;
    let mut text = Vec::with_capacity(source.len() + 1);
    text.extend_from_slice(source.as_bytes());
    text.push(0);
    // SAFETY: 源码以 0 结尾，长度不含这个 0
    unsafe {
        let value = qjs::JS_Eval(
            ctx.as_raw().as_ptr(),
            text.as_ptr().cast(),
            source.len() as _,
            name.as_ptr(),
            flags as i32,
        );
        take(ctx, value)
    }
}

/// SAFETY: `value` 必须是刚从这个上下文拿到、还没有还回去的
unsafe fn take<'js>(ctx: &Ctx<'js>, value: qjs::JSValue) -> Result<Value<'js>, Error> {
    if qjs::JS_IsException(value) {
        return Err(Error::Exception);
    }
    Ok(Value::from_raw(ctx.clone(), value))
}

fn track<'js>(
    state: &State,
    ctx: &Ctx<'js>,
    promise: Value<'js>,
    reason: Value<'js>,
    handled: bool,
) {
    let mut rejections = state.rejections.borrow_mut();
    if !handled {
        if rejections.len() < MAX_TRACKED_REJECTIONS {
            rejections.push((
                Persistent::save(ctx, promise),
                Persistent::save(ctx, reason),
            ));
        }
        return;
    }
    let found = rejections.iter().position(|(known, _)| {
        known
            .clone()
            .restore(ctx)
            .is_ok_and(|known| known == promise)
    });
    if let Some(index) = found {
        rejections.remove(index);
    }
}

fn describe<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> String {
    let mut text = text_of(value).unwrap_or_else(|_| {
        ctx.catch();
        "unknown error".into()
    });
    if let Some(error) = value.clone().into_object().and_then(Exception::from_object) {
        match error.as_object().get::<_, Value>("stack") {
            Ok(stack) if stack.is_string() => {
                if let Ok(frames) = text_of(&stack) {
                    text.push('\n');
                    text.push_str(&frames);
                }
            }
            Ok(_) => {}
            Err(_) => {
                ctx.catch();
            }
        }
    }
    let mut end = text.len().min(MAX_ERROR_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

/// 按脚本的规则转成文字。不成对的代理项写成问号，和 Android 一样
fn text_of(value: &Value) -> Result<String, Error> {
    let context = value.ctx().as_raw().as_ptr();
    let mut length = 0_usize;
    // SAFETY: 值属于这个上下文，内容在还回去之前有效；C 的 size_t 和 usize 一样宽
    unsafe {
        let start = qjs::JS_ToCStringLen(
            context,
            std::ptr::from_mut(&mut length).cast(),
            value.as_raw(),
        );
        if start.is_null() {
            return Err(Error::Exception);
        }
        let bytes = std::slice::from_raw_parts(start.cast::<u8>(), length);
        let text = match std::str::from_utf8(bytes) {
            Ok(text) => text.to_owned(),
            Err(_) => without_surrogates(bytes),
        };
        qjs::JS_FreeCString(context, start);
        Ok(text)
    }
}

fn without_surrogates(bytes: &[u8]) -> String {
    let mut fixed = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some((&first, tail)) = rest.split_first() {
        if first == 0xED && tail.first().is_some_and(|next| *next >= 0xA0) {
            fixed.push(b'?');
            rest = tail.get(2..).unwrap_or_default();
        } else {
            fixed.push(first);
            rest = tail;
        }
    }
    String::from_utf8_lossy(&fixed).into_owned()
}

fn state(ctx: &Ctx) -> Result<Rc<State>, Error> {
    ctx.userdata::<Shared>()
        .map(|shared| shared.0.clone())
        .ok_or(Error::Unknown)
}

fn optional<'a, 'js>(arguments: &'a [Value<'js>], index: usize) -> Option<&'a Value<'js>> {
    arguments
        .get(index)
        .filter(|value| !value.is_undefined() && !value.is_null())
}

fn required(arguments: &[Value], index: usize) -> Result<String, Error> {
    arguments.get(index).map_or(Err(Error::Unknown), text_of)
}

fn host_call<'js>(ctx: Ctx<'js>, arguments: Rest<Value<'js>>) -> Result<Value<'js>, Error> {
    let method = required(&arguments, 0)?;
    let payload = optional(&arguments, 1).map(text_of).transpose()?;
    match state(&ctx)?.host.call(&method, payload.as_deref()) {
        Ok(Some(text)) => new_string(&ctx, &text),
        Ok(None) => Ok(Value::new_null(ctx)),
        Err(message) => Err(Exception::throw_message(&ctx, &message)),
    }
}

fn new_string<'js>(ctx: &Ctx<'js>, text: &str) -> Result<Value<'js>, Error> {
    rquickjs::String::from_str(ctx.clone(), text).map(rquickjs::String::into_value)
}

fn host_bytes<'js>(ctx: Ctx<'js>, arguments: Rest<Value<'js>>) -> Result<Value<'js>, Error> {
    let operation = required(&arguments, 0)?;
    let text = optional(&arguments, 1).map(text_of).transpose()?;
    let mut inputs: [Option<Vec<u8>>; 3] = Default::default();
    for (index, input) in inputs.iter_mut().enumerate() {
        *input = optional(&arguments, index + 2).map(bytes_of).transpose()?;
    }
    let [first, second, third] = &inputs;
    let result = transforms::apply(
        &operation,
        text.as_deref(),
        [first.as_deref(), second.as_deref(), third.as_deref()],
    );
    match result {
        // SAFETY: 内容会被复制一份
        Ok(bytes) => unsafe {
            let value =
                qjs::JS_NewUint8ArrayCopy(ctx.as_raw().as_ptr(), bytes.as_ptr(), bytes.len() as _);
            take(&ctx, value)
        },
        Err(message) => Err(Exception::throw_message(&ctx, &message)),
    }
}

fn bytes_of(value: &Value) -> Result<Vec<u8>, Error> {
    let mut size = 0;
    // SAFETY: 取出来马上复制，中间不会执行脚本
    unsafe {
        let start = qjs::JS_GetUint8Array(value.ctx().as_raw().as_ptr(), &mut size, value.as_raw());
        if value.ctx().has_exception() {
            return Err(Error::Exception);
        }
        if start.is_null() || size == 0 {
            return Ok(Vec::new());
        }
        Ok(std::slice::from_raw_parts(start, size as usize).to_vec())
    }
}

fn set_dispatcher<'js>(ctx: Ctx<'js>, arguments: Rest<Value<'js>>) -> Result<(), Error> {
    let function = arguments
        .first()
        .and_then(|value| value.clone().into_function())
        .ok_or_else(|| Exception::throw_type(&ctx, "dispatcher must be a function"))?;
    *state(&ctx)?.dispatcher.borrow_mut() = Some(Persistent::save(&ctx, function));
    Ok(())
}

/// 模组包里的文件互相引用：`./a.js` 和 `../a.js` 从引用它的文件算起，`/a.js` 从包的根目录算起
struct Files(Rc<State>);

impl Resolver for Files {
    fn resolve<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        importer: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> Result<String, Error> {
        let from_root = name.starts_with('/');
        if !from_root && !name.starts_with("./") && !name.starts_with("../") {
            let reason = format!("cannot import '{name}': only files of this mod can be imported, write it as './{name}'");
            return Err(Exception::throw_reference(ctx, &reason));
        }
        let mut folders = Vec::new();
        if !from_root {
            walk(&mut folders, importer);
            folders.pop();
        }
        if !walk(&mut folders, name) {
            let reason = format!("cannot import '{name}': it is outside of this mod");
            return Err(Exception::throw_reference(ctx, &reason));
        }
        Ok(folders.join("/"))
    }
}

/// 把路径里的 `.` 和 `..` 走完，走出包外时返回 false
fn walk<'a>(folders: &mut Vec<&'a str>, path: &'a str) -> bool {
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if folders.pop().is_none() {
                    return false;
                }
            }
            _ => folders.push(segment),
        }
    }
    true
}

impl Loader for Files {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        path: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> Result<Module<'js, Declared>, Error> {
        let source = match self.0.host.call("module", Some(path)) {
            Ok(Some(source)) => source,
            Ok(None) => {
                return Err(Exception::throw_reference(
                    ctx,
                    "this mod has no other files",
                ))
            }
            Err(reason) => return Err(Exception::throw_reference(ctx, &reason)),
        };
        let name = path.to_ascii_lowercase();
        if name.ends_with(".js") {
            return Module::declare(ctx.clone(), path, source);
        }
        // 数据和文字没有代码，引用它得到的就是内容本身
        let literal = serde_json::to_string(&source).map_err(|_| Error::Unknown)?;
        let code = if name.ends_with(".json") {
            parse_json(ctx, &source, path)?;
            format!("export default JSON.parse({literal})")
        } else {
            format!("export default {literal}")
        };
        Module::declare(ctx.clone(), path, code)
    }
}

/// 先按文件名解析一遍，写错时说得出是哪个文件的哪一行
fn parse_json<'js>(ctx: &Ctx<'js>, source: &str, path: &str) -> Result<Value<'js>, Error> {
    let name = CString::new(path)?;
    let text = CString::new(source)?;
    // SAFETY: 两段文字都以 0 结尾
    unsafe {
        let value = qjs::JS_ParseJSON(
            ctx.as_raw().as_ptr(),
            text.as_ptr(),
            source.len() as _,
            name.as_ptr(),
        );
        take(ctx, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const TURN: Duration = Duration::from_secs(4);

    #[derive(Default)]
    struct Recorder {
        calls: RefCell<Vec<(String, Option<String>)>>,
        files: BTreeMap<String, String>,
    }

    impl ScriptHost for Recorder {
        fn call(&self, method: &str, payload: Option<&str>) -> Result<Option<String>, String> {
            match method {
                "module" => {
                    let path = payload.unwrap_or_default();
                    self.files
                        .get(path)
                        .cloned()
                        .map(Some)
                        .ok_or_else(|| format!("there is no file '{path}'"))
                }
                "fail" => Err("not today 中文".into()),
                "echo" => Ok(payload.map(str::to_owned)),
                _ => {
                    self.calls
                        .borrow_mut()
                        .push((method.into(), payload.map(str::to_owned)));
                    Ok(None)
                }
            }
        }
    }

    fn engine(files: &[(&str, &str)]) -> (Engine, Rc<Recorder>) {
        let host = Rc::new(Recorder {
            files: files
                .iter()
                .map(|(path, text)| (path.to_string(), text.to_string()))
                .collect(),
            ..Recorder::default()
        });
        let engine = Engine::new(
            host.clone(),
            Arc::new(AtomicBool::new(false)),
            48 * 1024 * 1024,
            256 * 1024,
        );
        (engine.expect("engine"), host)
    }

    fn sent(host: &Recorder) -> Vec<String> {
        host.calls
            .borrow()
            .iter()
            .filter_map(|(_, payload)| payload.clone())
            .collect()
    }

    #[test]
    fn microtasks_finish_within_the_turn_and_host_errors_reach_the_script() {
        let (engine, host) = engine(&[]);
        engine
            .evaluate(
                "const host = __neri_host; Promise.resolve().then(() => { \
                 try { host('fail') } catch (error) { host('said', error.message + ' ' + (error instanceof Error)) } })",
                "a.js",
                TURN,
                false,
            )
            .unwrap();
        assert_eq!(sent(&host), ["not today 中文 true"]);
    }

    #[test]
    fn script_errors_carry_the_file_and_leave_the_engine_usable() {
        let (engine, _) = engine(&[]);
        let error = engine
            .evaluate(
                "\nfunction broken() { null.x }\nbroken()",
                "lib/api.js",
                TURN,
                false,
            )
            .unwrap_err();
        assert_eq!(error.failure, Failure::Script);
        assert!(error.message.contains("lib/api.js:2"), "{}", error.message);
        let error = engine.check("let = ;", "b.js", TURN, false).unwrap_err();
        assert!(error.message.contains("b.js:1"), "{}", error.message);
        engine.evaluate("1 + 1", "c.js", TURN, false).unwrap();
    }

    #[test]
    fn endless_loops_and_endless_microtasks_run_out_of_budget() {
        let short = Duration::from_millis(80);
        for source in [
            "for (;;) {}",
            "try { for (;;) {} } catch {} ",
            "const again = () => { Promise.resolve().then(again) }; again()",
        ] {
            let (engine, _) = engine(&[]);
            let result = engine.evaluate(source, "a.js", short, false);
            let failure = result.map_err(|error| error.failure);
            assert_eq!(failure, Err(Failure::Interrupted), "{source}");
        }
    }

    #[test]
    fn cancelling_from_another_thread_stops_the_turn() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let engine = Engine::new(
            Rc::new(Recorder::default()),
            cancelled.clone(),
            1 << 26,
            1 << 18,
        )
        .unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            cancelled.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        engine
            .evaluate("for (;;) {}", "a.js", Duration::from_secs(30), false)
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn memory_is_limited_even_when_the_script_catches_the_error() {
        let host = Rc::new(Recorder::default());
        let flag = Arc::new(AtomicBool::new(false));
        let engine = Engine::new(host, flag, 8 * 1024 * 1024, 256 * 1024).unwrap();
        let error = engine
            .evaluate(
                "const all = []; for (;;) all.push(new Uint8Array(1 << 20))",
                "a.js",
                TURN,
                false,
            )
            .unwrap_err();
        assert_eq!(error.failure, Failure::OutOfMemory);
    }

    #[test]
    fn deep_recursion_is_a_script_error() {
        let (engine, _) = engine(&[]);
        let error = engine
            .evaluate("function f() { return f() + 1 } f()", "a.js", TURN, false)
            .unwrap_err();
        assert_eq!(error.failure, Failure::Script);
    }

    #[test]
    fn unhandled_rejections_are_reported_once_and_handled_ones_are_not() {
        let (engine, host) = engine(&[]);
        engine
            .evaluate(
                "Promise.reject(new Error('lost')); const kept = Promise.reject(1); kept.catch(() => {})",
                "a.js",
                TURN,
                false,
            )
            .unwrap();
        let reported = sent(&host);
        assert_eq!(reported.len(), 1);
        assert!(reported[0].starts_with("Error: lost\n"), "{}", reported[0]);
    }

    #[test]
    fn dispatch_needs_a_dispatcher_and_passes_both_arguments() {
        let (engine, host) = engine(&[]);
        assert!(engine.dispatch("event", None, TURN).is_err());
        engine
            .evaluate(
                "const host = __neri_host; __neri_dispatcher((type, payload) => host('got', type + ':' + payload))",
                "a.js",
                TURN,
                false,
            )
            .unwrap();
        engine.dispatch("event", Some("中文"), TURN).unwrap();
        engine.dispatch("started", None, TURN).unwrap();
        assert_eq!(sent(&host), ["event:中文", "started:null"]);
    }

    #[test]
    fn modules_import_code_data_and_text_from_the_package() {
        let (engine, host) = engine(&[
            (
                "lib/api.js",
                "import list from '../data/list.json'\nexport const total = list.length",
            ),
            ("data/list.json", "[1, 2, 3]"),
            ("style.css", "a { color: red }"),
        ]);
        engine
            .evaluate(
                "import { total } from './lib/api.js'\nimport css from '/style.css'\n__neri_host('got', total + css)",
                "mod.js",
                TURN,
                true,
            )
            .unwrap();
        assert_eq!(sent(&host), ["3a { color: red }"]);
    }

    #[test]
    fn wrong_imports_say_what_to_write_instead() {
        for (source, expected) in [
            ("import 'react'", "write it as './react'"),
            ("import '../../x.js'", "outside of this mod"),
            ("import './none.js'", "there is no file 'none.js'"),
            ("import './bad.json'", "bad.json"),
        ] {
            let (engine, _) = engine(&[("bad.json", "{ nope }")]);
            let error = engine.evaluate(source, "mod.js", TURN, true).unwrap_err();
            assert!(error.message.contains(expected), "{}", error.message);
        }
    }

    #[test]
    fn a_module_must_be_done_when_the_turn_ends() {
        let (engine, _) = engine(&[]);
        let waiting = engine.evaluate("await new Promise(() => {})", "mod.js", TURN, true);
        assert_eq!(waiting.unwrap_err().message, WAITING_MODULE);
        let thrown = engine.evaluate("throw new Error('no')", "other.js", TURN, true);
        assert!(thrown.unwrap_err().message.contains("no"));
        engine
            .evaluate("await Promise.resolve()", "fine.js", TURN, true)
            .unwrap();
    }

    #[test]
    fn broken_surrogates_and_binary_data_survive_the_crossing() {
        let (engine, host) = engine(&[]);
        engine
            .evaluate(
                "const bytes = __neri_bytes('utf8.encode', 'a\\ud800é'); \
                 __neri_host('got', bytes.constructor.name + Array.from(bytes)); \
                 __neri_host('got', String(__neri_bytes('hex.encode', null, new Uint8Array([1, 255])).length))",
                "a.js",
                TURN,
                false,
            )
            .unwrap();
        assert_eq!(sent(&host), ["Uint8Array97,63,195,169", "4"]);
    }
}
