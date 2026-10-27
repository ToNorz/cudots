use clap::{Parser, Subcommand};
use cudots_core::Config;
use graph::CodebaseGraph;
use indexer::Indexer;
use providers::{
    gemini::GeminiProvider, mistral::MistralProvider, openai::OpenAIProvider,
    openrouter::OpenRouterProvider, Provider,
};
use safety::{PermissionLevel, WorkspaceGuard};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use storage::Storage;
use tools::{Tool, ToolContext};

#[derive(Parser, Debug)]
#[command(name = "cudots")]
#[command(about = "Terminal-native AI coding harness", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Start interactive Claude-style terminal REPL session (default)
    Repl,
    /// Launch full-screen Ratatui codebase graph & relationship dashboard
    Dashboard,
    /// Index the workspace and build/update the codebase graph
    Index,
    /// Display or explore codebase graph overview, neighborhood, or impact
    Graph {
        #[command(subcommand)]
        action: Option<GraphAction>,
    },
    /// Search for text or code across workspace files
    Search { query: String },
    /// Inspect a symbol and its relationships in the codebase graph
    Inspect { symbol: String },
}

#[derive(Subcommand, Debug)]
enum GraphAction {
    /// Show high-level project overview (default)
    Overview,
    /// Export codebase graph in JSON or DOT format
    Export {
        #[arg(short, long, default_value = "json")]
        format: String,
        #[arg(short, long)]
        output: Option<String>,
    },
    /// Expand graph neighborhood around a node
    Expand {
        node_id: String,
        #[arg(short, long, default_value_t = 2)]
        depth: usize,
    },
    /// Find callers of a symbol
    Callers { symbol_id: String },
    /// Find callees of a symbol
    Callees { symbol_id: String },
    /// Perform change-impact analysis on a symbol or file
    Impact {
        target: String,
        #[arg(short, long, default_value_t = 2)]
        depth: usize,
    },
}

