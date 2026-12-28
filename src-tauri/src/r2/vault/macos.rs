//! 通过系统钥匙串的通用密码接口保存 R2 连接，不把密钥传给子进程或命令行。

use std::ffi::{c_char, c_void};
use std::ptr::{null, null_mut};

use super::{System, Vault, VaultError};

/// 固定账户标签，真实的账户和桶信息与密钥一起存入密码数据。
const ACCOUNT: &[u8] = b"BiliMusic R2";
/// 只有条目不存在才可视作未配置，用户拒绝访问或钥匙串锁定必须报错。
const NOT_FOUND: i32 = -25300;

#[link(name = "Security", kind = "framework")]
extern "C" {
    /// 按服务和账户查找通用密码，数据和条目引用都由调用方负责释放。
    fn SecKeychainFindGenericPassword(
        chain: *const c_void,
        slen: u32,
        service: *const c_char,
        alen: u32,
        account: *const c_char,
        len: *mut u32,
        data: *mut *mut c_void,
        item: *mut *mut c_void,
    ) -> i32;
    /// 写入当前用户的默认钥匙串。
    fn SecKeychainAddGenericPassword(
        chain: *const c_void,
        slen: u32,
        service: *const c_char,
        alen: u32,
        account: *const c_char,
        len: u32,
        data: *const c_void,
        item: *mut *mut c_void,
    ) -> i32;
    /// 在原条目上更新数据，保留原有访问控制。
    fn SecKeychainItemModifyAttributesAndData(
        item: *mut c_void,
        attrs: *const c_void,
        len: u32,
        data: *const c_void,
    ) -> i32;
    /// 释放查询接口分配的密码缓冲区。
    fn SecKeychainItemFreeContent(attrs: *mut c_void, data: *mut c_void) -> i32;
    /// 移除指定的通用密码条目。
    fn SecKeychainItemDelete(item: *mut c_void) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    /// 释放查询取得的钥匙串对象引用。
    fn CFRelease(item: *const c_void);
}

impl System {
    /// 更新和删除仅需要条目引用，不向系统申请读取旧密码。
    fn find(&self, len: *mut u32, data: *mut *mut c_void, item: *mut *mut c_void) -> i32 {
        // 三个输出参数均来自本模块的局部变量地址；不请求的输出传空指针。
        unsafe {
            SecKeychainFindGenericPassword(
                null(),
                self.0.len() as u32,
                self.0.as_ptr().cast(),
                ACCOUNT.len() as u32,
                ACCOUNT.as_ptr().cast(),
                len,
                data,
                item,
            )
        }
    }

    /// 先尝试原位修改，只有确实不存在才新建。空值表示仅删除本机记录。
    fn update(&self, value: Option<&[u8]>) -> Result<(), VaultError> {
        let mut item = null_mut();
        let found = self.find(null_mut(), null_mut(), &mut item);
        // 系统返回成功时才解引用条目，结束后释放一次；写入缓冲区在同步调用期间保持有效。
        let result = unsafe {
            match (found, value) {
                (NOT_FOUND, None) => return Ok(()),
                (NOT_FOUND, Some(bytes)) => SecKeychainAddGenericPassword(
                    null(),
                    self.0.len() as u32,
                    self.0.as_ptr().cast(),
                    ACCOUNT.len() as u32,
                    ACCOUNT.as_ptr().cast(),
                    bytes.len() as u32,
                    bytes.as_ptr().cast(),
                    null_mut(),
                ),
                (0, data) if !item.is_null() => {
                    let status = match data {
                        Some(bytes) => SecKeychainItemModifyAttributesAndData(
                            item,
                            null(),
                            bytes.len() as u32,
                            bytes.as_ptr().cast(),
                        ),
                        None => SecKeychainItemDelete(item),
                    };
                    CFRelease(item);
                    status
                }
                _ => return Err(VaultError),
            }
        };
        (result == 0).then_some(()).ok_or(VaultError)
    }
}

impl Vault for System {
    /// 复制系统返回的数据后立即归还缓冲区，未找到与拒绝访问分开处理。
    fn read(&self) -> Result<Option<Vec<u8>>, VaultError> {
        let mut len = 0;
        let mut data = null_mut();
        match self.find(&mut len, &mut data, null_mut()) {
            NOT_FOUND => Ok(None),
            0 if !data.is_null() => unsafe {
                let bytes = std::slice::from_raw_parts(data.cast::<u8>(), len as usize).to_vec();
                SecKeychainItemFreeContent(null_mut(), data);
                Ok(Some(bytes))
            },
            _ => Err(VaultError),
        }
    }

    /// 仅保存验证成功的连接。
    fn write(&self, data: &[u8]) -> Result<(), VaultError> {
        self.update(Some(data))
    }

    /// 手动断开时清除此应用的条目。
    fn remove(&self) -> Result<(), VaultError> {
        self.update(None)
    }
}
