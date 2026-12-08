//! Linux 系统用户与 Samba 账号的校验与只读解析。
//!
//! 这里只处理纯数据：不读取系统文件、不执行命令，供 API、特权助手和测试共用。

use std::collections::BTreeMap;

pub const MANAGED_COMMENT: &str = "Rust NAS SMB account";
pub const NOLOGIN: &str = "/usr/bin/nologin";
pub const MANAGED_GROUP_PREFIX: &str = "nas-smb-";

/// 禁止通过面板创建或修改的账号名。
pub const RESERVED_USERS: [&str; 12] = [
    "root",
    "nobody",
    "nasd",
    "nas-privd",
    "daemon",
    "bin",
    "sys",
    "sync",
    "halt",
    "shutdown",
    "mail",
    "operator",
];

/// 禁止作为共享访问组的系统组。
pub const RESERVED_GROUPS: [&str; 5] = ["root", "nasd", "nas-privd", "shadow", "systemd-journal"];

/// Linux 用户名：小写字母或下划线开头，后续为小写字母、数字、`_`、`-`，最长 32。
pub fn valid_user_name(name: &str) -> bool {
    valid_account_name(name) && !RESERVED_USERS.contains(&name)
}

/// Linux 组名规则与用户名一致，但保留组单独限制。
pub fn valid_group_name(name: &str) -> bool {
    valid_account_name(name) && !RESERVED_GROUPS.contains(&name)
}

pub fn valid_managed_group_name(name: &str) -> bool {
    valid_group_name(name)
        && name
            .strip_prefix(MANAGED_GROUP_PREFIX)
            .is_some_and(valid_account_name)
}

fn valid_account_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 32 {
        return false;
    }
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first == '_') {
        return false;
    }
    characters.all(|character| {
        character.is_ascii_lowercase()
            || character.is_ascii_digit()
            || matches!(character, '_' | '-')
    })
}

/// SMB 密码：8–128 个字符，不允许 NUL、换行和回车（它们会破坏 stdin 协议）。
pub fn valid_password(password: &str) -> bool {
    let length = password.chars().count();
    (8..=128).contains(&length) && !password.chars().any(char::is_control)
}

/// `/etc/passwd` 中的普通用户。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinuxUser {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: String,
    pub shell: String,
    pub comment: String,
}

impl LinuxUser {
    pub fn managed(&self) -> bool {
        self.comment == MANAGED_COMMENT && self.shell == NOLOGIN && valid_user_name(&self.name)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct LocalGroup {
    pub name: String,
    pub gid: u32,
    pub members: Vec<String>,
}

pub fn parse_group(data: &str) -> Vec<LocalGroup> {
    data.lines()
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?.to_owned();
            let gid = fields.nth(1)?.parse().ok()?;
            let members = fields
                .next()?
                .split(',')
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect();
            Some(LocalGroup { name, gid, members })
        })
        .collect()
}

/// 解析 `/etc/passwd`，只保留 UID 1000–60000 的普通用户。
pub fn parse_passwd(data: &str) -> Vec<LinuxUser> {
    data.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(':').collect();
            if fields.len() < 7 {
                return None;
            }
            let uid: u32 = fields[2].parse().ok()?;
            if !(1000..=60000).contains(&uid) {
                return None;
            }
            Some(LinuxUser {
                name: fields[0].to_owned(),
                uid,
                gid: fields[3].parse().ok()?,
                home: fields[5].to_owned(),
                shell: fields[6].to_owned(),
                comment: fields[4].to_owned(),
            })
        })
        .collect()
}

/// 解析 `/etc/shadow` 的锁定状态：口令字段以 `!` 或 `*` 开头视为锁定。
pub fn parse_shadow_locked(data: &str) -> BTreeMap<String, bool> {
    data.lines()
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            let password = fields.next()?;
            if name.is_empty() {
                return None;
            }
            let locked = password.starts_with('!') || password.starts_with('*');
            Some((name.to_owned(), locked))
        })
        .collect()
}

