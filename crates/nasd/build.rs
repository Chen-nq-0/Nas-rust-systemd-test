fn main() {
    // 让新增的迁移文件触发嵌入迁移列表的重新编译。
    println!("cargo:rerun-if-changed=../../migrations");
}
