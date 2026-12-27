use flowmix_local_control::{parse, Failure, Reply, USAGE};
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["--help"] {
        println!("{USAGE}");
        return;
    }
    let result = parse(&args).and_then(|req| {
        #[cfg(windows)]
        {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| Failure::new("runtime", "Could not create runtime"))?
                .block_on(flowmix_local_control::pipe::client(req))
        }
        #[cfg(not(windows))]
        {
            let _ = req;
            Err(Failure::new("unavailable", "Windows is required"))
        }
    });
    let reply = result.unwrap_or_else(|e| Reply::from_result(Err(e)));
    let exit = reply.error.as_ref().map_or(0, Failure::exit);
    println!(
        "{}",
        serde_json::to_string(&reply).expect("serializable envelope")
    );
    std::process::exit(exit)
}
