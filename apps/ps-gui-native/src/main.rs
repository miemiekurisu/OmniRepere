#[cfg(windows)]
mod win;

fn main() {
    #[cfg(windows)]
    win::run();

    #[cfg(not(windows))]
    eprintln!("The native Windows GUI is only available on Windows.");
}
