//! 服务注册：持有期间 mDNSResponder 代为应答查询，释放即注销

use std::ffi::CString;
use std::ptr;

use crate::ffi::{self, ServiceRef};
use crate::txt;

pub struct Registration {
    _service: ServiceRef,
}

impl Registration {
    /// 注册到所有接口、`local.` 域和本机主机名；实例名冲突时由系统自动改名。
    /// 不读取注册结果：参数错误会在调用时同步返回，之后的确认消息只是通知
    pub fn new(
        instance: &str,
        regtype: &str,
        port: u16,
        entries: &[(&str, &str)],
    ) -> Result<Self, String> {
        let record = txt::encode(entries)?;
        let instance = CString::new(instance).map_err(|error| error.to_string())?;
        let regtype = CString::new(regtype).map_err(|error| error.to_string())?;
        let mut raw = ptr::null_mut();
        // SAFETY: 所有指针在调用期间有效；record 长度已在 encode 里限制在 u16 内
        let code = unsafe {
            ffi::DNSServiceRegister(
                &mut raw,
                0,
                0,
                instance.as_ptr(),
                regtype.as_ptr(),
                c"local.".as_ptr(),
                ptr::null(),
                port.to_be(),
                record.len() as u16,
                record.as_ptr().cast(),
                None,
                ptr::null_mut(),
            )
        };
        if code != ffi::NO_ERROR || raw.is_null() {
            return Err(format!("DNSServiceRegister failed: {code}"));
        }
        // SAFETY: raw 刚由 DNSServiceRegister 成功创建
        Ok(Self {
            _service: unsafe { ServiceRef::from_raw(raw) },
        })
    }
}
