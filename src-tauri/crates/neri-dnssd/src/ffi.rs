//! `<dns_sd.h>` 里用到的部分，函数在 libSystem 中，无需额外链接

use std::ffi::{c_char, c_void, CStr};
use std::net::{IpAddr, Ipv4Addr};

pub type DnsServiceRef = *mut c_void;
pub type Flags = u32;
pub type ErrorCode = i32;

pub const NO_ERROR: ErrorCode = 0;
pub const FLAG_MORE_COMING: Flags = 0x1;
pub const FLAG_ADD: Flags = 0x2;
pub const PROTOCOL_IPV4: u32 = 0x1;
const AF_INET: u8 = 2;
pub const POLLIN: i16 = 0x1;

pub type BrowseReply = unsafe extern "C" fn(
    DnsServiceRef,
    Flags,
    u32,
    ErrorCode,
    *const c_char,
    *const c_char,
    *const c_char,
    *mut c_void,
);
pub type ResolveReply = unsafe extern "C" fn(
    DnsServiceRef,
    Flags,
    u32,
    ErrorCode,
    *const c_char,
    *const c_char,
    u16,
    u16,
    *const u8,
    *mut c_void,
);
pub type AddrInfoReply = unsafe extern "C" fn(
    DnsServiceRef,
    Flags,
    u32,
    ErrorCode,
    *const c_char,
    *const SockAddr,
    u32,
    *mut c_void,
);
type RegisterReply = unsafe extern "C" fn(
    DnsServiceRef,
    Flags,
    ErrorCode,
    *const c_char,
    *const c_char,
    *const c_char,
    *mut c_void,
);

/// BSD 的 sockaddr 首字节是长度，第二字节才是地址族
#[repr(C)]
pub struct SockAddr {
    _len: u8,
    family: u8,
    _data: [u8; 14],
}

#[repr(C)]
struct SockAddrIn {
    _len: u8,
    _family: u8,
    _port: u16,
    addr: [u8; 4],
    _zero: [u8; 8],
}

#[repr(C)]
pub struct PollFd {
    pub fd: i32,
    pub events: i16,
    pub revents: i16,
}

extern "C" {
    pub fn DNSServiceRegister(
        sd_ref: *mut DnsServiceRef,
        flags: Flags,
        interface_index: u32,
        name: *const c_char,
        regtype: *const c_char,
        domain: *const c_char,
        host: *const c_char,
        port_be: u16,
        txt_len: u16,
        txt_record: *const c_void,
        callback: Option<RegisterReply>,
        context: *mut c_void,
    ) -> ErrorCode;
    pub fn DNSServiceBrowse(
        sd_ref: *mut DnsServiceRef,
        flags: Flags,
        interface_index: u32,
        regtype: *const c_char,
        domain: *const c_char,
        callback: BrowseReply,
        context: *mut c_void,
    ) -> ErrorCode;
    pub fn DNSServiceResolve(
        sd_ref: *mut DnsServiceRef,
        flags: Flags,
        interface_index: u32,
        name: *const c_char,
        regtype: *const c_char,
        domain: *const c_char,
        callback: ResolveReply,
        context: *mut c_void,
    ) -> ErrorCode;
    pub fn DNSServiceGetAddrInfo(
        sd_ref: *mut DnsServiceRef,
        flags: Flags,
        interface_index: u32,
        protocol: u32,
        hostname: *const c_char,
        callback: AddrInfoReply,
        context: *mut c_void,
    ) -> ErrorCode;
    fn DNSServiceRefSockFD(sd_ref: DnsServiceRef) -> i32;
    fn DNSServiceProcessResult(sd_ref: DnsServiceRef) -> ErrorCode;
    fn DNSServiceRefDeallocate(sd_ref: DnsServiceRef);
    pub fn poll(fds: *mut PollFd, nfds: u32, timeout_ms: i32) -> i32;
}

/// 拥有一个 DNSServiceRef，释放即注销或取消对应操作。
/// 引用不能被两个线程同时使用；这里每个引用只在一个线程里处理结果
pub struct ServiceRef(DnsServiceRef);

// SAFETY: DNSServiceRef 可以交给其他线程，只要同一时刻只有一个线程使用（dns_sd.h 线程说明）
unsafe impl Send for ServiceRef {}

impl ServiceRef {
    /// 调用方保证 `raw` 是刚由 DNSService* 成功创建、尚未释放的引用
    pub unsafe fn from_raw(raw: DnsServiceRef) -> Self {
        Self(raw)
    }

    pub fn fd(&self) -> i32 {
        // SAFETY: self.0 在 Drop 之前一直有效
        unsafe { DNSServiceRefSockFD(self.0) }
    }

    /// 读取一条守护进程的回复并在当前线程调用回调；调用前需确认套接字可读，否则会阻塞
    pub fn process(&self) -> ErrorCode {
        // SAFETY: 同上；回调只把结果推进队列，不会重入释放本引用
        unsafe { DNSServiceProcessResult(self.0) }
    }
}

impl Drop for ServiceRef {
    fn drop(&mut self) {
        // SAFETY: 引用只在这里释放一次，释放后不再使用
        unsafe { DNSServiceRefDeallocate(self.0) }
    }
}

/// 回调里的 C 字符串；空指针当空串
pub unsafe fn string_at(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

/// 只取 IPv4：同网段都有 IPv4，链路本地 IPv6 还要带接口 scope 才连得上
pub unsafe fn ipv4_at(address: *const SockAddr) -> Option<IpAddr> {
    if address.is_null() || (*address).family != AF_INET {
        return None;
    }
    let inet = &*address.cast::<SockAddrIn>();
    Some(IpAddr::V4(Ipv4Addr::from(inet.addr)))
}
