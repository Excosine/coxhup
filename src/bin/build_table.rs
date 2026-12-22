fn main() {
    if let Err(e) = coxhup::tablegen::run() {
        eprintln!("build_table 失败: {e}");
        std::process::exit(1);
    }
}
