//! One generic-password entry, so an update never mixes two sets of credentials.
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use tingkey::asr::Keys;

const SERVICE: &str = "local.tingkey.TingKey.asr";
const ACCOUNT: &str = "volcengine";
const NOT_FOUND: i32 = -25300;
const READ_ERROR: &str = "无法读取钥匙串，请检查访问权限";
pub fn load() -> Result<Option<Keys>, &'static str> {
    match get_generic_password(SERVICE, ACCOUNT) {
        Ok(bytes) => {
            let (app_id, secret): (String, String) =
                serde_json::from_slice(&bytes).map_err(|_| READ_ERROR)?;
            let keys = Keys { app_id, secret };
            if !keys.valid() {
                return Err("钥匙串中的密钥无效，请重新填写");
            }
            Ok(Some(keys))
        }
        Err(e) if e.code() == NOT_FOUND => Ok(None),
        Err(_) => Err(READ_ERROR),
    }
}
pub fn save(keys: &Keys) -> Result<(), String> {
    if !keys.valid() {
        return Err("请输入有效的密钥，不要包含空格或换行。".into());
    }
    let bytes = serde_json::to_vec(&(&keys.app_id, &keys.secret)).map_err(|_| "密钥格式错误")?;
    set_generic_password(SERVICE, ACCOUNT, &bytes).map_err(|_| "无法保存到登录钥匙串".into())
}
pub fn clear() -> Result<(), String> {
    match delete_generic_password(SERVICE, ACCOUNT) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == NOT_FOUND => Ok(()),
        Err(_) => Err("无法移除钥匙串中的凭据".into()),
    }
}
