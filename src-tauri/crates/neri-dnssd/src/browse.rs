//! 浏览并解析服务。一个专用线程轮询所有引用的套接字：回调只把结果推进队列，
//! 状态推进在回调之外做，引用的创建、处理和释放都在这一个线程里

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{c_char, c_void, CString};
use std::net::IpAddr;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::ffi::{self, DnsServiceRef, ErrorCode, Flags, PollFd, ServiceRef, SockAddr};
use crate::txt;

const POLL_INTERVAL_MS: i32 = 200;
/// 解析或取地址迟迟没有结果（设备已离开）就放弃，等下次浏览到再试
const STEP_TIMEOUT: Duration = Duration::from_secs(8);
/// 守护进程重启或连接断开后重新浏览的间隔
const RETRY_BROWSE_AFTER: Duration = Duration::from_secs(2);
/// 只在链路本地发布和浏览，不随系统配置扩散到广域 DNS-SD
const LOCAL_DOMAIN: &std::ffi::CStr = c"local.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedService {
    pub instance: String,
    pub port: u16,
    pub txt: BTreeMap<String, String>,
    pub addresses: Vec<IpAddr>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowseEvent {
    Resolved(ResolvedService),
    Removed(String),
}

/// 释放即停止浏览；回调在浏览线程上执行
pub struct Browser {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Browser {
    pub fn start(
        regtype: &str,
        on_event: impl FnMut(BrowseEvent) + Send + 'static,
    ) -> Result<Self, String> {
        let regtype = CString::new(regtype).map_err(|error| error.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("dnssd-browse".into())
            .spawn(move || {
                let mut session = Session::new(regtype, on_event);
                let started = session.start_browse();
                let ok = started.is_ok();
                let _ = ready_tx.send(started);
                if ok {
                    session.run(&flag);
                }
            })
            .map_err(|error| error.to_string())?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                stop,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err("DNS-SD browse thread exited".into())
            }
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            // 在浏览回调里释放时不能等自己结束，线程会在下一轮看到停止标记
            if thread.thread().id() != std::thread::current().id() {
                let _ = thread.join();
            }
        }
    }
}

enum Raw {
    Browse {
        add: bool,
        interface: u32,
        instance: String,
        domain: String,
    },
    BrowseFailed(ErrorCode),
    Resolved {
        op: u64,
        host: String,
        port: u16,
        txt: Vec<u8>,
    },
    Address {
        op: u64,
        ip: Option<IpAddr>,
        more: bool,
    },
    Failed {
        op: u64,
        code: ErrorCode,
    },
}

type Queue = RefCell<Vec<Raw>>;

/// 解析和取地址回调的 context：自带操作编号。引用释放后地址可能被新引用复用，
/// 不能拿 DNSServiceRef 的地址区分操作
struct OpContext {
    queue: *const Queue,
    op: u64,
}

enum Step {
    Resolving {
        interface: u32,
    },
    Addressing {
        port: u16,
        txt: BTreeMap<String, String>,
        addresses: Vec<IpAddr>,
    },
}

struct Lookup {
    // 字段按声明顺序析构：先释放引用，再释放它的回调 context
    service: ServiceRef,
    context: Box<OpContext>,
    instance: String,
    step: Step,
    started: Instant,
}

impl Lookup {
    fn op(&self) -> u64 {
        self.context.op
    }
}

struct Session<F> {
    regtype: CString,
    // 回调的 context 指向这里；装箱保证地址不随 Session 移动
    queue: Box<Queue>,
    browse: Option<ServiceRef>,
    retry_at: Option<Instant>,
    lookups: Vec<Lookup>,
    /// 实例在几个接口上可见：最后一个接口也移除才算离开
    seen: HashMap<String, u32>,
    reported: HashSet<String>,
    next_op: u64,
    on_event: F,
}

impl<F: FnMut(BrowseEvent)> Session<F> {
    fn new(regtype: CString, on_event: F) -> Self {
        Self {
            regtype,
            queue: Box::default(),
            browse: None,
            retry_at: None,
            lookups: Vec::new(),
            seen: HashMap::new(),
            reported: HashSet::new(),
            next_op: 0,
            on_event,
        }
    }

