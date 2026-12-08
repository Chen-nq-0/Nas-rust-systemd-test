//! Samba 配置事务与共享根 ACL。
//!
//! 候选配置必须在完整 smb.conf 中通过 `testparm`，失败时旧 include 完全保留。
//! ACL 只作用于已配置共享的根目录，非递归，并要求目录由 root 拥有且不可被组/其他用户改名。

use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

use nas_protocol::{
    AclPrincipal, SetShareAclRequest, ShareAcl, ShareSpec,
    privd::{PrivdErrorCode, PrivdResponse},
};

use crate::{invalid_request, operation_failed, run_command};

const SMB_CONF: &str = "/etc/samba/smb.conf";
const MANAGED: &str = "/etc/samba/rust-nas.conf";
const MANAGED_BACKUP: &str = "/etc/samba/rust-nas.conf.bak";
const INCLUDE_LINE: &str = "include = /etc/samba/rust-nas.conf";
const TESTPARM: &str = "/usr/bin/testparm";
const SMBCONTROL: &str = "/usr/bin/smbcontrol";
const GETFACL: &str = "/usr/bin/getfacl";
const SETFACL: &str = "/usr/bin/setfacl";

fn reply_error(code: PrivdErrorCode, message: impl Into<String>) -> PrivdResponse {
    PrivdResponse::Error {
        code,
        message: message.into(),
    }
}

