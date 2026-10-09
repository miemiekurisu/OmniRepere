mod suggestions;

#[cfg(windows)]
mod win;

fn main() {
    #[cfg(windows)]
    win::run(std::env::args_os().nth(1).map(std::path::PathBuf::from));

    #[cfg(not(windows))]
    eprintln!("The native Windows GUI is only available on Windows.");
}
