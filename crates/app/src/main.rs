use ruck::Launch;

fn main() {
    rune::marks::mark("main");
    ruck_slack::trace::watch_panics();
    match Launch::from_args(std::env::args().skip(1)) {
        Ok(launch) => {
            // For every window: the main one and the huddle.
            rune::set_app_id("app.taut.native");
            if !ruck::claim(&launch) {
                return;
            }
            ruck::apply_update(&launch);
            ruck::register();
            ruck::app(launch).run();
        }
        Err(help) => println!("{help}"),
    }
}
