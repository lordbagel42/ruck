//! `taut-mock [--port N] [--messages N] [--seed N] [--quiet] [--second] [--enterprise] [--rush N]
//! [--large N]`

use taut_mock::{Mock, Options};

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
            "--rush" => options.rush = u32::try_from(number()?)?,
            "--large" => options.large = Some(u32::try_from(number()?)?),
            "--quiet" => options.chatter = false,
            "--second" => options.second = true,
            "--enterprise" => options.enterprise = true,
            _ => {
                println!(
                    "usage: taut-mock [--port N] [--messages N] [--seed N] [--quiet] [--second] [--enterprise] [--rush N] [--large N]"
                );
                return Ok(());
            }
        }
    }
    let mock = Mock::start(&options)?;
    let me = mock.me();
    println!("Test workspace: {}", mock.url());
    println!("Token:  {}", Mock::token(&me));
    if options.enterprise {
        println!("Token for the organization: {}", Mock::org_token(&me));
    }
    println!("Cookie: {}", Mock::cookie(&me));
    println!("Client: taut --connect {} --user {me}", mock.url());
    loop {
        std::thread::park();
    }
}
