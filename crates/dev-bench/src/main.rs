//! Offline development benchmark suite.
//!
//! This binary is intentionally separate from the production CLI. It performs
//! deterministic local work only: no network calls, provider authentication,
//! config writes, or workspace mutations.

use cunets_core::Config;
use serde_json::Value;
use std::env;
use std::hint::black_box;
use std::time::{Duration, Instant};

const CASE_COUNT: usize = 60;

struct BenchCase {
    name: String,
    category: &'static str,
    run: Box<dyn Fn(usize) -> u64>,
}

struct ResultRow {
    name: String,
    category: &'static str,
    total: Duration,
    iterations: usize,
    checksum: u64,
}

fn main() {
    let iterations = parse_iterations();
    let json = env::args().any(|arg| arg == "--json");
    let cases = build_cases();
    assert_eq!(
        cases.len(),
        CASE_COUNT,
        "benchmark suite must contain 60 cases"
    );

    let results = cases
        .into_iter()
        .map(|case| {
            let start = Instant::now();
            let mut checksum: u64 = 0;
            for i in 0..iterations {
                checksum = checksum.wrapping_add(black_box((case.run)(i)));
            }
            ResultRow {
                name: case.name,
                category: case.category,
                total: start.elapsed(),
                iterations,
                checksum,
            }
        })
        .collect::<Vec<_>>();

    if json {
        print_json(&results);
    } else {
        print_table(&results);
    }
}

fn parse_iterations() -> usize {
    let args = env::args().collect::<Vec<_>>();
    args.windows(2)
        .find(|pair| pair[0] == "--iterations")
        .and_then(|pair| pair[1].parse().ok())
        .filter(|iterations| *iterations > 0)
        .unwrap_or(1_000)
}

fn build_cases() -> Vec<BenchCase> {
    let mut cases = Vec::with_capacity(CASE_COUNT);

    for size in [
        16, 64, 256, 1_024, 4_096, 16_384, 65_536, 131_072, 262_144, 524_288,
    ] {
        let input = "cunets developer benchmark token workload ".repeat(size / 40 + 1);
        cases.push(BenchCase {
            name: format!("tokens_{size}"),
            category: "context",
            run: Box::new(move |_| context::estimate_tokens(&input) as u64),
        });
    }

    for provider in [
        "openai",
        "gemini",
        "openrouter",
        "mistral",
        "openai",
        "gemini",
        "mistral",
        "openrouter",
        "openai",
        "gemini",
    ] {
        let provider = provider.to_string();
        cases.push(BenchCase {
            name: format!("config_{provider}"),
            category: "config",
            run: Box::new(move |i| {
                let mut config = Config::default();
                config.default_provider = Some(provider.clone());
                config.default_model = Some(format!("model-{i}"));
                config.openai_api_key = Some("development-only-placeholder".to_string());
                serde_json::to_vec(&config).unwrap().len() as u64
            }),
        });
    }

    for payload_size in [
        32, 128, 512, 2_048, 8_192, 16_384, 32_768, 65_536, 131_072, 262_144,
    ] {
        let payload = format!(
            r#"{{"provider":"openai","model":"gpt-dev","payload":"{}"}}"#,
            "x".repeat(payload_size)
        );
        cases.push(BenchCase {
            name: format!("json_{payload_size}"),
            category: "serialization",
            run: Box::new(move |_| {
                let value: Value = serde_json::from_str(&payload).unwrap();
                serde_json::to_vec(&value).unwrap().len() as u64
            }),
        });
    }

    for count in [1, 4, 16, 64, 256, 1_024, 4_096, 8_192, 16_384, 32_768] {
        let paths = (0..count)
            .map(|i| format!("src/module_{i}/file_{i}.rs"))
            .collect::<Vec<_>>();
        cases.push(BenchCase {
            name: format!("paths_{count}"),
            category: "collections",
            run: Box::new(move |_| paths.iter().map(|path| path.len() as u64).sum()),
        });
    }

    for width in [8, 16, 32, 64, 128, 256, 512, 1_024, 2_048, 4_096] {
        let text = (0..width)
            .map(|i| format!("symbol_{i}::call"))
            .collect::<Vec<_>>()
            .join(" ");
        cases.push(BenchCase {
            name: format!("scan_{width}"),
            category: "text",
            run: Box::new(move |_| {
                text.split_whitespace()
                    .filter(|token| token.contains("::"))
                    .map(|token| token.len() as u64)
                    .sum()
            }),
        });
    }

    for depth in 1..=10 {
        cases.push(BenchCase {
            name: format!("graph_shape_{depth}"),
            category: "graph-shape",
            run: Box::new(move |i| build_and_traverse_graph(depth, i)),
        });
    }

    cases
}

fn build_and_traverse_graph(depth: usize, seed: usize) -> u64 {
    // The graph is deliberately constructed inside the timed closure. Each
    // node has two outgoing edges, with a small deterministic seed-dependent
    // perturbation so the traversal cannot be replaced by a constant result.
    let node_count = (1usize << (depth + 1)) - 1;
    let mut graph = vec![Vec::new(); node_count];
    for node in 0..node_count {
        let left = node * 2 + 1;
        let right = node * 2 + 2;
        if left < node_count {
            graph[node].push(left);
        }
        if right < node_count {
            graph[node].push(right);
        }
        if node > 0 && (node + seed) % 17 == 0 {
            graph[node].push((node + seed) % node_count);
        }
    }

    let mut stack = vec![0usize];
    let mut visited = vec![false; node_count];
    let mut checksum = 0u64;
    while let Some(node) = stack.pop() {
        if visited[node] {
            continue;
        }
        visited[node] = true;
        checksum = checksum.wrapping_add(node as u64 + graph[node].len() as u64);
        stack.extend(graph[node].iter().copied());
    }
    checksum
}

fn print_table(results: &[ResultRow]) {
    let total: Duration = results.iter().map(|result| result.total).sum();
    println!("Cunets offline development benchmark");
    println!(
        "Cases: {} | Iterations per case: {}",
        results.len(),
        results[0].iterations
    );
    println!(
        "{:<24} {:<14} {:>12} {:>14}",
        "case", "category", "µs/op", "checksum"
    );
    println!("{}", "-".repeat(68));
    for result in results {
        let micros = result.total.as_secs_f64() * 1_000_000.0 / result.iterations as f64;
        println!(
            "{:<24} {:<14} {:>12.3} {:>14}",
            result.name, result.category, micros, result.checksum
        );
    }
    println!("{}", "-".repeat(68));
    println!("Total wall time: {:.3}s", total.as_secs_f64());
}

fn print_json(results: &[ResultRow]) {
    print!("{{\"cases\":{},\"results\":[", results.len());
    for (index, result) in results.iter().enumerate() {
        if index > 0 {
            print!(",");
        }
        let micros = result.total.as_secs_f64() * 1_000_000.0 / result.iterations as f64;
        print!(
            "{{\"name\":\"{}\",\"category\":\"{}\",\"iterations\":{},\"micros_per_op\":{:.3},\"checksum\":{}}}",
            result.name, result.category, result.iterations, micros, result.checksum
        );
    }
    println!("]}}");
}
