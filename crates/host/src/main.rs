fn main() -> Result<(), Box<dyn std::error::Error>> {
    hyperidle_host::run(std::env::args_os().skip(1))
}
