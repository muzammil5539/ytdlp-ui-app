// The app uses its own binary for this; tests use this one.
fn main() {
    std::process::exit(reelhaul_core::proc::supervise(std::env::args_os().skip(1)));
}
