mod interfaces;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();

    let cmd = args.get(1);

    match cmd.map(|x| x.as_str()) {
        Some("cli") | None => todo!("cli not implemented"),
        Some("print") => interfaces::print::main(&args[2..]).await,
        Some(x) => eprintln!("Invalid mode \"{x}\""),
    }
}