fn open_graph() -> anyhow::Result<(Arc<Storage>, Arc<CodebaseGraph>)> {
    let cudots_dir = if Path::new(".cudots").exists() {
        Path::new(".cudots")
    } else {
        Path::new(".cudots")
    };
    if !cudots_dir.exists() {
        fs::create_dir_all(cudots_dir)?;
    }
    let db_path = cudots_dir.join("graph.db");
    let storage = Arc::new(Storage::open(db_path)?);
    let graph = Arc::new(CodebaseGraph::new(storage.clone()));
    Ok((storage, graph))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();

    let cli = Cli::parse();
    let mut config = Config::load();

    match cli.command {
        Some(Commands::Repl) => run_interactive_repl(&mut config).await?,
        Some(Commands::Dashboard) => {
            let (storage, graph) = open_graph()?;
            let indexer = Indexer::new(storage.clone(), graph.clone());
            let _ = indexer.index_workspace(Path::new("."));
            tui::run_dashboard(storage, graph)?;
        }
        /*
        Some(Commands::Providers { provider }) => {
            if let Some(p) = provider {
                let p_lower = p.to_lowercase();
                let default_for_p = match p_lower.as_str() {
                    "openai" | "chatgpt" => "gpt-4o",
                    "gemini" => "gemini-3.1-flash-lite",
                    "openrouter" => "anthropic/claude-sonnet-5.5",
                    "mistral" => "codestral-latest",
                    _ => {
                        eprintln!(
                            "Unsupported provider '{}'. Supported: openai, gemini, openrouter, mistral",
                            p
                        );
                        return Ok(());
                    }
                };
                config.default_provider = Some(p_lower.clone());
                config.default_model = Some(default_for_p.to_string());
                config.save()?;
                println!(
                    "[done] Default provider set to '{}' (default model: '{}')",
                    p_lower, default_for_p
                );
            } else {
                print_providers(&config);
            }
        }
        Some(Commands::Agent { target }) => {
            if let Some(t) = target {
                let t_lower = t.to_lowercase();
                if t_lower == "gemini"
                    || t_lower == "openai"
                    || t_lower == "chatgpt"
                    || t_lower == "openrouter"
                    || t_lower == "mistral"
                {
                    let default_for_p = match t_lower.as_str() {
                        "gemini" => "gemini-3.1-flash-lite",
                        "openai" | "chatgpt" => "gpt-4o",
                        "openrouter" => "anthropic/claude-sonnet-5.5",
                        "mistral" => "codestral-latest",
                        _ => unreachable!(),
                    };
                    config.default_provider = Some(t_lower.clone());
                    config.default_model = Some(default_for_p.to_string());
                    config.save()?;
                    println!(
                        "[done] Agent provider set to '{}' (model: '{}')",
                        t_lower, default_for_p
                    );
                } else {
                    config.default_model = Some(t.clone());
                    config.save()?;
                    println!("[done] Agent model set to '{}'", t);
                }
            } else {
                println!("Current Agent Configuration:");
                println!("---------------------------");
                println!(
                    "Provider: {}",
                    config
                        .default_provider
                        .as_deref()
                        .unwrap_or("Not configured")
                );
                println!(
                    "Model:    {}",
                    config.default_model.as_deref().unwrap_or("None")
                );
            }
        }
        Some(Commands::Models { provider }) => {
            let provider_name = provider
                .or_else(|| config.default_provider.clone())
                .or_else(|| {
                    [
                        ("openai", !config.openai_api_key.is_empty_or_none()),
                        ("gemini", !config.gemini_api_key.is_empty_or_none()),
                        ("openrouter", !config.openrouter_api_key.is_empty_or_none()),
                        ("mistral", !config.mistral_api_key.is_empty_or_none()),
                    ]
                    .into_iter()
                    .find_map(|(name, configured)| configured.then(|| name.to_string()))
                });

            let Some(provider_name) = provider_name else {
                println!("No provider is configured. Start `cudots` to add an API key in the app.");
                return Ok(());
            };

            println!("Models for provider '{}':", provider_name);
            println!("-----------------------------");

            match provider_name.to_lowercase().as_str() {
                "gemini" => {
                    if let Some(key) = config
                        .gemini_api_key
                        .as_deref()
                        .filter(|k| !k.trim().is_empty())
                    {
                        let p = GeminiProvider::new(key.to_string());
                        match p.list_models().await {
                            Ok(models) => {
                                for m in models {
                                    println!(
                                        "  • {:<25} ({})",
                                        m.id,
                                        m.description.unwrap_or_default()
                                    );
                                }
                            }
                            Err(_) => {
                                print_recommended_gemini();
                            }
                        }
                    } else {
                        print_recommended_gemini();
                    }
                }
                "openai" | "chatgpt" => {
                    if let Some(key) = config
                        .openai_api_key
                        .as_deref()
                        .filter(|k| !k.trim().is_empty())
                    {
                        let p = OpenAIProvider::new(key.to_string());
                        match p.list_models().await {
                            Ok(models) => {
                                for m in models {
                                    println!(
                                        "  • {:<25} ({})",
                                        m.id,
                                        m.description.unwrap_or_default()
                                    );
                                }
                            }
                            Err(_) => {
                                print_recommended_openai();
                            }
                        }
                    } else {
                        print_recommended_openai();
                    }
                }
                "openrouter" => {
                    if let Some(key) = config
                        .openrouter_api_key
                        .as_deref()
                        .filter(|k| !k.trim().is_empty())
                    {
                        let p = OpenRouterProvider::new(key.to_string());
                        match p.list_models().await {
                            Ok(models) => {
                                for m in models.iter().take(20) {
                                    println!(
                                        "  • {:<35} ({})",
                                        m.id,
                                        m.description.clone().unwrap_or_default()
                                    );
                                }
                            }
                            Err(_) => {
                                print_recommended_openrouter();
                            }
                        }
                    } else {
                        print_recommended_openrouter();
                    }
                }
                "mistral" => {
                    if let Some(key) = config
                        .mistral_api_key
                        .as_deref()
                        .filter(|k| !k.trim().is_empty())
                    {
                        let p = MistralProvider::new(key.to_string());
                        match p.list_models().await {
                            Ok(models) => {
                                for m in models {
                                    println!(
                                        "  • {:<25} ({})",
                                        m.id,
                                        m.description.unwrap_or_default()
                                    );
                                }
                            }
                            Err(_) => {
                                print_recommended_mistral();
                            }
                        }
                    } else {
                        print_recommended_mistral();
                    }
                }
                other => {
                    eprintln!(
                        "Unknown provider '{}'. Supported: gemini, openrouter, mistral",
                        other
                    );
                }
            }
        }
        Some(Commands::Config { action }) => match action {
            ConfigAction::Show => {
                println!("Cudots Configuration:");
                println!("---------------------");
                println!(
                    "Default Provider: {}",
                    config
                        .default_provider
                        .as_deref()
                        .unwrap_or("Not configured")
                );
                println!(
                    "Default Model:    {}",
                    config.default_model.as_deref().unwrap_or("None")
                );
                println!(
                    "OpenAI API Key:    {}",
                    mask_secret(config.openai_api_key.as_deref())
                );
                println!(
                    "Gemini API Key:    {}",
                    mask_secret(config.gemini_api_key.as_deref())
                );
                println!(
                    "OpenRouter Key:    {}",
                    mask_secret(config.openrouter_api_key.as_deref())
                );
                println!(
                    "Mistral API Key:   {}",
                    mask_secret(config.mistral_api_key.as_deref())
                );
                println!(
                    "Config File:       {}",
                    Config::default_config_path().display()
                );
            }
            ConfigAction::SetKey { provider, key } => {
                config.set_key(&provider, key)?;
                println!(
                    "Successfully saved API key for provider '{}' to {}",
                    provider,
                    Config::default_config_path().display()
                );
            }
            ConfigAction::SetProvider { provider } => {
                let p = provider.to_lowercase();
                let default_for_p = match p.as_str() {
                    "openai" | "chatgpt" => "gpt-4o",
                    "gemini" => "gemini-3.1-flash-lite",
                    "openrouter" => "anthropic/claude-sonnet-5.5",
                    "mistral" => "codestral-latest",
                    _ => {
                        eprintln!(
                            "Unsupported provider '{}'. Supported: openai, gemini, openrouter, mistral",
                            p
                        );
                        return Ok(());
                    }
                };
                config.default_provider = Some(p.clone());
                config.default_model = Some(default_for_p.to_string());
                config.save()?;
                println!(
                    "Default provider set to '{}' (default model: '{}')",
                    p, default_for_p
                );
            }
            ConfigAction::SetModel { model } => {
                let chosen_model = match model {
                    Some(m) if !m.trim().is_empty() => m,
                    _ => {
                        if let Some(selected) = tui::select_model_dialog(&mut config)? {
                            selected.model_id
                        } else {
                            println!("Model selection cancelled.");
                            return Ok(());
                        }
                    }
                };
                config.default_model = Some(chosen_model.clone());
                config.save()?;
                println!("Default model set to '{}'", chosen_model);
            }
        },
        */
        Some(Commands::Index) => {
            let (storage, graph) = open_graph()?;
            let indexer = Indexer::new(storage, graph);
            println!("Indexing workspace...");
            let start = std::time::Instant::now();
            let stats = indexer.index_workspace(Path::new("."))?;
            let duration = start.elapsed();
            println!("[done] Indexing complete in {:.2?}", duration);
            println!("  Files scanned: {}", stats.files_scanned);
            println!("  Files indexed: {}", stats.files_indexed);
            println!("  Files skipped: {}", stats.files_skipped);
            println!("  Nodes created: {}", stats.nodes_created);
            println!("  Edges created: {}", stats.edges_created);
        }
        Some(Commands::Graph { action }) => {
            let (_, graph) = open_graph()?;
            match action.unwrap_or(GraphAction::Overview) {
                GraphAction::Overview => {
                    let overview = graph.get_project_overview()?;
                    println!("Codebase Graph Overview:");
                    println!("------------------------");
                    println!("Total nodes: {}", overview.total_nodes);
                    println!("Total files: {}", overview.total_files);
                    println!("\nTracked Modules:");
                    for m in &overview.modules {
                        println!("  • {}", m);
                    }
                    println!("\nTracked Files:");
                    for f in &overview.files {
                        println!("  • {}", f);
                    }
                }
                GraphAction::Export { format, output } => {
                    let content = match format.to_lowercase().as_str() {
                        "dot" | "graphviz" => graph.export_graph_dot()?,
                        _ => serde_json::to_string_pretty(&graph.export_graph_json()?)?,
                    };
                    if let Some(out_path) = output {
                        fs::write(&out_path, &content)?;
                        println!("Graph successfully exported to {}", out_path);
                    } else {
                        println!("{}", content);
                    }
                }
                GraphAction::Expand { node_id, depth } => {
                    let neighborhood = graph.expand_neighborhood(&node_id, depth, 30)?;
                    println!(
                        "Graph Expansion for node: {} ({})",
                        neighborhood.root.name, neighborhood.root.kind
                    );
                    println!(
                        "Path: {}:{:?}",
                        neighborhood.root.path, neighborhood.root.start_line
                    );
                    println!("\nConnected Nodes ({}):", neighborhood.nodes.len());
                    for n in &neighborhood.nodes {
                        println!("  • {} ({}) [{}]", n.name, n.kind, n.path);
                    }
                    println!("\nConnected Edges ({}):", neighborhood.edges.len());
                    for e in &neighborhood.edges {
                        println!("  • {} --[{}]--> {}", e.source_id, e.kind, e.target_id);
                    }
                }
                GraphAction::Callers { symbol_id } => {
                    let callers = graph.get_callers(&symbol_id)?;
                    println!("Callers of {}:", symbol_id);
                    if callers.is_empty() {
                        println!("  (No indexed callers found)");
                    } else {
                        for c in callers {
                            println!(
                                "  • {} ({}) at {}:{:?}",
                                c.name, c.kind, c.path, c.start_line
                            );
                        }
                    }
                }
                GraphAction::Callees { symbol_id } => {
                    let callees = graph.get_callees(&symbol_id)?;
                    println!("Callees of {}:", symbol_id);
                    if callees.is_empty() {
                        println!("  (No indexed callees found)");
                    } else {
                        for c in callees {
                            println!(
                                "  • {} ({}) at {}:{:?}",
                                c.name, c.kind, c.path, c.start_line
                            );
                        }
                    }
                }
                GraphAction::Impact { target, depth } => {
                    let impacted = graph.get_impacted_nodes(&target, depth)?;
                    println!("Change Impact Analysis for '{}' (depth {}):", target, depth);
                    if impacted.is_empty() {
                        println!("  No dependent symbols or modules detected.");
                    } else {
                        println!("  Potentially impacted entities ({}):", impacted.len());
                        for n in impacted {
                            println!(
                                "  • {} ({}) in {}:{:?}",
                                n.name, n.kind, n.path, n.start_line
                            );
                        }
                    }
                }
            }
        }
        Some(Commands::Search { query }) => {
            let (storage, graph) = open_graph()?;
            let tool = tools::SearchCodeTool;
            let guard = Arc::new(WorkspaceGuard::new(".", PermissionLevel::ReadOnly)?);
            let ctx = ToolContext {
                workspace_dir: ".".to_string(),
                storage: Some(storage),
                graph: Some(graph),
                guard: Some(guard),
                verifier: None,
            };
            let res = tool
                .execute(serde_json::json!({ "query": query }), &ctx)
                .await?;
            println!("{}", serde_json::to_string_pretty(&res)?);
        }
        Some(Commands::Inspect { symbol }) => {
            let (_, graph) = open_graph()?;
            let nodes = graph.find_symbol(&symbol)?;
            if nodes.is_empty() {
                println!("No symbols found matching '{}'", symbol);
            } else {
                for node in nodes {
                    println!("\nSymbol: {} ({})", node.name, node.kind);
                    println!("Path:   {}:{:?}", node.path, node.start_line);
                    let callers = graph.get_callers(&node.id)?;
                    if !callers.is_empty() {
                        println!("Callers:");
                        for c in callers {
                            println!("  ← {}", c.name);
                        }
                    }
                    let callees = graph.get_callees(&node.id)?;
                    if !callees.is_empty() {
                        println!("Callees:");
                        for c in callees {
                            println!("  → {}", c.name);
                        }
                    }
                }
            }
        }
        None => run_interactive_repl(&mut config).await?,
    }

    Ok(())
}

