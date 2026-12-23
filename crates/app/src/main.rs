use taut::Launch;

fn main() {
    rune::marks::mark("main");
    taut_slack::trace::watch_panics();
    match Launch::from_args(std::env::args().skip(1)) {
        Ok(launch) => {
            // For every window: the main one and the huddle.
            rune::set_app_id("app.taut.native");
            if !taut::claim(&launch) {
                return;
            }
            taut::apply_update(&launch);
            taut::register();
            taut::app(launch).run();
        }
        Err(help) => println!("{help}"),
    }
}
