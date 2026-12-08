//! 受管 SMB 系统账号、组和服务状态。Linux 口令与 SMB 登录分别由 shadow 和 passdb 保存。

use std::{collections::BTreeMap, fs, path::Path};

use nas_protocol::{
    LinuxGroup, LinuxUserStatus, SambaLogs,
    privd::{PrivdErrorCode, PrivdResponse},
};
use nas_users::{
    LinuxUser, LocalGroup, MANAGED_COMMENT, NOLOGIN, valid_managed_group_name, valid_user_name,
};

use crate::{invalid_request, operation_failed, run_command, samba_config};

const USERADD: &str = "/usr/bin/useradd";
const USERMOD: &str = "/usr/bin/usermod";
const USERDEL: &str = "/usr/bin/userdel";
const GROUPADD: &str = "/usr/bin/groupadd";
const GROUPDEL: &str = "/usr/bin/groupdel";
const SMBPASSWD: &str = "/usr/bin/smbpasswd";
const PDBEDIT: &str = "/usr/bin/pdbedit";
const JOURNALCTL: &str = "/usr/bin/journalctl";
const SAMBA_UNIT: &str = "smb.service";

type Result<T> = std::result::Result<T, PrivdResponse>;

fn reply_error(code: PrivdErrorCode, message: &str) -> PrivdResponse {
    PrivdResponse::Error {
        code,
        message: message.to_owned(),
    }
}

fn local_users() -> Result<Vec<LinuxUser>> {
    fs::read_to_string("/etc/passwd")
        .map(|data| nas_users::parse_passwd(&data))
        .map_err(|error| operation_failed(format!("无法读取系统账号：{error}")))
}

fn local_groups() -> Result<Vec<LocalGroup>> {
    fs::read_to_string("/etc/group")
        .map(|data| nas_users::parse_group(&data))
        .map_err(|error| operation_failed(format!("无法读取系统组：{error}")))
}

pub(crate) fn managed_user(name: &str) -> Result<LinuxUser> {
    if !valid_user_name(name) {
        return Err(invalid_request("用户名无效或属于保留账号"));
    }
    let user = local_users()?
        .into_iter()
        .find(|user| user.name == name)
        .ok_or_else(|| reply_error(PrivdErrorCode::UserNotFound, "用户不存在"))?;
    if !user.managed() {
        return Err(invalid_request("只能修改由 Rust NAS 创建的 SMB 账号"));
    }
    Ok(user)
}

pub(crate) fn managed_group(name: &str) -> Result<LinuxGroup> {
    if !valid_managed_group_name(name) {
        return Err(invalid_request("受管组名须以 nas-smb- 开头"));
    }
    let group = local_groups()?
        .into_iter()
        .find(|group| group.name == name && group.gid >= 1000)
        .ok_or_else(|| reply_error(PrivdErrorCode::UserNotFound, "共享组不存在"))?;
    Ok(LinuxGroup {
        name: group.name,
        gid: group.gid,
        members: group.members,
    })
}

async fn samba_accounts() -> Result<BTreeMap<String, bool>> {
    if !Path::new(PDBEDIT).is_file() {
        return Ok(BTreeMap::new());
    }
    let output = run_command(PDBEDIT, &["-L", "-v"], None)
        .await
        .map_err(operation_failed)?;
    if !output.success {
        return Err(reply_error(
            PrivdErrorCode::SambaUnavailable,
            "无法读取 Samba 账号库",
        ));
    }
    Ok(nas_users::parse_pdbedit_flags(&output.stdout))
}

pub(crate) async fn linux_users() -> Result<PrivdResponse> {
    let users = local_users()?;
    let samba = samba_accounts().await?;
    let groups = local_groups()?
        .into_iter()
        .filter(|group| group.gid >= 1000 && valid_managed_group_name(&group.name))
        .map(|group| LinuxGroup {
            name: group.name,
            gid: group.gid,
            members: group.members,
        })
        .collect();
    Ok(PrivdResponse::LinuxUsers {
        users: users
            .into_iter()
            .map(|user| {
                let locked = samba.get(&user.name).copied();
                let managed = user.managed();
                LinuxUserStatus {
                    name: user.name,
                    uid: user.uid,
                    gid: user.gid,
                    home: user.home,
                    shell: user.shell,
                    locked,
                    samba: locked.is_some(),
                    managed,
                }
            })
            .collect(),
        groups,
    })
}

/// 日志记录动作与结果。工具输出可能含私有数据，不写入日志或 HTTP 响应。
async fn change(
    action: &str,
    target: &str,
    program: &str,
    args: &[&str],
    input: Option<&str>,
) -> Result<()> {
    match run_command(program, args, input).await {
        Ok(output) if output.success => {
            tracing::info!(action, target, outcome = "success", "系统操作完成");
            Ok(())
        }
        result => {
            tracing::warn!(action, target, program, outcome = "failure", "系统操作失败");
            let message = match result {
                Err(error) => error,
                Ok(_) => format!("{program} 拒绝了操作"),
            };
            Err(operation_failed(message))
        }
    }
}