/// 解析受控 include，供账号/组引用检查使用。
pub(crate) fn managed_shares() -> Result<Vec<ShareSpec>, String> {
    let data = match fs::read_to_string(MANAGED) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("无法读取受控共享配置：{error}")),
    };
    let mut shares: Vec<ShareSpec> = Vec::new();
    let mut current: Option<ShareSpec> = None;
    for line in data.lines() {
        let line = line.trim();
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            if let Some(share) = current.take() {
                shares.push(share);
            }
            current = Some(ShareSpec {
                name: name.to_owned(),
                path: String::new(),
                read_only: true,
                valid_users: Vec::new(),
                valid_groups: Vec::new(),
                create_mask: "0664".to_owned(),
                browseable: true,
            });
        } else if let Some((key, value)) = line.split_once('=') {
            let Some(share) = current.as_mut() else {
                continue;
            };
            match key.trim() {
                "path" => share.path = value.trim().to_owned(),
                "read only" => share.read_only = value.trim() == "yes",
                "browseable" => share.browseable = value.trim() == "yes",
                "create mask" => share.create_mask = value.trim().to_owned(),
                "valid users" => {
                    for entry in value.split(',') {
                        let entry = entry.trim();
                        if let Some(group) = entry.strip_prefix('+') {
                            if !group.is_empty() {
                                share.valid_groups.push(group.to_owned());
                            }
                        } else if !entry.is_empty() {
                            share.valid_users.push(entry.to_owned());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(share) = current.take() {
        shares.push(share);
    }
    Ok(shares)
}

fn config_is_safe(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("无法检查 {}：{error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!("{} 必须是普通文件", path.display()));
    }
    if metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
        return Err(format!(
            "{} 必须由 root 拥有且不可被组/其他用户写入",
            path.display()
        ));
    }
    Ok(())
}

fn restore_managed() -> Result<(), String> {
    if Path::new(MANAGED_BACKUP).exists() {
        fs::copy(MANAGED_BACKUP, MANAGED)
            .map(|_| ())
            .map_err(|error| format!("无法恢复旧共享配置：{error}"))
    } else {
        match fs::remove_file(MANAGED) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("无法移除候选共享配置：{error}")),
        }
    }
}

async fn reload_samba() -> Result<bool, String> {
    let state = crate::samba::samba_service_state().await?;
    if state.1 != "active" {
        return Ok(false);
    }
    let output = run_command(SMBCONTROL, &["smbd", "reload-config"], None).await?;
    if output.success {
        Ok(true)
    } else {
        Err("Samba 重新加载失败".to_owned())
    }
}

pub(crate) async fn write_shares(shares: &[ShareSpec]) -> PrivdResponse {
    for share in shares {
        if let Err(message) = nas_shares::validate(share) {
            return invalid_request(message);
        }
    }
    let mut ordered = shares.to_vec();
    ordered.sort_by(|left, right| left.name.cmp(&right.name));
    let rendered = nas_shares::render_config(&ordered);

    let main = match fs::read_to_string(SMB_CONF) {
        Ok(main) => main,
        Err(error) => return operation_failed(format!("无法读取 Samba 主配置：{error}")),
    };
    if main
        .lines()
        .filter(|line| line.trim() == INCLUDE_LINE)
        .count()
        != 1
    {
        return operation_failed("Samba 主配置必须恰好包含一条受控 include".to_owned());
    }
    if let Err(error) = config_is_safe(Path::new(SMB_CONF)) {
        return operation_failed(error);
    }

    let stamp = std::process::id();
    let candidate_include = PathBuf::from(format!("/etc/samba/.rust-nas.conf.candidate-{stamp}"));
    let candidate_main = PathBuf::from(format!("/etc/samba/.smb.conf.candidate-{stamp}"));
    let cleanup = |paths: [&Path; 2]| {
        for path in paths {
            let _ = fs::remove_file(path);
        }
    };
    if let Err(error) = fs::write(&candidate_include, rendered) {
        cleanup([&candidate_include, &candidate_main]);
        return operation_failed(format!("无法写入候选共享配置：{error}"));
    }
    let _ = fs::set_permissions(&candidate_include, fs::Permissions::from_mode(0o644));
    let candidate_text = main.replace(
        INCLUDE_LINE,
        &format!("include = {}", candidate_include.display()),
    );
    if let Err(error) = fs::write(&candidate_main, candidate_text) {
        cleanup([&candidate_include, &candidate_main]);
        return operation_failed(format!("无法写入候选主配置：{error}"));
    }
    let _ = fs::set_permissions(&candidate_main, fs::Permissions::from_mode(0o644));

    let candidate_main_arg = candidate_main.to_string_lossy().into_owned();
    match run_command(TESTPARM, &["-s", &candidate_main_arg], None).await {
        Ok(output) if output.success => {}
        Ok(output) => {
            cleanup([&candidate_include, &candidate_main]);
            let detail = if output.stderr.is_empty() {
                output.stdout
            } else {
                output.stderr
            };
            return reply_error(
                PrivdErrorCode::ConfigInvalid,
                format!("配置校验失败：{detail}"),
            );
        }
        Err(error) => {
            cleanup([&candidate_include, &candidate_main]);
            return operation_failed(error);
        }
    }

    if Path::new(MANAGED).exists()
        && let Err(error) = fs::copy(MANAGED, MANAGED_BACKUP)
    {
        cleanup([&candidate_include, &candidate_main]);
        return operation_failed(format!("无法备份旧共享配置：{error}"));
    }
    if let Err(error) = fs::rename(&candidate_include, MANAGED) {
        cleanup([&candidate_include, &candidate_main]);
        return operation_failed(format!("无法替换共享配置：{error}"));
    }
    let _ = fs::remove_file(&candidate_main);

    match reload_samba().await {
        Ok(_) => {}
        Err(error) => {
            if let Err(restore_error) = restore_managed() {
                return reply_error(
                    PrivdErrorCode::ApplyUncertain,
                    format!("{error}；{restore_error}"),
                );
            }
            return match reload_samba().await {
                Ok(_) => operation_failed(format!("{error}，已恢复旧配置")),
                Err(second) => reply_error(
                    PrivdErrorCode::ApplyUncertain,
                    format!("{error}；恢复后重新加载失败：{second}"),
                ),
            };
        }
    }
    tracing::info!(
        count = ordered.len(),
        action = "share.write",
        outcome = "success",
        "共享配置已应用"
    );
    PrivdResponse::SharesWritten {
        count: ordered.len() as u32,
    }
}

fn validate_acl_entry(entry: &SetShareAclRequest) -> Result<(), String> {
    if !nas_users::valid_user_name(&entry.name) && !nas_users::valid_managed_group_name(&entry.name)
    {
        return Err("ACL 主体名称无效".to_owned());
    }
    if let Some(permissions) = &entry.permissions {
        // 同时接受 `rwx` 与 POSIX 常见的 `r-x` 形式，`-` 只作占位、不计入权限位。
        let granted: Vec<char> = permissions
            .chars()
            .filter(|character| *character != '-')
            .collect();
        if permissions.is_empty()
            || permissions.len() > 3
            || !permissions
                .chars()
                .all(|character| matches!(character, 'r' | 'w' | 'x' | '-'))
            || granted
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<char>>()
                .len()
                != granted.len()
        {
            return Err("ACL 权限必须是 rwx 的不重复子集（允许 - 占位）".to_owned());
        }
    }
    Ok(())
}

async fn acl_snapshot(path: &Path) -> PrivdResponse {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => return operation_failed(format!("无法读取共享目录：{error}")),
    };
    let target = path.to_string_lossy().into_owned();
    match run_command(GETFACL, &["-cp", &target], None).await {
        Ok(output) if output.success => PrivdResponse::ShareAcl {
            acl: ShareAcl {
                uid: metadata.uid(),
                gid: metadata.gid(),
                mode: metadata.mode() & 0o7777,
                entries: output.stdout,
            },
        },
        Ok(_) => operation_failed("无法读取共享目录 ACL".to_owned()),
        Err(error) => operation_failed(error),
    }
}

