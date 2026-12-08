//! 用户名与密码校验、Argon2id 哈希与验证。

use std::sync::OnceLock;

use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};
use unicode_script::{Script, UnicodeScript};

const USERNAME_MAX: usize = 32;
const INVALID_HASH: &str = "!";

pub(crate) fn validate_username(value: &str) -> Result<(), &'static str> {
    let min_length = if value.is_ascii() { 3 } else { 2 };
    if !(min_length..=USERNAME_MAX).contains(&value.chars().count()) {
        return Err("用户名长度需为 3 到 32 个字符，含汉字时至少为 2 个字符");
    }
    let mut characters = value.chars();
    if !characters.next().is_some_and(is_username_alphanumeric) {
        return Err("用户名需以汉字、英文字母或数字开头");
    }
    if !characters.all(|character| {
        is_username_alphanumeric(character) || matches!(character, '.' | '-' | '_')
    }) {
        return Err("用户名只能包含汉字、英文字母、数字、点、连字符和下划线");
    }
    Ok(())
}

fn is_username_alphanumeric(character: char) -> bool {
    character.is_ascii_alphanumeric()
        || (character.is_alphabetic() && character.script() == Script::Han)
}

/// 密码不设长度限制：只拒绝全空白，避免空密码等价于无密码。
/// 请求体大小由 HTTP 层限制兜底，这里不做截断或上限裁剪。
pub(crate) fn validate_password(value: &str) -> Result<(), &'static str> {
    if value.trim().is_empty() {
        return Err("密码不能全部是空白字符");
    }
    Ok(())
}

pub(crate) fn hash(password: &str) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt)?;
    let salt = SaltString::encode_b64(&salt)?;
    let hash = Argon2::default().hash_password(password.as_bytes(), &salt)?;
    Ok(hash.to_string())
}

pub(crate) fn verify(password_hash: &str, password: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(password_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// 用户不存在时仍执行一次哈希验证，避免通过响应时间枚举用户名。
pub(crate) fn dummy_verify(password: &str) {
    let _ = verify(dummy_hash(), password);
}

fn dummy_hash() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| {
        let mut salt = [0u8; 16];
        if getrandom::fill(&mut salt).is_err() {
            return INVALID_HASH.to_owned();
        }
        let Ok(salt) = SaltString::encode_b64(&salt) else {
            return INVALID_HASH.to_owned();
        };
        match Argon2::default().hash_password(b"nasd-dummy-password", &salt) {
            Ok(hash) => hash.to_string(),
            Err(_) => INVALID_HASH.to_owned(),
        }
    })
}
