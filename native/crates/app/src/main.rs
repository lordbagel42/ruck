use taut::Launch;

fn main() {
    match Launch::from_args(std::env::args().skip(1)) {
        Ok(launch) => {
            taut::register();
            taut::app(launch).run();
        }
        Err(help) => println!("{help}"),
    }
}
