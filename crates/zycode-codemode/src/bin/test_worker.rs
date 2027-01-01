//! The worker of this crate's tests (`tests/scripts.rs`).

fn main() {
    zycode_codemode::run_if_worker();
    eprintln!("only the tests start this program");
    std::process::exit(2);
}