/// shadow 工具需要在 /etc 中创建锁和候选文件。只为固定的账号工具
/// 创建短生命周期单元，使常驻助手只写 Samba 配置和数据目录。
async fn change_local(
    action: &str,
    name: &str,
    program: &'static str,
    args: &[&str],
) -> Result<()> {
    let mut command = vec![
        "--quiet",
        "--wait",
        "--pipe",
        "--collect",
        "--service-type=exec",
        "--property=RuntimeMaxSec=6s",
        "--property=TimeoutStartSec=6s",
        "--property=TimeoutStopSec=1s",
        "--property=UMask=0077",
        "--property=ProtectSystem=strict",
        "--property=ReadWritePaths=/etc",
        "--property=ProtectHome=yes",
        "--property=PrivateDevices=yes",
        "--property=PrivateTmp=yes",
        "--property=NoNewPrivileges=yes",
        "--property=CapabilityBoundingSet=CAP_CHOWN CAP_DAC_OVERRIDE CAP_FOWNER",
        "--property=RestrictAddressFamilies=AF_UNIX",
        "--",
        program,
    ];
    command.extend_from_slice(args);
    change(action, name, "/usr/bin/systemd-run", &command, None).await
}

pub(crate) async fn create_user(name: &str) -> Result<PrivdResponse> {
    if !valid_user_name(name) || name.starts_with(nas_users::MANAGED_GROUP_PREFIX) {
        return Err(invalid_request("用户名无效或属于保留账号"));
    }
    if let Some(existing) = local_users()?.into_iter().find(|user| user.name == name) {
        if !existing.managed() {
            return Err(reply_error(
                PrivdErrorCode::UserExists,
                "同名系统用户已存在",
            ));
        }
    } else {
        change_local(
            "linux_user.create",
            name,
            USERADD,
            &["-M", "-U", "-s", NOLOGIN, "-c", MANAGED_COMMENT, "--", name],
        )
        .await?;
    }
    Ok(PrivdResponse::LinuxUserChanged {
        name: name.to_owned(),
        locked: false,
    })
}

pub(crate) async fn set_locked(name: &str, locked: bool) -> Result<PrivdResponse> {
    managed_user(name)?;
    let accounts = samba_accounts().await?;
    let Some(previous) = accounts.get(name) else {
        return Err(reply_error(
            PrivdErrorCode::UserNotFound,
            "请先设置 SMB 密码",
        ));
    };
    if *previous != locked {
        let (action, flag) = if locked {
            ("linux_user.lock", "-d")
        } else {
            ("linux_user.unlock", "-e")
        };
        change(action, name, SMBPASSWD, &[flag, name], None).await?;
    }
    if samba_accounts().await?.get(name) != Some(&locked) {
        return Err(operation_failed("无法确认 SMB 登录状态".to_owned()));
    }
    Ok(PrivdResponse::LinuxUserChanged {
        name: name.to_owned(),
        locked,
    })
}

pub(crate) async fn delete_user(name: &str) -> Result<PrivdResponse> {
    match managed_user(name) {
        Ok(_) => {}
        Err(PrivdResponse::Error {
            code: PrivdErrorCode::UserNotFound,
            ..
        }) => {
            return Ok(PrivdResponse::LinuxUserDeleted {
                name: name.to_owned(),
            });
        }
        Err(error) => return Err(error),
    }
    let shares = samba_config::managed_shares().map_err(operation_failed)?;
    if shares
        .iter()
        .any(|share| share.valid_users.iter().any(|user| user == name))
    {
        return Err(operation_failed(
            "先从共享的允许用户中移除该账号".to_owned(),
        ));
    }
    if samba_accounts().await?.contains_key(name) {
        change(
            "samba.account.remove",
            name,
            PDBEDIT,
            &["-x", "-u", name],
            None,
        )
        .await?;
    }
    // 保留用户拥有的文件。若系统账号删除失败，SMB 访问已撤销，可重试删除。
    change_local("linux_user.delete", name, USERDEL, &["--", name]).await?;
    Ok(PrivdResponse::LinuxUserDeleted {
        name: name.to_owned(),
    })
}

pub(crate) async fn set_password(name: &str, password: &str) -> Result<PrivdResponse> {
    if !valid_user_name(name) || !nas_users::valid_password(password) {
        return Err(invalid_request(
            "用户名无效或 SMB 密码不符合 8–128 字符规则",
        ));
    }
    managed_user(name)?;
    if !Path::new(SMBPASSWD).is_file() {
        return Err(reply_error(
            PrivdErrorCode::SambaUnavailable,
            "Samba 未安装",
        ));
    }
    let accounts = samba_accounts().await?;
    if accounts.get(name) == Some(&true) {
        return Err(operation_failed(
            "请先启用该 SMB 账号，再修改密码".to_owned(),
        ));
    }
    let input = format!("{password}\n{password}\n");
    let args = if accounts.contains_key(name) {
        vec!["-s", name]
    } else {
        vec!["-s", "-a", name]
    };
    change("samba.password", name, SMBPASSWD, &args, Some(&input)).await?;
    if samba_accounts().await?.get(name) != Some(&false) {
        return Err(operation_failed("无法确认 SMB 账号已生效".to_owned()));
    }
    Ok(PrivdResponse::SambaPasswordSet {
        name: name.to_owned(),
    })
}

