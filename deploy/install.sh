#!/usr/bin/env bash
# 安装 Rust NAS 到系统目录。需要 root；默认只安装，不启动、不 enable。
set -euo pipefail
project=$(cd "$(dirname "$0")/.." && pwd)
bin_dir=/usr/lib/rust-nas
web_dir=/usr/share/rust-nas/web
config_dir=/etc/rust-nas
unit_dir=/etc/systemd/system

if [[ ${EUID:-$(id -u)} -ne 0 ]]; then
    echo "deploy/install.sh 需要 root 运行" >&2
    exit 1
fi
for binary in nasd nas-privd; do
    if [[ ! -x "$project/target/release/$binary" ]]; then
        echo "缺少 $project/target/release/$binary，先运行 mise run release" >&2
        exit 1
    fi
done
if [[ ! -f "$project/crates/nas-web/dist/index.html" ]]; then
    echo "缺少前端 release，先运行 mise run release" >&2
    exit 1
fi

if [[ -x /usr/bin/testparm ]]; then
    samba_main=/etc/samba/smb.conf
    samba_include=/etc/samba/rust-nas.conf
    if [[ -e "$samba_main" ]] && ! grep -Eq '^[[:blank:]]*include[[:blank:]]*=[[:blank:]]*/etc/samba/rust-nas\.conf[[:blank:]]*$' "$samba_main"; then
        echo "保留现有 Samba 配置，请在 [global] 下接入 $samba_include 后重试" >&2
        exit 1
    fi
    if [[ ! -e "$samba_include" ]]; then
        install -o root -g root -m 0644 /dev/null "$samba_include"
    fi
    if [[ ! -e "$samba_main" ]]; then
        /usr/bin/testparm -s "$project/deploy/config/smb.conf.example" >/dev/null
        install -o root -g root -m 0644 "$project/deploy/config/smb.conf.example" "$samba_main"
    fi
    /usr/bin/testparm -s "$samba_main" >/dev/null
fi

getent group nasd >/dev/null || groupadd --system nasd
if ! getent passwd nasd >/dev/null; then
    useradd --system --gid nasd --home-dir /var/lib/rust-nas \
        --shell /usr/sbin/nologin --comment "Rust NAS service" nasd
fi

install -d -m 0755 "$bin_dir" "$web_dir" "$config_dir"
# 文件中心共享根目录：属主为 nasd，权限 0750，仅供服务与管理员访问。
files_root=/data/nas
install -d -m 0750 -o nasd -g nasd "$files_root"
# 受控挂载根目录：nas-privd 只允许在这里创建挂载点与执行挂载。
# 必须预建：nas-privd 的 ReadWritePaths 依赖它存在，缺失会导致 226/NAMESPACE。
install -d -o root -g root -m 0755 /data/mnt
install -m 0755 "$project/target/release/nasd" "$project/target/release/nas-privd" "$bin_dir/"
rm -rf "${web_dir:?}"/*
cp -a "$project/crates/nas-web/dist/." "$web_dir/"
install -m 0644 "$project/deploy/systemd/nasd.service" "$project/deploy/systemd/nas-privd.service" "$unit_dir/"

if [[ ! -e "$config_dir/nasd.env" ]]; then
    install -m 0640 "$project/deploy/config/nasd.env.example" "$config_dir/nasd.env"
fi
if [[ ! -e "$config_dir/privd.env" ]]; then
    uid=$(id -u nasd)
    gid=$(id -g nasd)
    sed -e "s/^NAS_PRIVD_ALLOWED_UID=.*/NAS_PRIVD_ALLOWED_UID=${uid}/" \
        -e "s/^NAS_PRIVD_SOCKET_GID=.*/NAS_PRIVD_SOCKET_GID=${gid}/" \
        "$project/deploy/config/privd.env.example" > "$config_dir/privd.env"
    chmod 0640 "$config_dir/privd.env"
fi

systemd-analyze verify --man=no "$unit_dir/nasd.service" "$unit_dir/nas-privd.service"
systemctl daemon-reload
echo "已安装。未启动服务；确认配置后运行："
echo "  systemctl start nas-privd nasd"
