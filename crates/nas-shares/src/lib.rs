//! Samba 共享校验与 `rust-nas.conf` 渲染。
//!
//! 只做纯数据校验与模板生成：不读写系统文件、不执行 `testparm`。
//! 真正的写入、校验与 reload 由 `nas-privd` 完成。

use std::fmt::Write as _;

use nas_protocol::ShareSpec;

/// 允许作为共享根目录的路径。
pub const SHARE_ROOTS: [&str; 2] = ["/data/files", "/data/shares"];
/// Samba 保留或会覆盖内置行为的共享名。
pub const RESERVED_SHARES: [&str; 4] = ["global", "homes", "printers", "ipc$"];

/// 共享名：1–32 个字母、数字、点、下划线或连字符，不能以连字符开头，不能用保留名。
pub fn valid_share_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 32 || name.starts_with('-') {
        return false;
    }
    if !name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return false;
    }
    !RESERVED_SHARES
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(name))
}

/// 共享路径：绝对路径、无 `.`/`..`/空组件/尾随斜杠，必须位于允许根目录之下。
pub fn valid_share_path(path: &str) -> bool {
    if path.is_empty() || path.len() > 512 || !path.starts_with('/') {
        return false;
    }
    if path.bytes().any(|byte| {
        byte < 0x20 || byte == 0x7f || matches!(byte, b';' | b'#' | b'"' | b'\'' | b'\\')
    }) {
        return false;
    }
    let Some(rest) = SHARE_ROOTS.iter().find_map(|root| {
        path.strip_prefix(root)
            .and_then(|rest| rest.strip_prefix('/'))
    }) else {
        return false;
    };
    !rest.is_empty()
        && rest
            .split('/')
            .all(|component| !component.is_empty() && component != "." && component != "..")
}

/// Samba 创建掩码：四位八进制数，必须以 `0` 开头（例如 `0664`）。
pub fn valid_create_mask(mask: &str) -> bool {
    mask.len() == 4
        && mask.starts_with('0')
        && mask.bytes().all(|byte| (b'0'..=b'7').contains(&byte))
}

/// 校验一个共享配置，返回给用户看的错误说明。
pub fn validate(spec: &ShareSpec) -> Result<(), &'static str> {
    if !valid_share_name(&spec.name) {
        return Err("共享名只允许 1-32 个字母、数字、点、下划线或连字符，且不能使用保留名");
    }
    if !valid_share_path(&spec.path) {
        return Err("共享路径必须位于 /data/files 或 /data/shares 之下");
    }
    if !valid_create_mask(&spec.create_mask) {
        return Err("创建掩码必须是三位或四位八进制数");
    }
    if spec.valid_users.len() > 64 || spec.valid_groups.len() > 16 {
        return Err("允许用户或共享组数量超过上限");
    }
    if spec
        .valid_users
        .iter()
        .any(|user| !nas_users::valid_user_name(user))
    {
        return Err("允许用户列表包含无效的 Linux 用户名");
    }
    if spec
        .valid_groups
        .iter()
        .any(|group| !nas_users::valid_managed_group_name(group))
    {
        return Err("允许组必须是 nas-smb- 开头的共享组");
    }
    if spec.valid_users.is_empty() && spec.valid_groups.is_empty() {
        return Err("至少指定一个允许用户或共享组");
    }
    Ok(())
}

/// 渲染受控配置文件。输入应先通过 [`validate`]，并按键名排序以保证幂等。
pub fn render_config(shares: &[ShareSpec]) -> String {
    let mut output = String::from(
        "# 由 Rust NAS 生成，请勿手工编辑。\n\
         # 由 /etc/samba/smb.conf 的 include 引入。\n",
    );
    for share in shares {
        let _ = write!(output, "\n[{}]\n", share.name);
        let _ = writeln!(output, "   path = {}", share.path);
        let _ = writeln!(output, "   read only = {}", yes_no(share.read_only));
        let _ = writeln!(output, "   browseable = {}", yes_no(share.browseable));
        let _ = writeln!(output, "   create mask = {}", share.create_mask);
        let mut members = share.valid_users.clone();
        members.extend(share.valid_groups.iter().map(|group| format!("+{group}")));
        let _ = writeln!(output, "   valid users = {}", members.join(", "));
    }
    output
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn share(name: &str, path: &str) -> ShareSpec {
        ShareSpec {
            name: name.to_owned(),
            path: path.to_owned(),
            read_only: true,
            valid_users: Vec::new(),
            valid_groups: Vec::new(),
            create_mask: "0664".to_owned(),
            browseable: true,
        }
    }

    #[test]
    fn share_names_reject_reserved_and_unsafe_values() {
        for name in ["media", "Backup-2026", "a.b_c"] {
            assert!(valid_share_name(name), "{name}");
        }
        for name in [
            "", "global", "HOMES", "printers", "-bad", "a b", "a/b", "a;b",
        ] {
            assert!(!valid_share_name(name), "{name}");
        }
        assert!(!valid_share_name(&"a".repeat(33)));
    }

    #[test]
    fn share_paths_stay_inside_allowed_roots() {
        for path in [
            "/data/files/media",
            "/data/shares/team/2026",
            "/data/files/a b",
        ] {
            assert!(valid_share_path(path), "{path}");
        }
        for path in [
            "/",
            "/data",
            "/data/files",
            "/etc",
            "/data/files/../etc",
            "/data/files/./x",
            "/data/files//x",
            "/data/files/x/",
            "data/files/x",
            "/data/files/x;reboot",
            "/data/files/x#y",
        ] {
            assert!(!valid_share_path(path), "{path}");
        }
    }

    #[test]
    fn masks_and_member_names_are_validated() {
        assert!(valid_create_mask("0664"));
        assert!(valid_create_mask("0775"));
        assert!(!valid_create_mask("0684"));
        assert!(!valid_create_mask("775"));
        assert!(!valid_create_mask("064"));
        assert!(!valid_create_mask("abcd"));

        let mut spec = share("media", "/data/files/media");
        spec.valid_users = vec!["alice".to_owned()];
        spec.valid_groups = vec!["nas-smb-media".to_owned()];
        assert!(validate(&spec).is_ok());

        spec.valid_users = vec!["root".to_owned()];
        assert!(validate(&spec).is_err());
        spec.valid_users.clear();
        spec.valid_groups.clear();
        assert!(validate(&spec).is_err());
        spec.path = "/etc".to_owned();
        assert!(validate(&spec).is_err());
        spec.path = "/data/files/media".to_owned();
        spec.create_mask = "0688".to_owned();
        assert!(validate(&spec).is_err());
    }

    #[test]
    fn config_rendering_is_deterministic() {
        let mut media = share("media", "/data/files/media");
        media.read_only = false;
        media.valid_users = vec!["alice".to_owned(), "bob".to_owned()];
        let mut docs = share("docs", "/data/shares/docs");
        docs.valid_users = vec!["alice".to_owned()];
        docs.valid_groups = vec!["nas-smb-media".to_owned()];
        docs.create_mask = "0644".to_owned();

        let rendered = render_config(&[media.clone(), docs.clone()]);
        let expected = "\
# 由 Rust NAS 生成，请勿手工编辑。
# 由 /etc/samba/smb.conf 的 include 引入。

[media]
   path = /data/files/media
   read only = no
   browseable = yes
   create mask = 0664
   valid users = alice, bob

[docs]
   path = /data/shares/docs
   read only = yes
   browseable = yes
   create mask = 0644
   valid users = alice, +nas-smb-media
";
        assert_eq!(rendered, expected);
        assert_eq!(rendered, render_config(&[media.clone(), docs.clone()]));
    }
}