pub(crate) async fn create_group(name: &str) -> Result<PrivdResponse> {
    match managed_group(name) {
        Ok(_) => {}
        Err(PrivdResponse::Error {
            code: PrivdErrorCode::UserNotFound,
            ..
        }) => {
            change_local("linux_group.create", name, GROUPADD, &["--", name]).await?;
            managed_group(name)?;
        }
        Err(error) => return Err(error),
    }
    Ok(PrivdResponse::LinuxGroupChanged {
        name: name.to_owned(),
    })
}

pub(crate) async fn delete_group(name: &str) -> Result<PrivdResponse> {
    let group = match managed_group(name) {
        Ok(group) => group,
        Err(PrivdResponse::Error {
            code: PrivdErrorCode::UserNotFound,
            ..
        }) => {
            return Ok(PrivdResponse::LinuxGroupChanged {
                name: name.to_owned(),
            });
        }
        Err(error) => return Err(error),
    };
    let shares = samba_config::managed_shares().map_err(operation_failed)?;
    if !group.members.is_empty()
        || local_users()?.iter().any(|user| user.gid == group.gid)
        || shares
            .iter()
            .any(|share| share.valid_groups.iter().any(|group| group == name))
    {
        return Err(operation_failed("共享组仍含有成员或被共享引用".to_owned()));
    }
    change_local("linux_group.delete", name, GROUPDEL, &["--", name]).await?;
    Ok(PrivdResponse::LinuxGroupChanged {
        name: name.to_owned(),
    })
}

pub(crate) async fn set_groups(name: &str, groups: Vec<String>) -> Result<PrivdResponse> {
    let user = managed_user(name)?;
    if groups.len() > 16 {
        return Err(invalid_request("每个账号最多加入 16 个共享组"));
    }
    let mut desired = groups;
    desired.sort_unstable();
    desired.dedup();
    for group in &desired {
        if managed_group(group)?.gid == user.gid {
            return Err(invalid_request("主组通过系统账号管理"));
        }
    }
    let mut current = local_groups()?
        .into_iter()
        .filter(|group| group.gid != user.gid && group.members.iter().any(|member| member == name))
        .map(|group| group.name)
        .collect::<Vec<_>>();
    if current.iter().any(|group| !valid_managed_group_name(group)) {
        return Err(operation_failed(
            "该账号属于外部系统组，请先由主机管理员核对组配置".to_owned(),
        ));
    }
    current.sort_unstable();
    if current != desired {
        let groups = desired.join(",");
        change_local(
            "linux_user.groups",
            name,
            USERMOD,
            &["-G", &groups, "--", name],
        )
        .await?;
    }
    Ok(PrivdResponse::LinuxGroupsChanged {
        name: name.to_owned(),
    })
}

pub(crate) async fn samba_service_state() -> std::result::Result<(bool, String, String), String> {
    if !Path::new("/usr/bin/smbd").is_file() {
        return Ok((false, "inactive".to_owned(), "dead".to_owned()));
    }
    let output = run_command(
        crate::SYSTEMCTL,
        &[
            "show",
            "--no-pager",
            "--property=LoadState,ActiveState,SubState",
            SAMBA_UNIT,
        ],
        None,
    )
    .await?;
    if !output.success {
        return Err("无法查询 Samba 的 systemd 状态".to_owned());
    }
    let values: BTreeMap<_, _> = output
        .stdout
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();
    match (
        values.get("LoadState"),
        values.get("ActiveState"),
        values.get("SubState"),
    ) {
        (Some(&"loaded"), Some(active), Some(sub)) if !active.is_empty() && !sub.is_empty() => {
            Ok((true, (*active).to_owned(), (*sub).to_owned()))
        }
        _ => Err("Samba 已安装，服务单元状态不可用".to_owned()),
    }
}

pub(crate) async fn status() -> PrivdResponse {
    match samba_service_state().await {
        Ok((installed, active_state, sub_state)) => PrivdResponse::SambaStatus {
            installed,
            active_state,
            sub_state,
        },
        Err(error) => reply_error(PrivdErrorCode::SambaUnavailable, &error),
    }
}

pub(crate) async fn logs() -> Result<PrivdResponse> {
    let output = run_command(
        JOURNALCTL,
        &[
            "--unit=smb.service",
            "--lines=30",
            "--no-pager",
            "--output=short-iso",
        ],
        None,
    )
    .await
    .map_err(operation_failed)?;
    if !output.success {
        return Err(reply_error(
            PrivdErrorCode::SambaUnavailable,
            "无法读取 Samba 日志",
        ));
    }
    let lines = output
        .stdout
        .lines()
        .map(|line| line.chars().take(512).collect())
        .collect();
    Ok(PrivdResponse::SambaLogs {
        logs: SambaLogs { lines },
    })
}