    fn context(&self) -> *mut c_void {
        ptr::from_ref::<Queue>(&self.queue).cast_mut().cast()
    }

    fn op_context(&mut self) -> Box<OpContext> {
        self.next_op += 1;
        Box::new(OpContext {
            queue: ptr::from_ref::<Queue>(&self.queue),
            op: self.next_op,
        })
    }

    fn run(&mut self, stop: &AtomicBool) {
        while !stop.load(Ordering::Acquire) {
            self.retry_browse();
            self.poll_once();
            self.drain();
            self.expire();
        }
    }

    fn start_browse(&mut self) -> Result<(), String> {
        let mut raw = ptr::null_mut();
        // SAFETY: regtype 与 context 在引用存活期间有效（都归 Session 所有）
        let code = unsafe {
            ffi::DNSServiceBrowse(
                &mut raw,
                0,
                0,
                self.regtype.as_ptr(),
                LOCAL_DOMAIN.as_ptr(),
                on_browse,
                self.context(),
            )
        };
        if code != ffi::NO_ERROR || raw.is_null() {
            return Err(format!("DNSServiceBrowse failed: {code}"));
        }
        // SAFETY: raw 刚由 DNSServiceBrowse 成功创建
        self.browse = Some(unsafe { ServiceRef::from_raw(raw) });
        self.retry_at = None;
        Ok(())
    }

    fn retry_browse(&mut self) {
        if self.browse.is_some() || self.retry_at.is_some_and(|at| Instant::now() < at) {
            return;
        }
        if self.start_browse().is_err() {
            self.retry_at = Some(Instant::now() + RETRY_BROWSE_AFTER);
        }
    }

    fn poll_once(&mut self) {
        let services = self
            .browse
            .iter()
            .chain(self.lookups.iter().map(|lookup| &lookup.service));
        let mut fds: Vec<PollFd> = services
            .map(|service| PollFd {
                fd: service.fd(),
                events: ffi::POLLIN,
                revents: 0,
            })
            .collect();
        if fds.is_empty() {
            std::thread::sleep(Duration::from_millis(POLL_INTERVAL_MS as u64));
            return;
        }
        // SAFETY: fds 是长度正确的连续数组
        let ready = unsafe { ffi::poll(fds.as_mut_ptr(), fds.len() as u32, POLL_INTERVAL_MS) };
        if ready < 0 {
            // 持续出错时不空转
            std::thread::sleep(Duration::from_millis(POLL_INTERVAL_MS as u64));
            return;
        }
        if ready == 0 {
            return;
        }
        let mut fds = fds.into_iter();
        if let Some(browse) = &self.browse {
            let readable = fds.next().is_some_and(|fd| fd.revents != 0);
            let code = if readable {
                browse.process()
            } else {
                ffi::NO_ERROR
            };
            if code != ffi::NO_ERROR {
                self.queue.borrow_mut().push(Raw::BrowseFailed(code));
            }
        }
        for (lookup, fd) in self.lookups.iter().zip(fds) {
            let code = if fd.revents != 0 {
                lookup.service.process()
            } else {
                ffi::NO_ERROR
            };
            if code != ffi::NO_ERROR {
                self.queue.borrow_mut().push(Raw::Failed {
                    op: lookup.op(),
                    code,
                });
            }
        }
    }

    fn drain(&mut self) {
        let raws = std::mem::take(&mut *self.queue.borrow_mut());
        for raw in raws {
            match raw {
                Raw::Browse {
                    add: true,
                    interface,
                    instance,
                    domain,
                } => self.found(interface, instance, &domain),
                Raw::Browse { instance, .. } => self.lost(&instance),
                Raw::BrowseFailed(code) => self.restart(code),
                Raw::Resolved {
                    op,
                    host,
                    port,
                    txt,
                } => self.resolved(op, &host, port, &txt),
                Raw::Address { op, ip, more } => self.address(op, ip, more),
                Raw::Failed { op, code } => self.failed(op, code),
            }
        }
    }

