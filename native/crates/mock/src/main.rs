//! `taut-mock [--port N] [--messages N] [--seed N] [--quiet]`

use taut_mock::{ME, Mock, Options};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut options = Options {
        port: 4040,
        ..Options::default()
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || {
            args.next()
                .and_then(|value| value.parse::<u64>().ok())
                .ok_or(format!("{arg} needs a number"))
        };
        match arg.as_str() {
            "--port" => options.port = u16::try_from(number()?)?,
            "--messages" => options.messages = number()? as usize,
            "--seed" => options.seed = number()?,
            "--quiet" => options.chatter = false,
            _ => {
                println!("usage: taut-mock [--port N] [--messages N] [--seed N] [--quiet]");
                return Ok(());
            }
        }
    }
    let mock = Mock::start(&options)?;
    println!("Test workspace: {}", mock.url());
    println!("Token:  {}", Mock::token(ME));
    println!("Cookie: {}", Mock::cookie(ME));
    println!("Client: taut --connect {} --user {ME}", mock.url());
    loop {
        std::thread::park();
    }
}
