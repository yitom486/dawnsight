use std::env;
use std::fs;
use std::path::Path;
use std::process;

use dawnsight_updater::{
    extract_pubkey_from_tauri_conf, plan_delta, verify_minisign, Blockmap, DeltaPlanDecision,
};

fn usage() -> ! {
    eprintln!(
        "Usage:
  dawnsight-blockmap generate <input-file> <output.blockmap>
  dawnsight-blockmap verify <input-file> <input.blockmap>
  dawnsight-blockmap stats <old-file> <new-file> <new.blockmap>
  dawnsight-blockmap verify-sig <file> <file.sig> <tauri.conf.json>"
    );
    process::exit(2);
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().collect();
    let Some(cmd) = args.get(1).map(String::as_str) else {
        usage();
    };

    match cmd {
        "generate" => {
            if args.len() != 4 {
                usage();
            }
            let input = Path::new(&args[2]);
            let output = Path::new(&args[3]);
            let blockmap = Blockmap::generate_from_file(input)?;
            let gz = blockmap.encode_gzip()?;
            if let Some(parent) = output.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("create output dir {}: {e}", parent.display()))?;
                }
            }
            fs::write(output, &gz).map_err(|e| format!("write {}: {e}", output.display()))?;
            println!(
                "generated {} ({} chunks, {} bytes artifact -> {} bytes blockmap)",
                output.display(),
                blockmap.sizes.len(),
                blockmap.file_size,
                gz.len()
            );
            Ok(())
        }
        "verify" => {
            if args.len() != 4 {
                usage();
            }
            let input = Path::new(&args[2]);
            let bm_path = Path::new(&args[3]);
            let gz = fs::read(bm_path).map_err(|e| format!("read {}: {e}", bm_path.display()))?;
            let blockmap = Blockmap::decode_gzip(&gz)?;
            blockmap.verify_file(input)?;
            println!(
                "verified {} ({} chunks, sha256 {})",
                input.display(),
                blockmap.sizes.len(),
                blockmap.file_sha256
            );
            Ok(())
        }
        "stats" => {
            if args.len() != 5 {
                usage();
            }
            let old_path = Path::new(&args[2]);
            let new_path = Path::new(&args[3]);
            let bm_path = Path::new(&args[4]);
            let gz = fs::read(bm_path).map_err(|e| format!("read {}: {e}", bm_path.display()))?;
            let blockmap = Blockmap::decode_gzip(&gz)?;
            blockmap.verify_file(new_path)?;
            match plan_delta(old_path, &blockmap)? {
                DeltaPlanDecision::Delta(plan) => {
                    let pct = if plan.total_bytes > 0 {
                        (plan.download_bytes as f64 / plan.total_bytes as f64) * 100.0
                    } else {
                        0.0
                    };
                    println!(
                        "delta: download {} bytes ({:.2}%), reused {} bytes across {} ranges (total {} bytes)",
                        plan.download_bytes,
                        pct,
                        plan.reused_bytes,
                        plan.ranges.len(),
                        plan.total_bytes
                    );
                }
                DeltaPlanDecision::UseFull { reason } => {
                    println!("full fallback: {reason}");
                }
            }
            Ok(())
        }
        "verify-sig" => {
            if args.len() != 5 {
                usage();
            }
            let file_path = Path::new(&args[2]);
            let sig_path = Path::new(&args[3]);
            let conf_path = Path::new(&args[4]);
            let data =
                fs::read(file_path).map_err(|e| format!("read {}: {e}", file_path.display()))?;
            let sig = fs::read_to_string(sig_path)
                .map_err(|e| format!("read {}: {e}", sig_path.display()))?;
            let conf = fs::read_to_string(conf_path)
                .map_err(|e| format!("read {}: {e}", conf_path.display()))?;
            let pubkey = extract_pubkey_from_tauri_conf(&conf)?;
            verify_minisign(&data, &sig, &pubkey)?;
            println!(
                "signature valid for {} ({} bytes)",
                file_path.display(),
                data.len()
            );
            Ok(())
        }
        _ => usage(),
    }
}

fn main() {
    if let Err(err) = run() {
        eprintln!("dawnsight-blockmap error: {err}");
        process::exit(1);
    }
}