fn acl_contains(entries: &str, kind: AclPrincipal, name: &str) -> bool {
    let prefix = match kind {
        AclPrincipal::User => format!("user:{name}:"),
        AclPrincipal::Group => format!("group:{name}:"),
    };
    entries
        .lines()
        .any(|line| line.trim_start().starts_with(&prefix))
}

pub(crate) async fn share_acl(path: &str, entry: Option<SetShareAclRequest>) -> PrivdResponse {
    if !nas_shares::valid_share_path(path) {
        return invalid_request("共享路径无效");
    }
    let shares = match managed_shares() {
        Ok(shares) => shares,
        Err(error) => return operation_failed(error),
    };
    if !shares.iter().any(|share| share.path == path) {
        return invalid_request("只能管理已配置共享的根目录");
    }
    let target = Path::new(path);
    let metadata = match fs::symlink_metadata(target) {
        Ok(metadata) => metadata,
        Err(_) => return invalid_request("共享目录不存在"),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return invalid_request("共享根必须是真实目录");
    }
    if metadata.uid() != 0 {
        return invalid_request("共享根必须由 root 拥有");
    }
    // ACL mask 会反映到 stat 的组权限位，因此这里只拒绝“其他用户可写”，
    // 并要求所有祖先目录由 root 拥有且不可被组/其他用户改名。
    if metadata.mode() & 0o002 != 0 {
        return invalid_request("共享根不能允许其他用户写入");
    }
    let mut ancestor = target.parent();
    while let Some(directory) = ancestor {
        let info = match fs::symlink_metadata(directory) {
            Ok(info) => info,
            Err(error) => return operation_failed(format!("无法检查祖先目录：{error}")),
        };
        if info.uid() != 0 || info.mode() & 0o022 != 0 {
            return invalid_request("共享根的祖先目录必须由 root 拥有且不可被组/其他用户写入");
        }
        if directory == Path::new("/data/shares") {
            break;
        }
        ancestor = directory.parent();
    }

    if let Some(entry) = entry {
        if let Err(message) = validate_acl_entry(&entry) {
            return invalid_request(&message);
        }
        match entry.kind {
            AclPrincipal::User => {
                if let Err(error) = crate::samba::managed_user(&entry.name) {
                    return error;
                }
            }
            AclPrincipal::Group => {
                if let Err(error) = crate::samba::managed_group(&entry.name) {
                    return error;
                }
            }
        }
        let qualifier = match entry.kind {
            AclPrincipal::User => format!("u:{}", entry.name),
            AclPrincipal::Group => format!("g:{}", entry.name),
        };
        let target_text = target.to_string_lossy().into_owned();
        let args = match &entry.permissions {
            Some(permissions) => vec![
                "-m".to_owned(),
                format!("{qualifier}:{permissions}"),
                target_text,
            ],
            None => vec!["-x".to_owned(), qualifier, target_text],
        };
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match run_command(SETFACL, &args, None).await {
            Ok(output) if output.success => {}
            Ok(_) => return operation_failed("设置共享目录 ACL 失败".to_owned()),
            Err(error) => return operation_failed(error),
        }
        // 核对实际状态；无法确认时由上层显示失败并允许重试。
        let snapshot = acl_snapshot(target).await;
        if let PrivdResponse::ShareAcl { acl } = &snapshot {
            let present = acl_contains(&acl.entries, entry.kind, &entry.name);
            if present != entry.permissions.is_some() {
                return operation_failed("ACL 变更后核对失败".to_owned());
            }
        }
        return snapshot;
    }
    acl_snapshot(target).await
}
