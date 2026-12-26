//! 显式授权后才对已保存的账号执行只读验证，断言不包含任何账号或内容字段。
use bili_music_lib::{api::BiliApi, client::BiliClient};

/// 仅读取用户已有会话的登录状态、收藏夹列表与首个公开非空收藏夹的第一页，不下载媒体或改写凭据。
#[tokio::test]
#[ignore = "需显式授权使用本机已保存的账号访问B站只读接口"]
async fn read_only_account_and_public_favorites() {
    let Ok(client) = BiliClient::new() else {
        panic!("账号客户端初始化失败")
    };
    assert!(client.has_cookie().await, "未发现可用的本地登录会话");
    let api = BiliApi::new(client);
    let Ok(user) = api.get_user_info().await else {
        panic!("账号状态接口请求失败")
    };
    assert!(user.is_login && user.mid > 0, "本机登录会话已失效");
    let Ok(folders) = api.get_fav_folders(user.mid).await else {
        panic!("收藏夹列表接口请求失败")
    };
    let Some(public) = folders.iter().find(|f| !f.is_private && f.media_count > 0) else {
        panic!("登录状态和收藏夹列表可用，没有非空公开收藏夹可供验证")
    };
    let Ok(page) = api.get_fav_resources(public.id, 1).await else {
        panic!("公开收藏夹内容接口请求失败")
    };
    assert!(page.media_id == public.id, "收藏夹内容与选中项不一致");
}
