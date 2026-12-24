#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(debug_assertions)]
    {
        let args: Vec<String> = std::env::args().collect();
        if args
            .iter()
            .skip(1)
            .any(|arg| arg == hangar_zero_lib::mock_worker::MOCK_WORKER_FLAG)
        {
            let code = hangar_zero_lib::mock_worker::run_from_args(&args[1..]);
            std::process::exit(code);
        }
    }

    hangar_zero_lib::run();
}
