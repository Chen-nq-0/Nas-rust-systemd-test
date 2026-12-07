//! 管理员密码的校验、Argon2id 哈希与验证。

use std::sync::OnceLock;

use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};

const USERNAME_MIN: usize = 3;
const USERNAME_MAX: usize = 32;
const PASSWORD_MIN: usize = 10;
const PASSWORD_MAX: usize = 128;
const INVALID_HASH: &str = "!";

pub(crate) fn validate_username(value: &str) -> Result<(), &'static str> {
    let length = value.chars().count();
    if !(USERNAME_MIN..=USERNAME_MAX).contains(&length) {
        return Err("用户名长度需为 3 到 32 个字符");
    }
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return Err("用户名不能为空");
    };
    if !first.is_ascii_alphanumeric() {
        return Err("用户名需以字母或数字开头");
    }
    if !chars
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_'))
    {
        return Err("用户名只能包含字母、数字、点、连字符和下划线");
    }
    Ok(())
}

pub(crate) fn validate_password(value: &str) -> Result<(), &'static str> {
    let length = value.chars().count();
    if !(PASSWORD_MIN..=PASSWORD_MAX).contains(&length) {
        return Err("密码长度需为 10 到 128 个字符");
    }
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
