use spacetopo_core::{SizeMode, format_bytes};
use spacetopo_platform::{ScanPreference, list_volumes, scan_path};

fn main() {
    let args: Vec<String> = std::env::args().collect();

    if args.len() < 2 || args[1] == "--volumes" {
        println!("=== SpaceTopo Detected Volumes ===");
        for v in list_volumes() {
            println!(
                "  {} [{}] {:<12}  Used: {:>10} / {:>10}  (Free: {})",
                v.root_path,
                v.filesystem,
                if v.label.is_empty() { "-" } else { &v.label },
                format_bytes(v.metrics.used_bytes),
                format_bytes(v.metrics.total_bytes),
                format_bytes(v.metrics.free_bytes),
            );
        }
        if args.len() < 2 {
            println!("\nUsage: spacetopo-cli <path-or-drive> [--mft | --walk] [--top N]");
        }
        return;
    }

    let target = &args[1];
    let mut pref = ScanPreference::Auto;
    let mut top_n = 15usize;

    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--mft" | "--fast" => pref = ScanPreference::ForceFast,
            "--walk" => pref = ScanPreference::ForceWalk,
            "--top" => {
                if i + 1 < args.len() {
                    if let Ok(n) = args[i + 1].parse::<usize>() {
                        top_n = n;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }

    println!("Scanning {} (mode: {:?})...", target, pref);
    match scan_path(target, pref) {
        Ok(tree) => {
            let root = tree.node(tree.root());
            println!("------------------------------------------------------------");
            println!("Engine:         {}", tree.scan_engine.label());
            println!(
                "Elapsed:        {:.2} s ({} ms)  [read+parse: {}ms, build: {}ms, finalize: {}ms]",
                tree.scan_duration_ms as f64 / 1000.0,
                tree.scan_duration_ms,
                tree.timings.read_parse_ms,
                tree.timings.tree_build_ms,
                tree.timings.finalize_ms
            );
            println!("Total Nodes:    {} ({} files, {} dirs)", tree.nodes.len(), root.file_count, root.dir_count);
            println!("Allocated Size: {}", format_bytes(root.allocated_size));
            println!("Logical Size:   {}", format_bytes(root.logical_size));
            if tree.hardlink_dedup_count > 0 {
                println!(
                    "Hardlink Dedup: {} aliases ({} saved from double-counting)",
                    tree.hardlink_dedup_count,
                    format_bytes(tree.hardlink_dedup_bytes)
                );
            }
            if let Some(vm) = tree.volume_metrics {
                println!(
                    "Volume Used:    {} (System Reserved Reconciled: {})",
                    format_bytes(vm.used_bytes),
                    format_bytes(tree.system_reserved_bytes)
                );
            }
            println!("------------------------------------------------------------");
            println!("Top {} entries in {}:", top_n, tree.root_path);
            let total_alloc = root.allocated_size.max(1) as f64;
            for (rank, &cid) in tree.top_children(tree.root(), top_n).iter().enumerate() {
                let n = tree.node(cid);
                let pct = (n.size(SizeMode::Allocated) as f64 / total_alloc) * 100.0;
                let kind = if n.is_dir() { "[DIR]" } else { "     " };
                println!(
                    "  {:>2}. {} {:>10} ({:>5.1}%)  {}",
                    rank + 1,
                    kind,
                    format_bytes(n.allocated_size),
                    pct,
                    tree.node_name(cid)
                );
            }
        }
        Err(e) => {
            eprintln!("Scan failed: {e}");
            std::process::exit(1);
        }
    }
}
