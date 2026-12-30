fn main() -> Result<(), Box<dyn std::error::Error>> {
    // SAFETY: nothing has started a thread yet.
    unsafe { hyperidle_pg::forget_environment() };
    hyperidle_host::run(std::env::args_os().skip(1))
}