    fn found(&mut self, interface: u32, instance: String, domain: &str) {
        log::debug!("dns-sd found {instance} on interface {interface}");
        *self.seen.entry(instance.clone()).or_default() += 1;
        let busy = self
            .lookups
            .iter()
            .any(|lookup| lookup.instance == instance);
        if busy || self.reported.contains(&instance) {
            return;
        }
        let context = self.op_context();
        match self.start_resolve(&context, interface, &instance, domain) {
            Ok(service) => self.lookups.push(Lookup {
                service,
                context,
                instance,
                step: Step::Resolving { interface },
                started: Instant::now(),
            }),
            Err(code) => log::warn!("dns-sd resolve {instance} failed to start: {code}"),
        }
    }

    fn lost(&mut self, instance: &str) {
        let Some(count) = self.seen.get_mut(instance) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count > 0 {
            return;
        }
        self.seen.remove(instance);
        self.lookups.retain(|lookup| lookup.instance != instance);
        if self.reported.remove(instance) {
            (self.on_event)(BrowseEvent::Removed(instance.to_string()));
        }
    }

    /// 浏览连接断了：已报告的服务都当作离开，重新浏览后会再次出现。
    /// 未获本地网络授权时系统会以 PolicyDenied（-65570）拒绝
    fn restart(&mut self, code: ErrorCode) {
        log::warn!("dns-sd browse failed: {code}, retrying");
        self.browse = None;
        self.retry_at = Some(Instant::now() + RETRY_BROWSE_AFTER);
        self.lookups.clear();
        self.seen.clear();
        for instance in std::mem::take(&mut self.reported) {
            (self.on_event)(BrowseEvent::Removed(instance));
        }
    }

    fn failed(&mut self, op: u64, code: ErrorCode) {
        if let Some(index) = self.lookups.iter().position(|lookup| lookup.op() == op) {
            let lookup = self.lookups.remove(index);
            log::warn!("dns-sd lookup {} failed: {code}", lookup.instance);
        }
    }

    fn resolved(&mut self, op: u64, host: &str, port: u16, record: &[u8]) {
        let Some(index) = self.lookups.iter().position(|lookup| lookup.op() == op) else {
            return;
        };
        let Step::Resolving { interface } = self.lookups[index].step else {
            return;
        };
        let context = self.op_context();
        match self.start_address(&context, interface, host) {
            Ok(service) => {
                let lookup = &mut self.lookups[index];
                // 先换掉旧引用（随即释放），再换掉它的 context
                lookup.service = service;
                lookup.context = context;
                lookup.step = Step::Addressing {
                    port,
                    txt: txt::decode(record),
                    addresses: Vec::new(),
                };
                lookup.started = Instant::now();
            }
            Err(_) => {
                self.lookups.remove(index);
            }
        }
    }

    fn address(&mut self, op: u64, ip: Option<IpAddr>, more: bool) {
        let Some(index) = self.lookups.iter().position(|lookup| lookup.op() == op) else {
            return;
        };
        let Step::Addressing { addresses, .. } = &mut self.lookups[index].step else {
            return;
        };
        if let Some(ip) = ip.filter(|ip| !addresses.contains(ip)) {
            addresses.push(ip);
        }
        if !more && !addresses.is_empty() {
            self.finish(index);
        }
    }

    fn finish(&mut self, index: usize) {
        let lookup = self.lookups.remove(index);
        let Step::Addressing {
            port,
            txt,
            addresses,
        } = lookup.step
        else {
            return;
        };
        if addresses.is_empty() {
            return;
        }
        log::debug!(
            "dns-sd resolved {} port {port} addresses {addresses:?}",
            lookup.instance
        );
        self.reported.insert(lookup.instance.clone());
        (self.on_event)(BrowseEvent::Resolved(ResolvedService {
            instance: lookup.instance,
            port,
            txt,
            addresses,
        }));
    }

    fn expire(&mut self) {
        let mut index = self.lookups.len();
        while index > 0 {
            index -= 1;
            if self.lookups[index].started.elapsed() < STEP_TIMEOUT {
                continue;
            }
            match &self.lookups[index].step {
                Step::Addressing { addresses, .. } if !addresses.is_empty() => self.finish(index),
                _ => {
                    self.lookups.remove(index);
                }
            }
        }
    }

