use std::{fs, path::PathBuf};

fn main() {
    let mut root = "/home/t4ce/Repositories/AllFavHTMLFetch".to_string();
    let mut budget_ms: f64 = 150.0;
    let mut host_filter: Option<String> = None;
    let mut limit: usize = usize::MAX;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--root" => {
                if let Some(v) = args.next() {
                    root = v;
                }
            }
            "--budget" => {
                if let Some(v) = args.next().and_then(|s| s.parse().ok()) {
                    budget_ms = v;
                }
            }
            "--host" => {
                host_filter = args.next();
            }
            "--limit" => {
                if let Some(v) = args.next().and_then(|s| s.parse().ok()) {
                    limit = v;
                }
            }
            "--help" | "-h" => {
                println!(
                    "Usage: corpus_bench [--root DIR] [--host SUBSTR] [--budget MS] [--limit N]\n\
                     Runs Surf's Rust pipeline (rp5 -> css -> layout -> CompiledScene IR + verify)\n\
                     locally on Ubuntu against captured rendered.html pages."
                );
                return;
            }
            other => {
                root = other.to_string();
            }
        }
    }

    let mut pages: Vec<(String, PathBuf)> = Vec::new();
    let entries = fs::read_dir(&root).expect("read corpus root");
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let html = path.join("rendered.html");
        if html.is_file() {
            let host = entry.file_name().to_string_lossy().into_owned();
            if host_filter
                .as_deref()
                .is_none_or(|f| host.contains(f))
            {
                pages.push((host, html));
            }
        }
    }
    pages.sort_by(|a, b| a.0.cmp(&b.0));
    if pages.len() > limit {
        pages.truncate(limit);
    }

    println!(
        "Benchmarking {} pages from {} (budget: {:.1} ms)...",
        pages.len(),
        root,
        budget_ms
    );

    let mut results = Vec::with_capacity(pages.len());
    let mut pass_count = 0usize;
    let mut over_count = 0usize;
    let mut err_count = 0usize;

    for (host, path) in &pages {
        let Ok(html) = fs::read_to_string(path) else {
            err_count += 1;
            continue;
        };
        let url = format!("https://{host}/");
        match surf_layout_tests::bench_page(&html, &url, (1280, 720)) {
            Ok(m) => {
                if m.total_ms <= budget_ms {
                    pass_count += 1;
                } else {
                    over_count += 1;
                }
                results.push((host.clone(), html.len(), m));
            }
            Err(e) => {
                err_count += 1;
                eprintln!("ERR  {host}: {e}");
            }
        }
    }

    results.sort_by(|a, b| b.2.total_ms.total_cmp(&a.2.total_ms));

    println!("\n=== SUMMARY ===");
    println!(
        "Total: {} | PASS (<={:.0}ms): {} | OVER (>{:.0}ms): {} | ERR: {}",
        results.len() + err_count,
        budget_ms,
        pass_count,
        budget_ms,
        over_count,
        err_count
    );
    if !results.is_empty() {
        let mut totals: Vec<f64> = results.iter().map(|r| r.2.total_ms).collect();
        totals.sort_by(|a, b| a.total_cmp(b));
        let p50 = totals[totals.len() / 2];
        let p90 = totals[(totals.len() * 90) / 100];
        let p99 = totals[(totals.len() * 99) / 100];
        println!(
            "p50={p50:.1}ms  p90={p90:.1}ms  p99={p99:.1}ms  max={:.1}ms",
            totals[totals.len() - 1]
        );
    }

    println!("\n=== SLOWEST PAGES ===");
    println!(
        "{:<36} {:>7} {:>6} {:>6} {:>6} {:>6} {:>7} {:>6} {:>6}",
        "HOST", "TOTAL", "PARSE", "CSS", "LAYOUT", "IR", "NODES", "RUNS", "KB"
    );
    for (host, bytes, m) in results.iter().take(25) {
        let flag = if m.total_ms > budget_ms { "!" } else { " " };
        println!(
            "{flag}{:<35} {:>6.1}ms {:>5.1} {:>5.1} {:>6.1} {:>5.1} {:>7} {:>6} {:>5}K",
            &host[..host.len().min(35)],
            m.total_ms,
            m.parse_ms,
            m.css_ms,
            m.layout_ms,
            m.ir_ms,
            m.dom_nodes,
            m.text_runs,
            bytes / 1024
        );
    }
}
