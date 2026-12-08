-- Samba 共享的受控配置；实际配置文件由 nas-privd 生成与校验。
CREATE TABLE shares (
    name TEXT PRIMARY KEY,
    path TEXT NOT NULL,
    read_only INTEGER NOT NULL DEFAULT 1,
    valid_users TEXT NOT NULL DEFAULT '',
    valid_groups TEXT NOT NULL DEFAULT '',
    create_mask TEXT NOT NULL DEFAULT '0664',
    browseable INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