    fn start_resolve(
        &self,
        context: &OpContext,
        interface: u32,
        instance: &str,
        domain: &str,
    ) -> Result<ServiceRef, ErrorCode> {
        let instance = CString::new(instance).map_err(|_| -1)?;
        let domain = CString::new(domain).map_err(|_| -1)?;
        let mut raw = ptr::null_mut();
        // SAFETY: 字符串只在调用期间使用；context 由 Session 持有
        let code = unsafe {
            ffi::DNSServiceResolve(
                &mut raw,
                0,
                interface,
                instance.as_ptr(),
                self.regtype.as_ptr(),
                domain.as_ptr(),
                on_resolve,
                ptr::from_ref(context).cast_mut().cast(),
            )
        };
        created(code, raw)
    }

    fn start_address(
        &self,
        context: &OpContext,
        interface: u32,
        host: &str,
    ) -> Result<ServiceRef, ErrorCode> {
        let host = CString::new(host).map_err(|_| -1)?;
        let mut raw = ptr::null_mut();
        // SAFETY: 同上
        let code = unsafe {
            ffi::DNSServiceGetAddrInfo(
                &mut raw,
                0,
                interface,
                ffi::PROTOCOL_IPV4,
                host.as_ptr(),
                on_address,
                ptr::from_ref(context).cast_mut().cast(),
            )
        };
        created(code, raw)
    }
}

fn created(code: ErrorCode, raw: DnsServiceRef) -> Result<ServiceRef, ErrorCode> {
    if code != ffi::NO_ERROR || raw.is_null() {
        return Err(code);
    }
    // SAFETY: raw 刚由 DNSService* 成功创建
    Ok(unsafe { ServiceRef::from_raw(raw) })
}

/// 回调只在 DNSServiceProcessResult 里、队列未被借用时执行；借用失败就丢弃这条结果而不是在 FFI 边界 panic
unsafe fn push(queue: *const Queue, raw: Raw) {
    if let Ok(mut queue) = (*queue).try_borrow_mut() {
        queue.push(raw);
    }
}

/// 解析和取地址回调用：取出 context 里的队列和操作编号
unsafe fn op_of(context: *mut c_void) -> (*const Queue, u64) {
    let context = &*context.cast::<OpContext>();
    (context.queue, context.op)
}

// 参数个数由 dns_sd.h 的回调签名决定
#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn on_browse(
    _service: DnsServiceRef,
    flags: Flags,
    interface: u32,
    error: ErrorCode,
    name: *const c_char,
    _regtype: *const c_char,
    domain: *const c_char,
    context: *mut c_void,
) {
    let raw = if error == ffi::NO_ERROR {
        Raw::Browse {
            add: flags & ffi::FLAG_ADD != 0,
            interface,
            instance: ffi::string_at(name),
            domain: ffi::string_at(domain),
        }
    } else {
        Raw::BrowseFailed(error)
    };
    push(context.cast::<Queue>(), raw);
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn on_resolve(
    _service: DnsServiceRef,
    _flags: Flags,
    _interface: u32,
    error: ErrorCode,
    _fullname: *const c_char,
    host: *const c_char,
    port_be: u16,
    txt_len: u16,
    txt_record: *const u8,
    context: *mut c_void,
) {
    let (queue, op) = op_of(context);
    let raw = if error == ffi::NO_ERROR {
        let record = if txt_record.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(txt_record, usize::from(txt_len)).to_vec()
        };
        Raw::Resolved {
            op,
            host: ffi::string_at(host),
            port: u16::from_be(port_be),
            txt: record,
        }
    } else {
        Raw::Failed { op, code: error }
    };
    push(queue, raw);
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn on_address(
    _service: DnsServiceRef,
    flags: Flags,
    _interface: u32,
    error: ErrorCode,
    _host: *const c_char,
    address: *const SockAddr,
    _ttl: u32,
    context: *mut c_void,
) {
    let (queue, op) = op_of(context);
    let raw = if error == ffi::NO_ERROR {
        let added = flags & ffi::FLAG_ADD != 0;
        Raw::Address {
            op,
            ip: if added { ffi::ipv4_at(address) } else { None },
            more: flags & ffi::FLAG_MORE_COMING != 0,
        }
    } else {
        Raw::Failed { op, code: error }
    };
    push(queue, raw);
}
