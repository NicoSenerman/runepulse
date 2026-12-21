fn main() {
    let mut demo = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--demo" => demo = true,
            "-h" | "--help" => {
                println!(
                    "runepulse — Live GPU-rendered architectural radar for autonomous coding agents\n\n\
                     USAGE:\n  runepulse [OPTIONS]\n\n\
                     OPTIONS:\n\
                       --demo      Launch with built-in synthetic multi-host demo data (no daemon required)\n\
                       -h, --help  Show this help"
                );
                return;
            }
            _ => {}
        }
    }
    pulse_ui::run_desktop_with_demo(demo);
}
