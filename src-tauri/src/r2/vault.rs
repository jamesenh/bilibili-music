//! R2 连接只在系统凭据库内保存一份，独立于播放偏好、B 站会话和诊断日志。

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::sync::Arc;

use super::R2Config;

/// 屏蔽原生错误和损坏记录中的原始内容，避免泄露密钥。
pub(super) struct VaultError;

/// 同步系统接口由阻塞线程池调用，回环测试使用独立的替身。
pub(super) trait Vault: Send + Sync {
    /// 没有保存过配置返回空值，系统拒绝访问时必须报错。
    fn read(&self) -> Result<Option<Vec<u8>>, VaultError>;
    /// 整体新增或替换已验证的连接，禁止先删除旧凭据。
    fn write(&self, data: &[u8]) -> Result<(), VaultError>;
    /// 删除当前记录，不存在也算成功。
    fn remove(&self) -> Result<(), VaultError>;
}

/// 仅正式桌面入口启用本机凭据库，其他平台沿用内存连接，绝不回退到明文文件。
pub(crate) fn system() -> Option<Arc<dyn Vault>> {
    #[cfg(any(target_os = "macos", windows))]
    return Some(Arc::new(System("com.bilimusic.desktop.r2")));
    #[cfg(not(any(target_os = "macos", windows)))]
    None
}

/// 同一用户的不同版本共用稳定的系统条目名，独立冒烟可注入不同名称。
#[cfg(any(target_os = "macos", windows))]
struct System(&'static str);

/// 按固定版本和字段顺序打包到一个凭据条目。验证通过的字段不含换行，最大长度低于 Windows 的 2560 字节限制。
pub(super) fn encode(config: &R2Config) -> Vec<u8> {
    [
        "1",
        &config.account_id,
        &config.bucket,
        &config.prefix,
        &config.access_key_id,
        &config.secret_access_key,
    ]
    .join("\n")
    .into_bytes()
}

/// 只解包当前版本，取出后仍走连接校验，不把格式错误或原始内容返回界面。
pub(super) fn decode(data: &[u8]) -> Result<R2Config, VaultError> {
    let fields: Vec<_> = std::str::from_utf8(data)
        .map_err(|_| VaultError)?
        .splitn(7, '\n')
        .collect();
    let ["1", account, bucket, prefix, access, secret] = fields.as_slice() else {
        return Err(VaultError);
    };
    Ok(R2Config {
        account_id: (*account).into(),
        bucket: (*bucket).into(),
        prefix: (*prefix).into(),
        access_key_id: (*access).into(),
        secret_access_key: (*secret).into(),
    })
}