/// 解析 `pdbedit -L -v` 的账号与禁用标记：`Account Flags` 含 `D` 表示禁用。
pub fn parse_pdbedit_flags(data: &str) -> BTreeMap<String, bool> {
    let mut users = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in data.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("Unix username:") {
            let name = value.trim();
            if !name.is_empty() {
                users.insert(name.to_owned(), false);
                current = Some(name.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("Account Flags:")
            && let Some(name) = &current
        {
            users.insert(name.clone(), value.contains('D'));
        }
    }
    users
}

/// 解析 `pdbedit -L` 的输出，返回 Samba 账号名。
pub fn parse_pdbedit(data: &str) -> Vec<String> {
    data.lines()
        .filter_map(|line| {
            let name = line.split(':').next()?.trim();
            (!name.is_empty()).then(|| name.to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_names_follow_the_agreed_rule_and_reject_reserved_accounts() {
        for name in ["alice", "_svc", "media-user", "a1"] {
            assert!(valid_user_name(name), "{name}");
        }
        for name in [
            "Alice",
            "1alice",
            "alice!",
            "alice/bob",
            "",
            "root",
            "nasd",
            "-bad",
        ] {
            assert!(!valid_user_name(name), "{name}");
        }
        assert!(!valid_user_name(&"a".repeat(33)));
    }

    #[test]
    fn group_names_share_the_rule_but_allow_non_reserved_system_groups() {
        assert!(valid_group_name("media"));
        assert!(!valid_group_name("root"));
        assert!(!valid_group_name("shadow"));
    }

    #[test]
    fn passwords_reject_short_values_and_line_breaks() {
        assert!(valid_password("correct-horse"));
        assert!(!valid_password("short"));
        assert!(!valid_password("line\nbreak-123"));
        assert!(!valid_password(&"a".repeat(129)));
    }

    #[test]
    fn passwd_parsing_keeps_regular_users_only() {
        let data = "root:x:0:0::/root:/bin/bash\n\
                    nasd:x:968:968::/var/lib/rust-nas:/usr/sbin/nologin\n\
                    alice:x:1000:1000::/home/alice:/usr/sbin/nologin\n";
        let users = parse_passwd(data);
        assert_eq!(users.len(), 1);
        assert_eq!(users[0].name, "alice");
        assert_eq!(users[0].uid, 1000);
        assert_eq!(users[0].shell, "/usr/sbin/nologin");
    }

    #[test]
    fn account_marker_and_shell_are_both_required_for_management() {
        let data = "media:x:1234:1234:Rust NAS SMB account:/home/media:/usr/bin/nologin\n\
                    admin:x:1235:1235:Rust NAS SMB account:/home/admin:/usr/bin/bash\n\
                    local:x:1236:1236::/home/local:/usr/bin/nologin\n";
        let users = parse_passwd(data);
        assert_eq!(users.iter().filter(|user| user.managed()).count(), 1);
        assert!(users[0].managed());
        assert!(valid_managed_group_name("nas-smb-media"));
        assert!(!valid_managed_group_name("wheel"));
        let groups = parse_group("nas-smb-media:x:1400:media,guest\nusers:x:984:\n");
        assert_eq!(groups[0].gid, 1400);
        assert_eq!(groups[0].members, ["media", "guest"]);
    }

    #[test]
    fn shadow_and_pdbedit_parsing_are_tolerant() {
        let shadow = "root:!:19000::::::\n\
                      alice:!:19000:0:99999:7:::\n\
                      bob:$6$hash:19000:0:99999:7:::\n";
        let locked = parse_shadow_locked(shadow);
        assert_eq!(locked.get("root"), Some(&true));
        assert_eq!(locked.get("alice"), Some(&true));
        assert_eq!(locked.get("bob"), Some(&false));

        let pdbedit = "alice:1000:Alice\n\nbob:1001:Bob\n";
        assert_eq!(parse_pdbedit(pdbedit), vec!["alice", "bob"]);

        let verbose = "Unix username:        alice\n\
                       Account Flags:        [DU         ]\n\
                       Unix username:        bob\n\
                       Account Flags:        [U          ]\n";
        let flags = parse_pdbedit_flags(verbose);
        assert_eq!(flags.get("alice"), Some(&true));
        assert_eq!(flags.get("bob"), Some(&false));
    }
}