fn resolve_provider_and_model(
    preferred_provider: Option<String>,
    preferred_model: Option<String>,
    config: &mut Config,
) -> anyhow::Result<(String, String, Arc<dyn Provider>)> {
    let has_key = |p: &str| -> bool {
        match p.to_lowercase().as_str() {
            "openai" | "chatgpt" => config
                .openai_api_key
                .as_deref()
                .map(|k| !k.trim().is_empty())
                .unwrap_or(false),
            "gemini" => config
                .gemini_api_key
                .as_deref()
                .is_some_and(|k| !k.trim().is_empty() && k != "my_key"),
            "openrouter" => config
                .openrouter_api_key
                .as_deref()
                .map(|k| !k.trim().is_empty())
                .unwrap_or(false),
            "mistral" => config
                .mistral_api_key
                .as_deref()
                .map(|k| !k.trim().is_empty())
                .unwrap_or(false),
            _ => false,
        }
    };

    let provider_name = if let Some(pref) = preferred_provider.clone() {
        pref
    } else if let Some(ref def) = config.default_provider {
        if has_key(def) {
            def.clone()
        } else if has_key("openai") {
            "openai".to_string()
        } else if has_key("gemini") {
            "gemini".to_string()
        } else if has_key("openrouter") {
            "openrouter".to_string()
        } else if has_key("mistral") {
            "mistral".to_string()
        } else {
            def.clone()
        }
    } else if has_key("openai") {
        "openai".to_string()
    } else if has_key("gemini") {
        "gemini".to_string()
    } else if has_key("openrouter") {
        "openrouter".to_string()
    } else if has_key("mistral") {
        "mistral".to_string()
    } else {
        "gemini".to_string()
    };

    let (provider, default_model): (Arc<dyn Provider>, String) =
        match provider_name.to_lowercase().as_str() {
            "openai" | "chatgpt" => {
                let key = match config
                    .openai_api_key
                    .as_deref()
                    .filter(|k| !k.trim().is_empty())
                {
                    Some(k) => k.to_string(),
                    None => String::new(),
                };
                (Arc::new(OpenAIProvider::new(key)), "gpt-4o".to_string())
            }
            "gemini" => {
                let key = match config
                    .gemini_api_key
                    .as_deref()
                    .filter(|k| !k.trim().is_empty())
                {
                    Some(k) => k.to_string(),
                    None => String::new(),
                };
                (
                    Arc::new(GeminiProvider::new(key)),
                    "gemini-3.1-flash-lite".to_string(),
                )
            }
            "openrouter" => {
                let key = match config
                    .openrouter_api_key
                    .as_deref()
                    .filter(|k| !k.trim().is_empty())
                {
                    Some(k) => k.to_string(),
                    None => String::new(),
                };
                (
                    Arc::new(OpenRouterProvider::new(key)),
                    "anthropic/claude-sonnet-5.5".to_string(),
                )
            }
            "mistral" => {
                let key = match config
                    .mistral_api_key
                    .as_deref()
                    .filter(|k| !k.trim().is_empty())
                {
                    Some(k) => k.to_string(),
                    None => String::new(),
                };
                (
                    Arc::new(MistralProvider::new(key)),
                    "codestral-latest".to_string(),
                )
            }
            other => {
                return Err(anyhow::anyhow!(
                    "Unsupported provider: '{}'. Supported: gemini, openrouter, mistral",
                    other
                ));
            }
        };

    let model = preferred_model.unwrap_or_else(|| {
        if preferred_provider.is_some()
            && config.default_provider.as_deref() != preferred_provider.as_deref()
        {
            default_model.clone()
        } else if let Some(m) = &config.default_model {
            let is_mismatched = match provider_name.to_lowercase().as_str() {
                "gemini" => {
                    m.contains("claude")
                        || m.contains("mistral")
                        || m.contains("codestral")
                        || m.contains('/')
                }
                "mistral" => m.contains("gemini") || m.contains("claude") || m.contains('/'),
                "openrouter" => m.starts_with("gemini-") || m == "codestral-latest",
                _ => false,
            };
            if is_mismatched {
                default_model.clone()
            } else {
                m.clone()
            }
        } else {
            default_model.clone()
        }
    });

    Ok((provider_name, model, provider))
}

async fn run_interactive_repl(config: &mut Config) -> anyhow::Result<()> {
    let (provider_name, model, provider) = resolve_provider_and_model(None, None, config)?;

    let (storage, graph) = open_graph()?;
    let indexer = Indexer::new(storage.clone(), graph.clone());
    let _ = indexer.index_workspace(Path::new("."));

    let mut session = tui::ReplSession::new(
        config.clone(),
        storage,
        graph,
        provider_name,
        model,
        provider,
    )?;

    session.run().await
}
