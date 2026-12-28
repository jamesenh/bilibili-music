//! 使用 Windows 凭据管理器的本机通用凭据，按当前登录用户隔离。

use std::ffi::c_void;
use std::ptr::null_mut;

use super::{System, Vault, VaultError};

/// 通用凭据类型，系统按不透明字节保存数据。
const GENERIC: u32 = 1;
/// 只在当前电脑上跨登录会话保留。
const LOCAL_MACHINE: u32 = 2;

/// 对应 Windows SDK 的 CREDENTIALW，必须保持字段顺序和 FILETIME 的四字节对齐。
#[repr(C)]
struct Credential {
    /// 保留标志。
    flags: u32,
    /// 通用凭据类型。
    kind: u32,
    /// 以零结尾的条目名称。
    target: *mut u16,
    /// 可选说明。
    comment: *mut u16,
    /// 系统维护的最后写入时间。
    written: [u32; 2],
    /// 数据字节数。
    len: u32,
    /// 连接记录的二进制内容。
    data: *mut u8,
    /// 持久化范围。
    persist: u32,
    /// 附加属性数量。
    count: u32,
    /// 附加属性数组，本应用不使用。
    attributes: *mut c_void,
    /// 可选别名。
    alias: *mut u16,
    /// 可选用户名，真实账号仅保存在数据中。
    user: *mut u16,
}

#[link(name = "advapi32")]
extern "system" {
    /// 读取当前用户的指定通用凭据。
    fn CredReadW(name: *const u16, kind: u32, flags: u32, output: *mut *mut Credential) -> i32;
    /// 新建或替换当前用户的指定凭据。
    fn CredWriteW(value: *const Credential, flags: u32) -> i32;
    /// 按名称和类型删除指定条目。
    fn CredDeleteW(name: *const u16, kind: u32, flags: u32) -> i32;
    /// 一次性释放读取结果及其内嵌数据。
    fn CredFree(buffer: *mut c_void);
}

impl System {
    /// 供宽字符系统调用使用，结尾必须包含空字符。
    fn target(&self) -> Vec<u16> {
        self.0.encode_utf16().chain([0]).collect()
    }
}

/// 仅将 ERROR_NOT_FOUND 解释为未配置。
fn missing() -> bool {
    std::io::Error::last_os_error().raw_os_error() == Some(1168)
}

impl Vault for System {
    /// 读取并复制凭据，释放前验证缓冲区指针和系统长度上限。
    fn read(&self) -> Result<Option<Vec<u8>>, VaultError> {
        let mut item = null_mut();
        let target = self.target();
        // 名称在调用期间有效，只有成功返回后才读取条目，所有分支共用一次释放。
        unsafe {
            if CredReadW(target.as_ptr(), GENERIC, 0, &mut item) == 0 {
                return missing().then_some(None).ok_or(VaultError);
            }
            let record = item.as_ref().ok_or(VaultError)?;
            let result = if !record.data.is_null() && (1..=2560).contains(&record.len) {
                Ok(Some(
                    std::slice::from_raw_parts(record.data, record.len as usize).to_vec(),
                ))
            } else {
                Err(VaultError)
            };
            CredFree(item.cast());
            result
        }
    }

    /// 只使用当前登录用户的本机存储，不请求跨设备漫游。
    fn write(&self, data: &[u8]) -> Result<(), VaultError> {
        let mut target = self.target();
        // CREDENTIALW 的可选字段均为数值或裸指针，零初始化即表示不指定；系统只读取输入缓冲区。
        let mut record: Credential = unsafe { std::mem::zeroed() };
        record.kind = GENERIC;
        record.target = target.as_mut_ptr();
        record.persist = LOCAL_MACHINE;
        record.len = data.len() as u32;
        record.data = data.as_ptr().cast_mut();
        (unsafe { CredWriteW(&record, 0) } != 0)
            .then_some(())
            .ok_or(VaultError)
    }

    /// 已删除的条目无需再次删除。
    fn remove(&self) -> Result<(), VaultError> {
        let target = self.target();
        // 调用期间保留完整的宽字符名称，失败后立即检查系统错误。
        (unsafe { CredDeleteW(target.as_ptr(), GENERIC, 0) } != 0 || missing())
            .then_some(())
            .ok_or(VaultError)
    }
}
