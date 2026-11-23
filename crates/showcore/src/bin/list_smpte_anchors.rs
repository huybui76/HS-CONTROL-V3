use std::io;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().filter(|_| args.next().is_none())
        .ok_or("Usage: tools/list_smpte_anchors <project.showproj>")?;
    let loaded = showcore::load_package(&PathBuf::from(path))?;
    serde_json::to_writer_pretty(io::stdout().lock(), &showcore::anchor_audit::list(&loaded.project))?;
    println!();
    Ok(())
}
