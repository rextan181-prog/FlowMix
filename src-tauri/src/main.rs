#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    std::panic::set_hook(Box::new(|info| {
        flowmix_lib::handle_panic(info);
    }));

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--probe-com") {
        match flowmix_lib::probe_com_mta_cli() {
            Ok(report) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                );
                std::process::exit(0);
            }
            Err(err) => {
                eprintln!("COM MTA probe failed: {err}");
                std::process::exit(1);
            }
        }
    }

    if args.iter().any(|a| a == "--probe-audio") {
        match flowmix_lib::probe_audio_cli() {
            Ok(mut report) => {
                // Summarize base64 icon byte lengths in CLI printout for readability.
                for grp in &mut report.snapshot.groups {
                    if let Some(ref b64) = grp.icon_base64 {
                        grp.icon_base64 = Some(format!("<png-base64:{} chars>", b64.len()));
                    }
                }
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                );
                std::process::exit(0);
            }
            Err(err) => {
                eprintln!("Audio probe failed: {err}");
                std::process::exit(1);
            }
        }
    }

    flowmix_lib::run()
}
