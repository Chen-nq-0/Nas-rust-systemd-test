#!/usr/bin/env bash
# 提交并推送源码到 GitHub 备份仓库。用法：scripts/sync-github.sh "<类型>: <摘要>"
set -euo pipefail
cd "$(dirname "$0")/.."

message=${1:-}
if [[ -z $message ]]; then
    echo '用法: scripts/sync-github.sh "<类型>: <摘要>"' >&2
    exit 1
fi

# 设计文档以 /home/Agonie/docs 为唯一权威源，这里单向镜像，保证备份不缺文档
docs_src=/home/Agonie/docs
if [[ -d $docs_src ]]; then
    mkdir -p docs
    cp -f "$docs_src"/*.md docs/
    if [[ -f /home/Agonie/AGENTS.md ]]; then
        cp -f /home/Agonie/AGENTS.md docs/AGENTS.md
    fi
    cat > docs/README.md <<'EOF'
# 文档镜像

本目录是 NAS 主机 `/home/Agonie/docs/*.md` 与 `/home/Agonie/AGENTS.md` 的只读镜像，
由 `scripts/sync-github.sh` 每次同步时单向覆盖。请勿直接编辑此处文件；
先改权威源，再同步。
EOF
fi

git add -A
if git diff --cached --quiet; then
    echo '没有需要提交的改动'
else
    git commit -m "$message"
fi
git push origin main
git --no-pager log --oneline -1
